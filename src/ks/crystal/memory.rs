use super::{Bands, Crystal, Failure, Grid, Point, SOLVES_IN_FLIGHT, Spec, Variable};
use crate::ks::storage::Stored;
use crate::model::Solver;

const KPOINT_COPIES: u128 = 4;
const FAER_COLUMN_ALIGN: u128 = 64;
const WORKSPACE_BLOCKS: u128 = 12;
const LOOP_BLOCKS: u128 = 5;
const RITZ_SQUARES: u128 = 54;
const START_BLOCKS: u128 = 3;
const COLD_START_COMPLEX_ROWS: u128 = 5;
const PAIRED_START_ORBITAL_WORDS: u128 = 8;
const PAIRED_START_BAND_WORDS: u128 = 5;
const DENSE_SQUARES: u128 = 10;
const HAMILTONIAN_COUPLING_WORDS: u128 = 4;
const HAMILTONIAN_WORKER_FIELDS: u128 = 2;
const XC_SHARED_BYTES: u128 = 16;
const XC_SPIN_BYTES: u128 = 16;
const XC_TAU_SPIN_BYTES: u128 = 16;
const XC_GRADIENT_SPIN_BYTES: u128 = 24;
const XC_TUPLE_BYTES: u128 = 88;
const OUTPUT_WORKER_BYTES: u128 = 64;
const OUTPUT_SHARED_BYTES: u128 = 40;
const OUTPUT_TAU_BYTES: u128 = 8;
const OUTPUT_TAU_WORKER_BYTES: u128 = 24;
const MIXER_HISTORY_WORDS: u128 = 20;
const MIXER_STEP_WORDS: u128 = 67;
const DENSITY_COPIES: u128 = 2;
const PAW_MESH_SPIN_FIELDS: u128 = 9;
const BAND_WORDS_PER_COLUMN: u128 = 4;
const BAND_VECTORS: u128 = 5;
const WAVEFUNCTION_GENERATIONS: u128 = 2;
#[cfg(target_os = "macos")]
const RECLAIM_LAG_BYTES_PER_THREAD: u128 = 8 << 20;
#[cfg(not(target_os = "macos"))]
const RECLAIM_LAG_BYTES_PER_THREAD: u128 = 17 << 19;
const WORD: u128 = size_of::<f64>() as u128;
const COMPLEX: u128 = size_of::<crate::pw::c64>() as u128;
const BASIS_ROW_BYTES: u128 =
    (size_of::<[i32; 3]>() + size_of::<f64>() + size_of::<[f64; 3]>()) as u128;

pub(in crate::ks) fn resident_bytes() -> Result<u128, Failure> {
    memory_stats::memory_stats()
        .map(|stats| stats.physical_mem as u128)
        .filter(|bytes| *bytes > 0)
        .ok_or_else(|| {
            Failure::Unsupported("scf.memory_budget_mib: cannot measure process RSS".into())
        })
}

fn column(rows: usize, scalar: u128) -> u128 {
    (rows as u128 * scalar).next_multiple_of(FAER_COLUMN_ALIGN)
}

pub(in crate::ks) struct Budget {
    held_blocks: u128,
    tally: Tally,
}

impl Budget {
    pub(in crate::ks) fn new(
        mib: usize,
        columns: usize,
        solver: Solver,
        held: (u128, u128),
    ) -> Self {
        let (densities, blocks) = held;
        Self {
            held_blocks: blocks,
            tally: Tally {
                limit: (mib as u128) << 20,
                reserved: densities + blocks,
                columns,
                solver,
                complex_rows: 0,
                paired_rows: 0,
                dense_rows: 0,
                geometry: 0,
                blocks: Vec::new(),
                over: false,
            },
        }
    }

    pub(in crate::ks) fn tally(&mut self) -> &mut Tally {
        &mut self.tally
    }
}

pub(in crate::ks) struct Tally {
    limit: u128,
    reserved: u128,
    columns: usize,
    solver: Solver,
    complex_rows: usize,
    paired_rows: usize,
    dense_rows: usize,
    geometry: u128,
    blocks: Vec<u128>,
    over: bool,
}

impl Tally {
    pub(super) fn reserve(&mut self, bytes: u128) {
        self.reserved += bytes;
        self.over |= self.reserved > self.limit;
    }

