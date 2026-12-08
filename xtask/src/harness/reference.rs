mod evidence;
pub(crate) use evidence::refusal_finding;

use super::{
    GPA_PER_HA_BOHR3,
    engine::{Failure, Run},
    reuse::sha256,
    rival::{Clocks, Job, Mode, Rival, Rivals},
    speed,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const REFERENCE_DRIFT_SHARE: f64 = 0.1;
pub(crate) const MAX_PAIRS: usize = 6;
const POLICY: u32 = 1;

pub(crate) fn pressure_score(live_gap: f64, cutoff_residual: f64) -> f64 {
    2.0 * live_gap + cutoff_residual
}

pub(crate) fn stops(initial: f64, floor: f64) -> impl Iterator<Item = f64> {
    std::iter::successors(Some(initial), |&h| Some(speed::tighter_stop(h)))
        .take(MAX_PAIRS + 1)
        .take_while(move |&h| h.is_finite() && h > 0.0 && h >= floor)
}

pub(crate) fn pressure_budget(bound: f64) -> f64 {
    let live_reference_count = 1.0;
    let cutoff_reference_count = 2.0;
    bound * REFERENCE_DRIFT_SHARE / pressure_score(live_reference_count, cutoff_reference_count)
}

pub(crate) fn stress_deck(stop: f64) -> String {
    format!("stress_{stop:e}")
}

fn supplied_check<T>(coarse_stop: f64, (actual, run): (f64, T)) -> Result<T, String> {
    let expected = speed::tighter_stop(coarse_stop);
    if actual != expected {
        return Err(format!(
            "the supplied check ran at {actual:e} Ha, expected {expected:e} Ha"
        ));
    }
    Ok(run)
}

pub(crate) struct Measured {
    sample: Sample,
    files: std::rc::Rc<super::engine::ColdDir>,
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

fn pressure_from_tensor(s: &Tensor) -> f64 {
    -trace(s)
}

impl Sample {
    pub(crate) fn pressure(&self) -> f64 {
        pressure_from_tensor(&self.stress_gpa)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Pair {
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
            && self.tight.stop_ha > 0.0
            && supplied_check(self.coarse.stop_ha, (self.tight.stop_ha, &self.tight)).is_ok()
            && self.tight.deck_sha256 != self.coarse.deck_sha256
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

    fn stress_converged(&self) -> bool {
        self.decade()
            && (0..3).all(|i| {
                (0..3).all(|j| {
                    let drift = (self.coarse.stress_gpa[i][j] - self.tight.stress_gpa[i][j]).abs();
                    drift + self.coarse.resolution_gpa[i][j] + self.tight.resolution_gpa[i][j]
                        <= self.budget_gpa
                })
            })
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

fn printed_tensor(code: Rival, stdout: &str) -> Result<Option<(Tensor, Tensor)>, String> {
    let header = match code {
        Rival::Abinit => "Cartesian components of stress tensor (hartree/bohr^3)",
        Rival::Qe => "(Ry/bohr**3)",
    };
    let Some((_, tail)) = stdout.rsplit_once(header) else {
        return Ok(None);
    };
    let mut s = [[0.0; 3]; 3];
    let mut u = s;
    let mut rows = match code {
        Rival::Abinit => tail.trim_start().lines(),
        Rival::Qe => {
            let mut rows = tail.lines();
            rows.next();
            rows
        }
    };
    for (i, (j, k)) in [(2, 1), (2, 0), (1, 0)].into_iter().enumerate() {
        let line = rows.next().unwrap_or_default();
        let invalid = || {
            format!(
                "stress_gpa: invalid tensor row {} after {header}: {line}",
                i + 1
            )
        };
        let mut words = line.split_whitespace();
        match code {
            Rival::Abinit => {
                let columns: Vec<_> = words.collect();
                let [a, b, diag, c, e, off] = columns.as_slice() else {
                    return Err(invalid());
                };
                if *a != format!("sigma({}", i + 1)
                    || *b != format!("{})=", i + 1)
                    || *c != format!("sigma({}", j + 1)
                    || *e != format!("{})=", k + 1)
                {
                    return Err(invalid());
                }
                (s[i][i], u[i][i]) = component(diag, GPA_PER_HA_BOHR3).ok_or_else(invalid)?;
                (s[j][k], u[j][k]) = component(off, GPA_PER_HA_BOHR3).ok_or_else(invalid)?;
                (s[k][j], u[k][j]) = (s[j][k], u[j][k]);
            }
            Rival::Qe => {
                for col in 0..3 {
                    (s[i][col], u[i][col]) = words
                        .next()
                        .and_then(|w| component(w, -GPA_PER_HA_BOHR3 / 2.0))
                        .ok_or_else(invalid)?;
                }
            }
        }
    }
    Ok(Some((s, u)))
}

fn why(f: Failure) -> String {
    match f {
        Failure::Engine(e) | Failure::Harness(e) => e,
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Observable {
    Pressure { bound_gpa: f64 },
    Stress { component_bound_gpa: f64 },
}

impl Observable {
    fn budget(self) -> f64 {
        match self {
            Self::Pressure { bound_gpa } => pressure_budget(bound_gpa),
            Self::Stress {
                component_bound_gpa,
            } => REFERENCE_DRIFT_SHARE * component_bound_gpa,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Pressure { .. } => "pressure",
            Self::Stress { .. } => "stress",
        }
    }
}

impl Rivals {
    pub(crate) fn pressure_observable(&self) -> Observable {
        Observable::Pressure {
            bound_gpa: self.settings.target.pressure_gpa,
        }
    }

    pub(crate) fn stress_sample(
        &self,
        job: &Job,
        jth: &[(String, Vec<u8>)],
        stop: f64,
        run: &Run,
        observable: Observable,
    ) -> Result<Measured, String> {
        let files = run.files.clone().ok_or("missing rival reference output")?;
        let quantity = observable.name();
        let read = || -> Result<Sample, String> {
            let (stress_gpa, resolution_gpa) = printed_tensor(job.code, &run.stdout)
                .ok()
                .flatten()
                .ok_or_else(|| format!("{quantity} unmeasured: missing full stress tensor"))?;
            let last = run
                .steps
                .last()
                .ok_or_else(|| format!("{quantity} unmeasured: no converged SCF steps"))?;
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
        };
        match read() {
            Ok(sample) => Ok(Measured { sample, files }),
            Err(reason) => {
                self.refused(job, &[(stop, &files)], &reason);
                Err(reason)
            }
        }
    }

    pub(crate) fn checked_reference(
        &self,
        job: &Job,
        jth: &[(String, Vec<u8>)],
        mut coarse: Measured,
        mut first: Option<(f64, &Run)>,
        observable: Observable,
        execution: (Clocks, Duration),
    ) -> Result<Pair, String> {
        let floor = self.settings.setup(job.code).stop_floor_ha.unwrap_or(0.0);
        let (clocks, timeout) = execution;
        let budget = observable.budget();
        let quantity = observable.name();
        let state = coarse.sample.moments.clone();
        let mut tried = false;
        for stop in stops(coarse.sample.stop_ha, floor).skip(1) {
            tried = true;
            let run;
            let next = match first.take() {
                Some((actual, supplied)) => {
                    supplied_check(coarse.sample.stop_ha, (actual, supplied)).map_err(|reason| {
                        let reason = format!("{quantity} unmeasured: {reason}");
                        let mut runs = vec![(coarse.sample.stop_ha, coarse.files.as_ref())];
                        if let Some(files) = &supplied.files {
                            runs.push((actual, files));
                        }
                        self.refused(job, &runs, &reason);
                        reason
                    })?
                }
                None => {
                    let start = self.refusals.borrow().len();
                    run = self
                        .run(job, jth, stop, Mode::Stress, clocks, timeout)
                        .map_err(why)
                        .inspect_err(|reason| self.include_coarse(job, &coarse, start, reason))?;
                    &run
                }
            };
            let start = self.refusals.borrow().len();
            let tight = self
                .stress_sample(job, jth, stop, next, observable)
                .inspect_err(|reason| self.include_coarse(job, &coarse, start, reason))?;
            let runs = [
                (coarse.sample.stop_ha, coarse.files.as_ref()),
                (stop, tight.files.as_ref()),
            ];
            if !job.cell.same_state(Some(&tight.sample.moments), &state)
                || !job.cell.same_state(Some(&state), &tight.sample.moments)
            {
                let reason =
                    format!("{quantity} unmeasured: the checked SCFs differ in magnetic state");
                self.refused(job, &runs, &reason);
                return Err(reason);
            }
            let pair = Pair::new(coarse.sample, tight.sample, budget);
            let passes = match observable {
                Observable::Pressure { .. } => pair.pressure(budget).is_some(),
                Observable::Stress { .. } => pair.stress_converged(),
            };
            if passes {
                return Ok(pair);
            }
            self.refused(
                job,
                &runs,
                &format!("{quantity} failed its {budget:e} GPa drift budget or pair validation"),
            );
            coarse = Measured {
                sample: pair.tight,
                files: tight.files,
            };
        }
        if stops(coarse.sample.stop_ha, floor).nth(1).is_none() {
            let reason = format!(
                "{quantity} unmeasured: no passing decade before the stop floor {floor:e} Ha"
            );
            if !tried {
                self.refused(job, &[(coarse.sample.stop_ha, &coarse.files)], &reason);
            }
            return Err(reason);
        }
        Err(format!(
            "{quantity} unmeasured: no passing pair in {MAX_PAIRS} decades"
        ))
    }
}
