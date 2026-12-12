use super::{Crystal, Failure, Grid, Point, SOLVES_IN_FLIGHT, Spec, Variable};

pub(super) const KPOINT_METADATA_BYTES: u128 = 4 * size_of::<([f64; 3], f64)>() as u128;
const ALLOCATOR_SEGMENT_BYTES: u128 = if usize::BITS == 64 { 32 << 20 } else { 4 << 20 };
const DENSE_WORK_MATRICES: u128 = 12;
const ITERATIVE_WORK_BLOCKS: u128 = 48;
const COARSE_SPIN_FIELDS: u128 = 16;
const FFT_WORK_FIELDS: u128 = 8;
const KINETIC_FFT_FIELDS: u128 = 4;
const FINE_SHARED_FIELDS: u128 = 16;
const FINE_SPIN_FIELDS: u128 = 6;
const FINE_KINETIC_FIELDS: u128 = 12;
const PAW_MESH_SPIN_FIELDS: u128 = 9;
const PROJECTOR_WORK_BLOCKS: u128 = 4;
const BLOCK_METADATA_BYTES: u128 = 256;
const BAND_SCALARS: u128 = 5;
const MIXER_WORDS_PER_MODE: u128 = 40;
const PADDED_ROW_GROUP: usize = 64;
const ALLOCATOR_MARGIN_DIVISOR: u128 = 4;
const WAVEFUNCTION_GENERATIONS: u128 = 2;
const WORD_BYTES: u128 = size_of::<f64>() as u128;
const COMPLEX_BYTES: u128 = size_of::<crate::pw::c64>() as u128;
const BASIS_ROW_BYTES: u128 =
    (size_of::<[i32; 3]>() + size_of::<f64>() + size_of::<[f64; 3]>()) as u128;

pub(super) fn budget_error(bytes: u128, phase: &str) -> Failure {
    Failure::Invalid(format!(
        "scf.memory_budget_mib: geometry and workspace require at least {} MiB ({phase})",
        bytes.div_ceil(1 << 20)
    ))
}

pub(in crate::ks) fn resident_bytes() -> Result<u128, Failure> {
    memory_stats::memory_stats()
        .map(|stats| stats.physical_mem as u128)
        .filter(|bytes| *bytes > 0)
        .ok_or_else(|| {
            Failure::Unsupported("scf.memory_budget_mib: cannot measure process RSS".into())
        })
}

pub(super) fn grid_reserve(spec: &Spec, coarse: &Grid, fine: &Grid) -> u128 {
    let grid = |g: &Grid| g.dims().into_iter().map(|n| n as u128).product::<u128>();
    let spins = if spec.draft().moments.is_some() { 2 } else { 1 };
    let tau = u128::from(spec.functional().rung().reads(Variable::TauUp));
    let threads = spec.threads().get() as u128;
    ALLOCATOR_SEGMENT_BYTES
        + grid(coarse)
            * (WORD_BYTES
                * (COARSE_SPIN_FIELDS * spins
                    + (FFT_WORK_FIELDS + KINETIC_FFT_FIELDS * tau) * threads))
        + grid(fine)
            * (WORD_BYTES
                * (FINE_SHARED_FIELDS + FINE_SPIN_FIELDS * spins + FINE_KINETIC_FIELDS * tau))
}

impl Point {
    pub(super) fn geometry_bytes(&self) -> u128 {
        let rows = self.fft.len() as u128;
        let paired = self.real.as_ref().map_or(0, |r| {
            rows * size_of::<usize>() as u128 + r.phases.capacity() as u128 * COMPLEX_BYTES
        });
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

#[derive(Clone, Copy)]
pub(in crate::ks) struct Plan {
    pub(in crate::ks) resident: usize,
    pub(in crate::ks) pooled_solves: bool,
}

impl Crystal<'_> {
    fn paw_mesh_workspace(&self) -> u128 {
        if !self.reads_tau() {
            return 0;
        }
        let radial = self
            .kinds
            .iter()
            .map(|kind| kind.species.dataset().draft().grid.radii().len())
            .max()
            .unwrap_or(0) as u128;
        let angular = crate::paw::AngularMesh::abinit().points().len() as u128;
        let words = 1 + PAW_MESH_SPIN_FIELDS * self.spins as u128;
        radial * angular * words * WORD_BYTES * self.spec.threads().get() as u128
    }

    pub(in crate::ks) fn memory_plan(
        &self,
        columns: usize,
        baseline: u128,
    ) -> Result<(Plan, &std::path::Path), Failure> {
        let spec = self.spec;
        let limit = spec.draft().memory_budget_mib.unwrap() as u128 * (1 << 20);
        let rows = self.points.iter().map(|p| p.fft.len()).max().unwrap_or(0) as u128;
        let width = columns as u128;
        let parallel = (spec.threads().get().min(SOLVES_IN_FLIGHT)) as u128;
        let solver = spec.draft().solver;
        let work = self
            .points
            .iter()
            .map(|point| {
                let n = point.fft.len() as u128;
                if point.uses_dense_solver(solver, columns) {
                    DENSE_WORK_MATRICES * n * n
                } else {
                    ITERATIVE_WORK_BLOCKS * n * width
                }
            })
            .max()
            .unwrap_or(0);
        let projectors = self
            .atoms
            .iter()
            .map(|a| self.kinds[a.kind].overlap.nrows() as u128)
            .sum::<u128>();
        let bands = self.points.len() as u128 * self.spins as u128;
        let solve = COMPLEX_BYTES * (work + PROJECTOR_WORK_BLOCKS * rows * projectors);
        let reserve = baseline
            + grid_reserve(spec, &self.coarse, &self.fine)
            + self.paw_mesh_workspace()
            + solve
            + bands * (BLOCK_METADATA_BYTES + width * BAND_SCALARS * WORD_BYTES)
            + self.sphere.len() as u128 * MIXER_WORDS_PER_MODE * WORD_BYTES;
        let mut remaining = limit
            .checked_sub(reserve)
            .ok_or_else(|| budget_error(reserve, "solver workspace"))?;
        let pool_heaps = (spec.threads().get() - 1) as u128 * ALLOCATOR_SEGMENT_BYTES;
        let extra = pool_heaps + (parallel - 1) * solve;
        let pooled_solves = remaining >= extra;
        if pooled_solves {
            remaining -= extra;
        }
        let resident = (0..self.spins)
            .flat_map(|_| &self.points)
            .take_while(|p| {
                let real = p.real.is_some() && !p.uses_dense_solver(solver, columns);
                let bytes = p.fft.len().next_multiple_of(PADDED_ROW_GROUP) as u128
                    * width
                    * if real { WORD_BYTES } else { COMPLEX_BYTES };
                let Some(rest) = remaining.checked_sub(
                    WAVEFUNCTION_GENERATIONS * (bytes + bytes.div_ceil(ALLOCATOR_MARGIN_DIVISOR)),
                ) else {
                    return false;
                };
                remaining = rest;
                true
            })
            .count();
        Ok((
            Plan {
                resident,
                pooled_solves,
            },
            &spec.run_directory,
        ))
    }
}
