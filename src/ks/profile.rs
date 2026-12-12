use super::Hamiltonian;
use crate::pw::{Ritz, Work};
use std::cell::Cell;
use std::ops::AddAssign;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub coarse_grid: [usize; 3],
    pub fine_grid: [usize; 3],
    pub steps: Vec<StepProfile>,
    pub seconds: Seconds,
}

impl Profile {
    pub fn total(&self) -> Counts {
        let mut total = Counts::default();
        for step in &self.steps {
            total += step.counts;
        }
        total
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepProfile {
    pub step: usize,
    pub since_solver_entry: Duration,
    pub free_energy_ha: f64,
    pub density_residual: f64,
    pub eigensolver_tolerance: f64,
    pub preconditioner: Option<Preconditioner>,
    pub counts: Counts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preconditioner {
    Kerker,
    Ldos,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub eigensolver_iterations: u64,
    pub h_columns: u64,
    pub s_columns: u64,
    pub coarse_ffts: Transforms,
    pub fine_ffts: Transforms,
    pub rayleigh_ritz: Ritz,
    pub density_evaluations: u64,
    pub potential_builds: u64,
}

impl AddAssign for Counts {
    fn add_assign(&mut self, other: Self) {
        self.eigensolver_iterations += other.eigensolver_iterations;
        self.h_columns += other.h_columns;
        self.s_columns += other.s_columns;
        self.coarse_ffts += other.coarse_ffts;
        self.fine_ffts += other.fine_ffts;
        self.rayleigh_ritz += other.rayleigh_ritz;
        self.density_evaluations += other.density_evaluations;
        self.potential_builds += other.potential_builds;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Transforms {
    pub forward: u64,
    pub inverse: u64,
}

impl Transforms {
    pub(super) fn since(now: [u64; 2], before: [u64; 2]) -> Self {
        Self {
            forward: now[0] - before[0],
            inverse: now[1] - before[1],
        }
    }
}

impl AddAssign for Transforms {
    fn add_assign(&mut self, other: Self) {
        self.forward += other.forward;
        self.inverse += other.inverse;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Seconds {
    pub setup: Duration,
    pub potential: Duration,
    pub bands: Duration,
    pub output_density: Duration,
    pub mixing: Duration,
    pub forces: Duration,
    pub stress: Duration,
    pub band_tasks: BandTasks,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BandTasks {
    pub local_h: Duration,
    pub nonlocal_h_s: Duration,
    pub gram: Duration,
    pub orthonormalization: Duration,
    pub eigensolve: Duration,
    pub rotation: Duration,
    pub residual_preconditioner: Duration,
}

impl BandTasks {
    pub(super) fn of(work: &Work) -> Self {
        Self {
            gram: work.gram,
            orthonormalization: work.orthonormalization,
            eigensolve: work.eigensolve,
            rotation: work.rotation,
            residual_preconditioner: work.residual_preconditioner,
            ..Self::default()
        }
    }
}

impl AddAssign for BandTasks {
    fn add_assign(&mut self, other: Self) {
        self.local_h += other.local_h;
        self.nonlocal_h_s += other.nonlocal_h_s;
        self.gram += other.gram;
        self.orthonormalization += other.orthonormalization;
        self.eigensolve += other.eigensolve;
        self.rotation += other.rotation;
        self.residual_preconditioner += other.residual_preconditioner;
    }
}

pub(super) fn timed<R>(clock: &mut Duration, f: impl FnOnce() -> R) -> R {
    let start = Instant::now();
    let result = f();
    *clock += start.elapsed();
    result
}

#[derive(Default)]
pub(super) struct Meter {
    h_columns: Cell<u64>,
    s_columns: Cell<u64>,
    h: Cell<Duration>,
    s: Cell<Duration>,
}

impl Meter {
    pub(super) fn h<R>(&self, columns: usize, f: impl FnOnce() -> R) -> R {
        Self::metered(&self.h_columns, &self.h, columns, f)
    }

    pub(super) fn s<R>(&self, columns: usize, f: impl FnOnce() -> R) -> R {
        Self::metered(&self.s_columns, &self.s, columns, f)
    }

    fn metered<R>(
        count: &Cell<u64>,
        clock: &Cell<Duration>,
        columns: usize,
        f: impl FnOnce() -> R,
    ) -> R {
        let start = Instant::now();
        let result = f();
        clock.set(clock.get() + start.elapsed());
        count.set(count.get() + columns as u64);
        result
    }

    pub(super) fn tally(
        self,
        hamiltonian: &Hamiltonian<'_>,
        work: &Work,
        start: Option<Ritz>,
    ) -> (Counts, BandTasks) {
        let nonlocal_h = hamiltonian.nonlocal_h_time();
        let mut rayleigh_ritz = work.rayleigh_ritz;
        if let Some(start) = start {
            rayleigh_ritz += start;
        }
        let counts = Counts {
            eigensolver_iterations: work.iterations as u64,
            h_columns: self.h_columns.get(),
            s_columns: self.s_columns.get(),
            coarse_ffts: Transforms::since(hamiltonian.transforms(), [0, 0]),
            rayleigh_ritz,
            ..Counts::default()
        };
        let tasks = BandTasks {
            local_h: self.h.get().saturating_sub(nonlocal_h),
            nonlocal_h_s: nonlocal_h + self.s.get(),
            ..BandTasks::of(work)
        };
        (counts, tasks)
    }
}
