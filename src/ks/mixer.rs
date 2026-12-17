use faer::dyn_stack::{MemBuffer, MemStack};
use faer::linalg::svd;
use faer::{Col, Mat, Par};
use std::collections::VecDeque;

const OLDER_RESIDUAL_STEPS: usize = 7;
pub(super) const MIXING_DAMPING: f64 = 0.7;
const KERKER_SCREENING_LENGTH_BOHR: f64 = 1.0774841;
const RELATIVE_SINGULAR_VALUE_CUTOFF: f64 = 1e-14;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weight {
    pub damping: f64,
    pub metric: f64,
}

impl Weight {
    pub fn density(g2: f64, volume: f64) -> Self {
        let damping = if g2 == 0.0 {
            MIXING_DAMPING
        } else {
            MIXING_DAMPING * g2
                / (g2 + 1.0 / (KERKER_SCREENING_LENGTH_BOHR * KERKER_SCREENING_LENGTH_BOHR))
        };
        Self {
            damping,
            metric: volume,
        }
    }

    pub fn magnetization(volume: f64) -> Self {
        Self {
            damping: MIXING_DAMPING,
            metric: volume,
        }
    }

    pub fn onsite() -> Self {
        Self {
            damping: MIXING_DAMPING,
            metric: 0.0,
        }
    }

