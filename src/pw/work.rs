use std::num::NonZeroUsize;
use std::ops::AddAssign;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ritz {
    solves: u64,
    dimension_max: u64,
    dimension_cubed_sum: u64,
}

impl Ritz {
    pub fn of(dimension: NonZeroUsize) -> Self {
        let d = dimension.get() as u64;
        Self {
            solves: 1,
            dimension_max: d,
            dimension_cubed_sum: d * d * d,
        }
    }

    pub fn solves(&self) -> u64 {
        self.solves
    }

    pub fn dimension_max(&self) -> u64 {
        self.dimension_max
    }

    pub fn dimension_cubed_sum(&self) -> u64 {
        self.dimension_cubed_sum
    }
}

impl AddAssign for Ritz {
    fn add_assign(&mut self, other: Self) {
        self.solves += other.solves;
        self.dimension_max = self.dimension_max.max(other.dimension_max);
        self.dimension_cubed_sum += other.dimension_cubed_sum;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Work {
    pub iterations: usize,
    pub rayleigh_ritz: Ritz,
    pub gram: Duration,
    pub orthonormalization: Duration,
    pub eigensolve: Duration,
    pub rotation: Duration,
    pub residual_preconditioner: Duration,
}

pub fn timed<R>(clock: Option<&mut Duration>, f: impl FnOnce() -> R) -> R {
    let Some(clock) = clock else {
        return f();
    };
    let start = Instant::now();
    let result = f();
    *clock += start.elapsed();
    result
}

pub(super) fn clock(
    tally: &mut Option<Work>,
    pick: impl FnOnce(&mut Work) -> &mut Duration,
) -> Option<&mut Duration> {
    tally.as_mut().map(pick)
}