    pub(super) fn admit(&mut self, point: &Point) -> bool {
        let n = point.fft.len();
        let dense = point.uses_dense_solver(self.solver, self.columns);
        let paired = point.real.is_some() && !dense;
        let rows = match (dense, paired) {
            (true, _) => &mut self.dense_rows,
            (false, true) => &mut self.paired_rows,
            (false, false) => &mut self.complex_rows,
        };
        *rows = (*rows).max(n);
        self.geometry += point.geometry_bytes();
        let scalar = if paired { WORD } else { COMPLEX };
        self.blocks.push(column(n, scalar) * self.columns as u128);
        self.over |= self.reserved + self.geometry > self.limit;
        !self.over
    }
}

pub(super) fn kpoint_bytes(spec: &Spec, irreducible: usize) -> u128 {
    (irreducible + spec.draft().kpoints.points().len()) as u128
        * KPOINT_COPIES
        * size_of::<([f64; 3], f64)>() as u128
}

impl Point {
    fn geometry_bytes(&self) -> u128 {
        let rows = self.fft.len() as u128;
        let paired = self.real.as_ref().map_or(0, |r| {
            rows * size_of::<usize>() as u128 + r.phases.capacity() as u128 * COMPLEX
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
    pub(in crate::ks) blocks: usize,
    pub(in crate::ks) pooled_solves: bool,
}

struct Shape {
    threads: u128,
    spins: u128,
    tau: u128,
    gradient: u128,
    coarse: u128,
    fine: u128,
    sphere: u128,
    projectors: u128,
    coupling: u128,
    orbitals: u128,
    columns: u128,
}

impl Crystal<'_> {
    fn shape(&self, columns: usize) -> Shape {
        let points = |g: &Grid| g.dims().into_iter().map(|n| n as u128).product::<u128>();
        let rung = self.spec.functional().rung();
        let channels = |a: &super::Atom| self.kinds[a.kind].overlap.nrows() as u128;
        Shape {
            threads: self.spec.threads().get() as u128,
            spins: self.spins as u128,
            tau: u128::from(rung.reads(Variable::TauUp)),
            gradient: u128::from(rung.reads(Variable::SigmaUpUp)),
            coarse: points(&self.coarse),
            fine: points(&self.fine),
            sphere: self.sphere.len() as u128,
            projectors: self.atoms.iter().map(channels).sum(),
            coupling: self.atoms.iter().map(|a| channels(a).pow(2)).sum(),
            orbitals: (self.atoms.iter())
                .map(|a| self.kinds[a.kind].orbitals.count() as u128)
                .sum(),
            columns: columns as u128,
        }
    }

    fn persistent_bytes(&self) -> u128 {
        let words = |v: &Vec<f64>| (v.capacity() * size_of::<f64>()) as u128;
        let symmetries = (self.symmetries.iter())
            .map(|s| {
                (s.sources.capacity() * size_of::<(usize, crate::pw::c64)>()
                    + s.preimages.capacity() * size_of::<usize>()
                    + (s.orbital_rotations.iter())
                        .map(|m| m.nrows() * m.ncols() * size_of::<f64>())
                        .sum::<usize>()) as u128
            })
            .sum::<u128>();
        let spheres = (self.atoms.iter())
            .map(|a| a.sphere.heap_bytes() as u128)
            .sum::<u128>();
        words(&self.local)
            + words(&self.core)
            + self.core_kinetic.as_ref().map_or(0, words)
            + (self.sphere.capacity() * size_of::<(usize, f64)>()) as u128
            + (self.fine_slots.capacity() * size_of::<usize>()) as u128
            + symmetries
            + spheres
    }

    fn paw_mesh_workspace(&self, shape: &Shape) -> u128 {
        if shape.tau == 0 {
            return 0;
        }
        let radial = (self.kinds.iter())
            .map(|kind| kind.species.dataset().draft().grid.radii().len())
            .max()
            .unwrap_or(0) as u128;
        let angular = crate::paw::AngularMesh::abinit().points().len() as u128;
        radial * angular * (1 + PAW_MESH_SPIN_FIELDS * shape.spins) * WORD * shape.threads
    }

    pub(in crate::ks) fn memory_plan(&self, budget: &Budget) -> Result<Plan, Failure> {
        let tally = &budget.tally;
        let s = self.shape(tally.columns);
        let m = s.columns;
        let mixed = WORD * (2 * s.spins * (1 + s.tau) * s.sphere + s.spins * s.coupling);
        let iterative = |rows: usize, scalar: u128, paired: bool| {
            if rows == 0 {
                return (0, 0);
            }
            let n = rows as u128;
            let block = column(rows, scalar) * m;
            let start = if paired {
                WORD * n * (PAIRED_START_ORBITAL_WORDS * s.orbitals + PAIRED_START_BAND_WORDS * m)
            } else {
                COMPLEX * COLD_START_COMPLEX_ROWS * n * (s.orbitals + m)
            } + START_BLOCKS * block;
            let looping = LOOP_BLOCKS * block + RITZ_SQUARES * m * m * scalar;
            let projectors = n * s.projectors * (COMPLEX + if paired { WORD } else { 0 });
            let call = block + COMPLEX * s.projectors * m + COMPLEX * n * m;
            (
                WORKSPACE_BLOCKS * block,
                WORKSPACE_BLOCKS * block + start.max(looping) + projectors + call + block,
            )
        };
        let (complex_pool, complex_solve) = iterative(tally.complex_rows, COMPLEX, false);
        let (paired_pool, paired_solve) = iterative(tally.paired_rows, WORD, true);
        let dense = {
            let n = tally.dense_rows as u128;
            COMPLEX * (DENSE_SQUARES * n * n + n * s.projectors)
        };
        let coupling = HAMILTONIAN_COUPLING_WORDS * WORD * s.coupling;
        let solve = complex_solve.max(paired_solve).max(dense) + coupling;
        let rows = tally
            .complex_rows
            .max(tally.paired_rows)
            .max(tally.dense_rows) as u128;
        let workers = s.threads
            * (HAMILTONIAN_WORKER_FIELDS * COMPLEX * s.coarse
                + (COMPLEX * s.tau + 2 * COMPLEX * u128::from(tally.paired_rows > 0)) * rows);
        let pooled_extra =
            (s.threads.min(SOLVES_IN_FLIGHT as u128) - 1) * (solve + complex_pool + paired_pool);
        let xc = s.fine
            * (XC_SHARED_BYTES
                + s.spins
                    * (XC_SPIN_BYTES
                        + XC_TAU_SPIN_BYTES * s.tau
                        + XC_GRADIENT_SPIN_BYTES * s.gradient)
                + XC_TUPLE_BYTES * (1 + u128::from(s.threads > 1)));
        let output = s.coarse
            * (OUTPUT_WORKER_BYTES * s.threads
                + OUTPUT_SHARED_BYTES
                + s.tau * (OUTPUT_TAU_BYTES + OUTPUT_TAU_WORKER_BYTES * s.threads))
            + DENSITY_COPIES * mixed;
        let mixer = MIXER_STEP_WORDS * mixed + DENSITY_COPIES * mixed;
        let transient = (solve + workers)
            .max(xc)
            .max(output)
            .max(mixer)
            .max(self.paw_mesh_workspace(&s));
        let bands = (tally.blocks.len() as u128 * s.spins)
            * (BAND_WORDS_PER_COLUMN * WORD * m
                + (size_of::<Bands<Stored>>() + BAND_VECTORS as usize * size_of::<Vec<f64>>())
                    as u128);
        let products = (s.threads + 1) * gemm_common::cache::CACHE_INFO[1].cache_bytes as u128;
        let steady = tally.reserved - budget.held_blocks
            + products
            + s.threads * RECLAIM_LAG_BYTES_PER_THREAD
            + tally.geometry
            + self.persistent_bytes()
            + WORD * s.spins * (1 + s.tau) * s.coarse
            + 2 * WORD * s.spins * s.coupling
            + DENSITY_COPIES * mixed
            + MIXER_HISTORY_WORDS * mixed
            + bands
            + complex_pool
            + paired_pool
            + transient;
        let least = steady + budget.held_blocks;
        if tally.over || least > tally.limit {
            return Err(Failure::Invalid(format!(
                "scf.memory_budget_mib: geometry and workspace require at least {} MiB",
                least.div_ceil(1 << 20)
            )));
        }
        let mut remaining = tally.limit - steady;
        let pooled_solves = remaining >= pooled_extra;
        if pooled_solves {
            remaining -= pooled_extra;
        }
        let resident = (0..self.spins)
            .flat_map(|_| &tally.blocks)
            .take_while(|&&bytes| {
                let Some(rest) = remaining.checked_sub(WAVEFUNCTION_GENERATIONS * bytes) else {
                    return false;
                };
                remaining = rest;
                true
            })
            .count();
        Ok(Plan {
            resident,
            blocks: tally.blocks.len() * self.spins,
            pooled_solves,
        })
    }
}