    pub fn kinetic() -> Self {
        Self {
            damping: MIXING_DAMPING,
            metric: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixingFailure {
    NonFinite,
    NoConvergence,
}

struct ResidualWeight {
    damping: f64,
    metric_sqrt: f64,
}

struct MixingStep {
    input: Vec<f64>,
    damped_residual: Vec<f64>,
    stalled: bool,
}

pub struct Mixer {
    weights: Vec<ResidualWeight>,
    history: VecDeque<MixingStep>,
}

impl Mixer {
    pub fn damped(weights: &[Weight]) -> Self {
        Self {
            weights: weights
                .iter()
                .map(|weight| ResidualWeight {
                    damping: weight.damping,
                    metric_sqrt: weight.metric.sqrt(),
                })
                .collect(),
            history: VecDeque::with_capacity(OLDER_RESIDUAL_STEPS + 1),
        }
    }

    pub(super) fn has_full_older_residual_window(&self) -> bool {
        self.history.len() >= OLDER_RESIDUAL_STEPS
    }

    pub fn residual_favors_ldos(
        density_norm: f64,
        smallest_density_norm: f64,
        removed_and_retained_powers: impl FnOnce() -> Option<(f64, f64)>,
    ) -> bool {
        density_norm < smallest_density_norm
            && removed_and_retained_powers().is_some_and(|(removed, retained)| removed > retained)
    }

    pub fn next(&mut self, input: &[f64], output: &[f64]) -> Result<Vec<f64>, MixingFailure> {
        let n = self.weights.len();
        assert!(
            input.len() == n && output.len() == n,
            "one input and one output value per component"
        );
        let damped_residual: Vec<f64> = (0..n)
            .map(|c| self.weights[c].damping * (output[c] - input[c]))
            .collect();
        self.next_damped(input, damped_residual)
    }

    pub(super) fn next_damped(
        &mut self,
        input: &[f64],
        damped_residual: Vec<f64>,
    ) -> Result<Vec<f64>, MixingFailure> {
        let n = self.weights.len();
        if !input.iter().chain(&damped_residual).all(|v| v.is_finite()) {
            return Err(MixingFailure::NonFinite);
        }
        if self.history.len() > OLDER_RESIDUAL_STEPS {
            self.history.pop_front();
        }
        let stalled = self.history.front().is_some_and(|oldest| {
            self.weighted_residual_norm(&damped_residual)
                > self.weighted_residual_norm(&oldest.damped_residual)
        });
        self.history.push_back(MixingStep {
            input: input.to_vec(),
            damped_residual,
            stalled,
        });
        let MixingStep {
            input: x,
            damped_residual: p,
            ..
        } = self.history.back().expect("the newest step");
        let base: Vec<f64> = (0..n).map(|c| x[c] + p[c]).collect();
        let k = self.history.len();
        let d = Mat::from_fn(n, k, |c, i| {
            self.weights[c].metric_sqrt * (self.history[i].damped_residual[c] - p[c])
        });
        let pinv = pseudoinverse(d.as_ref())?;
        let gamma = -(pinv * Col::from_fn(n, |c| self.weights[c].metric_sqrt * p[c]));
        let mut next = base.clone();
        for (step, g) in self.history.iter().zip(gamma.iter()) {
            for c in 0..n {
                next[c] += g * (step.input[c] + step.damped_residual[c] - base[c]);
            }
        }
        let cut = 1.0 - self.residual_step_factor()?;
        for c in 0..n {
            let mixed: f64 = p[c]
                + (self.history.iter().zip(gamma.iter()))
                    .map(|(step, g)| g * (step.damped_residual[c] - p[c]))
                    .sum::<f64>();
            next[c] -= cut * mixed;
        }
        match next.iter().all(|v| v.is_finite()) {
            true => Ok(next),
            false => Err(MixingFailure::NonFinite),
        }
    }

    fn residual_step_factor(&self) -> Result<f64, MixingFailure> {
        if self.history.iter().any(|step| step.stalled) {
            Ok(1.0 / self.largest_real_dielectric_eigenvalue()?.max(1.0))
        } else {
            Ok(1.0)
        }
    }

    fn weighted_residual_norm(&self, p: &[f64]) -> f64 {
        (self.weights.iter().zip(p))
            .map(|(weight, p)| (weight.metric_sqrt * p).powi(2))
            .sum::<f64>()
            .sqrt()
    }

    fn largest_real_dielectric_eigenvalue(&self) -> Result<f64, MixingFailure> {
        let n = self.weights.len();
        let k = self.history.len().saturating_sub(1);
        let MixingStep {
            input: x,
            damped_residual: p,
            ..
        } = self.history.back().expect("the newest step");
        let w = |c: usize| self.weights[c].metric_sqrt;
        let dx = Mat::from_fn(n, k, |c, i| w(c) * (self.history[i].input[c] - x[c]));
        let dp = Mat::from_fn(n, k, |c, i| {
            -w(c) * (self.history[i].damped_residual[c] - p[c])
        });
        let model = pseudoinverse(dx.as_ref())? * dp;
        let values = model
            .eigenvalues()
            .map_err(|_| MixingFailure::NoConvergence)?;
        Ok(values
            .iter()
            .map(|z| z.re)
            .fold(f64::NEG_INFINITY, f64::max))
    }
}

fn pseudoinverse(a: faer::MatRef<'_, f64>) -> Result<Mat<f64>, MixingFailure> {
    if !a.is_all_finite() {
        return Err(MixingFailure::NonFinite);
    }
    let (n, k) = (a.nrows(), a.ncols());
    let factors = a.thin_svd().map_err(|_| MixingFailure::NoConvergence)?;
    let mut pinv = Mat::zeros(k, n);
    let mut buffer = MemBuffer::new(svd::pseudoinverse_from_svd_scratch::<f64>(n, k, Par::Seq));
    svd::pseudoinverse_from_svd_with_tolerance(
        pinv.as_mut(),
        factors.S(),
        factors.U(),
        factors.V(),
        0.0,
        RELATIVE_SINGULAR_VALUE_CUTOFF,
        Par::Seq,
        MemStack::new(&mut buffer),
    );
    Ok(pinv)
}

impl Mixer {
    pub(super) fn snapshot(&self, w: &mut super::snapshot::Writer<'_>) -> std::io::Result<()> {
        w.count(self.history.len())?;
        for step in &self.history {
            w.array(&step.input, |w, &x| w.float(x))?;
            w.array(&step.damped_residual, |w, &x| w.float(x))?;
            w.flag(step.stalled)?;
        }
        Ok(())
    }

    pub(super) fn restored(
        r: &mut super::snapshot::Reader<'_>,
        weights: &[Weight],
    ) -> Option<Self> {
        let n = r.count()?;
        if n > OLDER_RESIDUAL_STEPS + 1 {
            return None;
        }
        let mut mixer = Self::damped(weights);
        for _ in 0..n {
            mixer.history.push_back(MixingStep {
                input: r.array(weights.len(), |r| r.float())?,
                damped_residual: r.array(weights.len(), |r| r.float())?,
                stalled: r.flag()?,
            });
        }
        Some(mixer)
    }
}
