use super::{
    GPA_PER_HA_BOHR3,
    engine::{Failure, Run},
    reuse::sha256,
    rival::{Clocks, Job, Mode, Rival, Rivals},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const DRIFT_SHARE: f64 = 0.1;
const PRESSURE_SCORE_WEIGHTS: [f64; 3] = [2.0, 1.0, 1.0];
pub(crate) const MAX_PAIRS: usize = 6;
const POLICY: u32 = 1;

pub(crate) fn pressure_budget(bound: f64) -> f64 {
    bound * DRIFT_SHARE / PRESSURE_SCORE_WEIGHTS.iter().sum::<f64>()
}

pub(crate) fn stress_deck(stop: f64) -> String {
    format!("stress_{stop:e}")
}

type Tensor = [[f64; 3]; 3];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Sample {
    pub(crate) stop_ha: f64,
    steps: usize,
    energy_ha: f64,
    stress_gpa: Tensor,
    resolution_gpa: Tensor,
    moments: Vec<f64>,
    deck_sha256: String,
    output_sha256: String,
}

fn trace(s: &Tensor) -> f64 {
    (s[0][0] + s[1][1] + s[2][2]) / 3.0
}

impl Sample {
    pub(crate) fn pressure(&self) -> f64 {
        -trace(&self.stress_gpa)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pair {
    policy: u32,
    budget_gpa: f64,
    pub(crate) coarse: Sample,
    pub(crate) tight: Sample,
    pressure_change_gpa: f64,
    max_component_change_gpa: f64,
}

impl Pair {
    fn new(coarse: Sample, tight: Sample, budget_gpa: f64) -> Self {
        let pressure_change_gpa = (tight.pressure() - coarse.pressure()).abs();
        let max_component_change_gpa = tight
            .stress_gpa
            .iter()
            .flatten()
            .zip(coarse.stress_gpa.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        Self {
            policy: POLICY,
            budget_gpa,
            coarse,
            tight,
            pressure_change_gpa,
            max_component_change_gpa,
        }
    }

    fn decade(&self) -> bool {
        self.policy == POLICY
            && self.budget_gpa.is_finite()
            && self.budget_gpa > 0.0
            && self.tight.stop_ha > 0.0
            && self.tight.stop_ha == self.coarse.stop_ha / 10.0
            && [&self.coarse, &self.tight].iter().all(|s| {
                s.steps > 0
                    && s.energy_ha.is_finite()
                    && s.stress_gpa.iter().flatten().all(|v| v.is_finite())
                    && s.resolution_gpa
                        .iter()
                        .flatten()
                        .all(|v| v.is_finite() && *v > 0.0)
                    && [&s.deck_sha256, &s.output_sha256]
                        .iter()
                        .all(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit()))
            })
    }

    pub(crate) fn uses_decks(&self, decks: &std::collections::BTreeMap<String, String>) -> bool {
        [&self.coarse, &self.tight]
            .iter()
            .all(|sample| decks.get(&stress_deck(sample.stop_ha)) == Some(&sample.deck_sha256))
    }

    pub fn converged_stress_gpa(&self, component_bound_gpa: f64) -> Option<[[f64; 3]; 3]> {
        let budget = DRIFT_SHARE * component_bound_gpa;
        (self.decade()
            && budget.is_finite()
            && budget > 0.0
            && (0..3).all(|i| {
                (0..3).all(|j| {
                    let drift = (self.coarse.stress_gpa[i][j] - self.tight.stress_gpa[i][j]).abs();
                    drift + self.coarse.resolution_gpa[i][j] + self.tight.resolution_gpa[i][j]
                        <= budget
                })
            }))
        .then_some(self.tight.stress_gpa)
    }

    pub(crate) fn pressure(&self, budget: f64) -> Option<f64> {
        let error = trace(&self.coarse.resolution_gpa) + trace(&self.tight.resolution_gpa);
        let drift = (self.coarse.pressure() - self.tight.pressure()).abs();
        (self.decade() && drift + error <= budget.min(self.budget_gpa))
            .then(|| self.tight.pressure())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Rung {
    pub(crate) cutoff_ha: f64,
    pub(crate) pair: Pair,
}

fn component(token: &str, scale: f64) -> Option<(f64, f64)> {
    let (mantissa, exp) = token.split_once(['e', 'E']).unwrap_or((token, "0"));
    let digits = mantissa.split_once('.').map_or(0, |(_, s)| s.len());
    let v = token.parse::<f64>().ok()? * scale;
    let power = exp
        .parse::<i32>()
        .ok()?
        .checked_sub(i32::try_from(digits).ok()?)?;
    let half_unit = 0.5 * 10f64.powi(power) * scale.abs();
    (v.is_finite() && half_unit.is_finite()).then_some((v, half_unit))
}

fn tensor(code: Rival, stdout: &str) -> Option<(Tensor, Tensor)> {
    let mut s = [[0.0; 3]; 3];
    let mut u = s;
    match code {
        Rival::Abinit => {
            let (_, tail) =
                stdout.rsplit_once("Cartesian components of stress tensor (hartree/bohr^3)")?;
            let mut rows = tail.trim_start().lines();
            for (i, (j, k)) in [(2, 1), (2, 0), (1, 0)].into_iter().enumerate() {
                let words: Vec<_> = rows.next()?.split_whitespace().collect();
                let [a, b, diag, c, e, off] = words.as_slice() else {
                    return None;
                };
                if *a != format!("sigma({}", i + 1)
                    || *b != format!("{})=", i + 1)
                    || *c != format!("sigma({}", j + 1)
                    || *e != format!("{})=", k + 1)
                {
                    return None;
                }
                (s[i][i], u[i][i]) = component(diag, GPA_PER_HA_BOHR3)?;
                (s[j][k], u[j][k]) = component(off, GPA_PER_HA_BOHR3)?;
                (s[k][j], u[k][j]) = (s[j][k], u[j][k]);
            }
        }
        Rival::Qe => {
            let (_, tail) = stdout.rsplit_once("(Ry/bohr**3)")?;
            let mut rows = tail.lines().skip(1);
            for i in 0..3 {
                let mut cols = rows.next()?.split_whitespace();
                for j in 0..3 {
                    (s[i][j], u[i][j]) = component(cols.next()?, -GPA_PER_HA_BOHR3 / 2.0)?;
                }
            }
        }
    }
    Some((s, u))
}

fn why(f: Failure) -> String {
    match f {
        Failure::Engine(e) | Failure::Harness(e) => e,
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Observable {
    Pressure,
    Stress { component_bound_gpa: f64 },
}

impl Observable {
    fn budget(self, rivals: &Rivals) -> f64 {
        match self {
            Self::Pressure => pressure_budget(rivals.settings.target.pressure_gpa),
            Self::Stress {
                component_bound_gpa,
            } => DRIFT_SHARE * component_bound_gpa,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Pressure => "pressure",
            Self::Stress { .. } => "stress",
        }
    }
}

impl Rivals {
    pub(crate) fn stress_sample(
        &self,
        job: &Job,
        jth: &[(String, Vec<u8>)],
        stop: f64,
        run: &Run,
    ) -> Result<Sample, String> {
        let (stress_gpa, resolution_gpa) = tensor(job.code, &run.stdout)
            .ok_or("pressure unmeasured: missing full stress tensor")?;
        let last = run
            .steps
            .last()
            .ok_or("pressure unmeasured: no converged SCF steps")?;
        Ok(Sample {
            stop_ha: stop,
            steps: run.steps.len(),
            energy_ha: last.free_energy_ha,
            stress_gpa,
            resolution_gpa,
            moments: job.code.adapter().moments(&run.stdout).unwrap_or_default(),
            deck_sha256: sha256(self.input_text(job, jth, stop, Mode::Stress)?.as_bytes()),
            output_sha256: sha256(run.stdout.as_bytes()),
        })
    }

    pub(crate) fn checked_reference(
        &self,
        job: &Job,
        jth: &[(String, Vec<u8>)],
        mut coarse: Sample,
        mut first: Option<&Run>,
        observable: Observable,
        execution: (Clocks, Duration),
    ) -> Result<Pair, String> {
        let floor = self.settings.setup(job.code).stop_floor_ha.unwrap_or(0.0);
        let (clocks, timeout) = execution;
        let budget = observable.budget(self);
        let quantity = observable.name();
        let state = coarse.moments.clone();
        for _ in 0..MAX_PAIRS {
            let stop = coarse.stop_ha / 10.0;
            if stop < floor || stop <= 0.0 {
                return Err(format!(
                    "{quantity} unmeasured: no passing decade before the stop floor {floor:e} Ha"
                ));
            }
            let run;
            let next = match first.take() {
                Some(r) => r,
                None => {
                    run = self
                        .run(job, jth, stop, Mode::Stress, clocks, timeout)
                        .map_err(why)?;
                    &run
                }
            };
            let tight = self.stress_sample(job, jth, stop, next)?;
            if !job.cell.same_state(Some(&tight.moments), &state)
                || !job.cell.same_state(Some(&state), &tight.moments)
            {
                return Err(format!(
                    "{quantity} unmeasured: the checked SCFs differ in magnetic state"
                ));
            }
            let pair = Pair::new(coarse, tight, budget);
            let passes = match observable {
                Observable::Pressure => pair.pressure(budget).is_some(),
                Observable::Stress {
                    component_bound_gpa,
                } => pair.converged_stress_gpa(component_bound_gpa).is_some(),
            };
            if passes {
                return Ok(pair);
            }
            coarse = pair.tight;
        }
        Err(format!(
            "{quantity} unmeasured: no passing pair in {MAX_PAIRS} decades"
        ))
    }
}
