use super::{Crystal, Failure, Grid, Point, SOLVES_IN_FLIGHT, Solver, Spec, Variable};

pub(super) const KPOINT_METADATA_BYTES: u128 = 4 * size_of::<([f64; 3], f64)>() as u128;
const RUNTIME_RESERVE_BYTES: u128 = 32 << 20;
const DENSE_WORK_MATRICES: u128 = 12;
const ITERATIVE_WORK_BLOCKS: u128 = 48;
const COMPLEX_BYTES: u128 = size_of::<crate::pw::c64>() as u128;
const BASIS_ROW_BYTES: u128 =
    (size_of::<[i32; 3]>() + size_of::<f64>() + size_of::<[f64; 3]>()) as u128;

pub(super) fn budget_error(bytes: u128) -> Failure {
    Failure::Invalid(format!(
        "scf.memory_budget_mib: geometry and workspace require at least {} MiB",
        bytes.div_ceil(1 << 20)
    ))
}

pub(super) fn grid_reserve(spec: &Spec, coarse: &Grid, fine: &Grid) -> u128 {
    let grid = |g: &Grid| g.dims().into_iter().map(|n| n as u128).product::<u128>();
    let spins = if spec.draft().moments.is_some() { 2 } else { 1 };
    let tau = u128::from(spec.functional().rung().reads(Variable::TauUp));
    let threads = spec.threads().get() as u128;
    RUNTIME_RESERVE_BYTES
        + grid(coarse) * (size_of::<f64>() as u128 * (16 * spins + (8 + 4 * tau) * threads))
        + grid(fine) * (size_of::<f64>() as u128 * (16 + 6 * spins + 12 * tau))
}

impl Point {
    pub(super) fn geometry_bytes(&self) -> u128 {
        let rows = self.fft.len() as u128;
        let paired = self
            .real
            .as_ref()
            .map_or(0, |r| rows * 8 + r.phases.capacity() as u128 * 16);
        rows * BASIS_ROW_BYTES
            + (self.projectors.capacity() * size_of::<super::Sampled>()) as u128
            + self.fft.index_bytes() as u128
            + self
                .projectors
                .iter()
                .map(|p| p.sample_bytes() as u128)
                .sum::<u128>()
            + paired
            + size_of::<Self>() as u128
    }
}

impl Crystal<'_> {
    pub(in crate::ks) fn resident_blocks(
        &self,
        columns: usize,
    ) -> Result<(usize, &std::path::Path), Failure> {
        let spec = self.spec;
        let limit = spec.draft().memory_budget_mib.unwrap() as u128 * (1 << 20);
        let rows = self.points.iter().map(|p| p.fft.len()).max().unwrap_or(0) as u128;
        let columns = columns as u128;
        let parallel = (spec.threads().get().min(SOLVES_IN_FLIGHT)) as u128;
        let dense = spec.draft().solver == Solver::Dense;
        let work = self
            .points
            .iter()
            .map(|point| {
                let n = point.fft.len() as u128;
                if dense || n <= 3 * columns {
                    DENSE_WORK_MATRICES * n * n
                } else {
                    ITERATIVE_WORK_BLOCKS * n * columns
                }
            })
            .max()
            .unwrap_or(0);
        let projectors = self
            .atoms
            .iter()
            .map(|a| self.kinds[a.kind].overlap.nrows() as u128)
            .sum::<u128>();
        let geometry: u128 = self.points.iter().map(Point::geometry_bytes).sum();
        let bands = self.points.len() as u128 * self.spins as u128;
        let reserve = grid_reserve(spec, &self.coarse, &self.fine)
            + geometry
            + parallel * COMPLEX_BYTES * (work + 4 * rows * projectors)
            + (spec.draft().kpoints.points().len() as u128) * KPOINT_METADATA_BYTES
            + bands * (256 + columns * 40)
            + self.sphere.len() as u128 * (320 + self.symmetries.len() as u128 * 24);
        let mut remaining = limit
            .checked_sub(reserve)
            .ok_or_else(|| budget_error(reserve))?;
        let resident = (0..self.spins)
            .flat_map(|_| &self.points)
            .take_while(|p| {
                let real = p.real.is_some() && !dense && p.fft.len() as u128 > 3 * columns;
                let bytes =
                    p.fft.len().next_multiple_of(64) as u128 * columns * if real { 8 } else { 16 };
                let Some(rest) = remaining.checked_sub(bytes + bytes.div_ceil(4)) else {
                    return false;
                };
                remaining = rest;
                true
            })
            .count();
        Ok((resident, &spec.run_directory))
    }
}
