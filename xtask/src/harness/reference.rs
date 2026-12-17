mod evidence;
pub(crate) use evidence::refusal_finding;

use super::{
    GPA_PER_HA_BOHR3,
    engine::{Failure, Run},
    reuse::sha256,
    rival::{Clocks, Job, Mode, Rival, RivalRun, Rivals},
    speed,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const REFERENCE_DRIFT_SHARE: f64 = 0.1;
const ABINIT_TOLVRS_START: f64 = 1e-12;
const ABINIT_TOLVRS_FLOOR: f64 = 1e-18;
pub(crate) const MAX_PAIRS: usize = 6;
const POLICY: u32 = 1;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum StopKind {
    Toldfe,
    Tolvrs,
    ConvThr,
}

impl Rival {
    pub(crate) fn stop_kind(self, mode: Mode) -> StopKind {
        match (self, mode) {
            (Self::Abinit, Mode::Stress | Mode::TimedStress) => StopKind::Tolvrs,
            (Self::Abinit, Mode::Energy) => StopKind::Toldfe,
            (Self::Qe, _) => StopKind::ConvThr,
        }
    }
}

impl StopKind {
    pub(crate) fn criterion(self) -> &'static str {
        match self {
            Self::Toldfe => "toldfe",
            Self::Tolvrs => "tolvrs",
            Self::ConvThr => "conv_thr",
        }
    }

    fn fixed_ladder(self) -> Option<(f64, f64)> {
        match self {
            Self::Tolvrs => Some((ABINIT_TOLVRS_START, ABINIT_TOLVRS_FLOOR)),
            Self::Toldfe | Self::ConvThr => None,
        }
    }

    pub(crate) fn needs_energy_run(self) -> bool {
        self == Self::Tolvrs
    }

    pub(crate) fn start(self) -> Option<f64> {
        self.fixed_ladder().map(|(start, _)| start)
    }

    pub(crate) fn start_or(self, energy_stop: f64) -> f64 {
        self.start().unwrap_or(energy_stop)
    }

    pub(crate) fn floor(self, energy_floor: f64) -> f64 {
        self.fixed_ladder().map_or(energy_floor, |(_, floor)| floor)
    }

    fn unit(self) -> &'static str {
        if self == Self::Tolvrs {
            " (tolvrs)"
        } else {
            " Ha"
        }
    }

    fn request(self, limit: f64) -> Stop {
        if self == Self::Tolvrs {
            Stop::Tolvrs(limit)
        } else {
            Stop::Energy(limit)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
enum Stop {
    #[serde(rename = "tolvrs")]
    Tolvrs(f64),
    #[serde(rename = "stop_ha")]
    Energy(f64),
}

impl Stop {
    fn value(self) -> f64 {
        match self {
            Self::Tolvrs(v) | Self::Energy(v) => v,
        }
    }

    fn serialize_request<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let field = match self {
            Self::Tolvrs(_) => "requested_tolvrs",
            Self::Energy(_) => "requested_stop_ha",
        };
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry(field, &self.value())?;
        map.end()
    }

    fn confirmation(self, run: &Run, observable: Observable) -> Result<Option<f64>, String> {
        match self {
            Self::Energy(_) => Ok(None),
            Self::Tolvrs(limit) => super::rival::confirmed_residual(&run.stdout, limit)
                .map(Some)
                .ok_or_else(|| {
                    format!(
                        "{} unmeasured: ABINIT did not confirm tolvrs {limit:e}",
                        observable.name()
                    )
                }),
        }
    }

    fn valid(self, kind: StopKind, residual: Option<f64>) -> bool {
        match (kind.fixed_ladder(), self) {
            (Some((start, floor)), Self::Tolvrs(limit)) => {
                stops(start, floor).any(|s| speed::same_stop(s, limit))
                    && residual.is_some_and(|r| (0.0..=limit).contains(&r))
            }
            (None, Self::Energy(_)) => true,
            _ => false,
        }
    }
}

pub(crate) fn score(live_gap: f64, cutoff_residual: f64) -> f64 {
    2.0 * live_gap + cutoff_residual
}

pub(crate) fn gap(ours: f64, theirs: f64) -> f64 {
    (ours - theirs).abs()
}

pub(crate) fn difference_gap(ours: [f64; 2], theirs: [f64; 2], atoms: f64) -> f64 {
    gap(ours[0] - ours[1], theirs[0] - theirs[1]) / atoms
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum Accuracy {
    Ours(Box<Ours>),
    Theirs(Theirs),
}

impl Accuracy {
    pub(crate) fn targets(&self) -> (f64, f64) {
        match self {
            Self::Ours(a) => (
                a.target_energy_difference_ha_per_atom,
                a.target_pressure_gpa,
            ),
            Self::Theirs(a) => (
                a.target_energy_difference_ha_per_atom,
                a.target_pressure_gpa,
            ),
        }
    }

    pub(crate) fn residuals(&self) -> [(&'static str, Option<f64>); 3] {
        let (e, e_abs, e_p) = match self {
            Self::Ours(a) => (a.e_ha_per_atom, a.e_abs_ha_per_atom, a.e_p_gpa),
            Self::Theirs(a) => (a.e_ha_per_atom, a.e_abs_ha_per_atom, a.e_p_gpa),
        };
        [
            ("e_ha_per_atom", e),
            ("e_abs_ha_per_atom", e_abs),
            ("e_p_gpa", e_p),
        ]
    }
}

impl<'de> Deserialize<'de> for Accuracy {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let map = serde_json::Map::deserialize(d)?;
        let ours = map.contains_key("bound");
        let value = serde_json::Value::Object(map);
        let parsed = match ours {
            true => serde_json::from_value(value).map(|a| Self::Ours(Box::new(a))),
            false => serde_json::from_value(value).map(Self::Theirs),
        };
        parsed.map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Ours {
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) d_ha_per_atom: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) d_e1_ha_per_atom: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) e2_orbitar_ha: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) e2_abinit_ha: Option<f64>,
    pub(crate) e2_unmeasured: [Option<String>; 2],
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) e_ha_per_atom: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) e_abs_ha_per_atom: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) basis: Option<String>,
    pub(crate) bound: String,
    pub(crate) target_energy_difference_ha_per_atom: f64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) p_orbitar_gpa: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) p_abinit_gpa: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) p_abinit_from: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) e_p_from: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) d_p_gpa: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) e_p_gpa: Option<f64>,
    pub(crate) bound_p: String,
    pub(crate) target_pressure_gpa: f64,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) pressure_holds: Option<bool>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) pressure_unmeasured: Option<String>,
    pub(crate) spin: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Theirs {
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) e_ha_per_atom: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) e_abs_ha_per_atom: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) e_p_gpa: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) p_gpa: Option<f64>,
    #[serde(default)]
    pub(crate) pressure_unmeasured: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(crate) basis: Option<String>,
    pub(crate) target_energy_difference_ha_per_atom: f64,
    pub(crate) target_pressure_gpa: f64,
}

pub(crate) fn stops(initial: f64, floor: f64) -> impl Iterator<Item = f64> {
    std::iter::successors(Some(initial), |&h| Some(speed::tighter_stop(h)))
        .take(MAX_PAIRS + 1)
        .take_while(move |&h| h.is_finite() && h > 0.0 && h >= floor)
}

pub(crate) fn pressure_budget(bound: f64) -> f64 {
    let live_reference_count = 1.0;
    let cutoff_reference_count = 2.0;
    bound * REFERENCE_DRIFT_SHARE / score(live_reference_count, cutoff_reference_count)
}

pub(crate) fn stress_decks(stop: f64) -> [String; 2] {
    [format!("stress_{stop:e}"), format!("stress_{stop:e}_retry")]
}

pub(crate) struct Measured {
    sample: Sample,
    files: std::rc::Rc<super::engine::ColdDir>,
}

type Tensor = [[f64; 3]; 3];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Sample {
    #[serde(flatten)]
    stop: Stop,
    #[serde(skip_serializing_if = "Option::is_none")]
    residual: Option<f64>,
    steps: usize,
    energy_ha: f64,
    stress_gpa: Tensor,
    resolution_gpa: Tensor,
    moments: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retried: Option<bool>,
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

#[derive(Clone, Copy, Debug)]
pub(crate) struct PressureReference {
    pub(crate) pressure_gpa: f64,
    pub(crate) resolution_gpa: f64,
    pub(crate) scatter_gpa: f64,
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
    pub(crate) fn coarse_stop(&self) -> f64 {
        self.coarse.stop.value()
    }

    pub(crate) fn pressure_reference(&self) -> PressureReference {
        PressureReference {
            pressure_gpa: self.tight.pressure(),
            resolution_gpa: trace(&self.tight.resolution_gpa),
            scatter_gpa: self.pressure_change_gpa,
        }
    }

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

    fn decade(&self, code: Rival) -> bool {
        self.policy == POLICY
            && self.budget_gpa.is_finite()
            && self.tight.stop.value().is_sign_positive()
            && speed::same_stop(
                speed::tighter_stop(self.coarse.stop.value()),
                self.tight.stop.value(),
            )
            && self.tight.deck_sha256 != self.coarse.deck_sha256
            && [&self.coarse, &self.tight].iter().all(|s| {
                s.stop.valid(code.stop_kind(Mode::Stress), s.residual)
                    && s.steps > 0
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
        [&self.coarse, &self.tight].iter().all(|sample| {
            let [plain, retry] = stress_decks(sample.stop.value());
            let ran = match sample.retried {
                Some(true) => vec![retry],
                Some(false) => vec![plain],
                None => vec![plain, retry],
            };
            ran.iter()
                .any(|key| decks.get(key) == Some(&sample.deck_sha256))
        })
    }

    fn stress_converged(&self, code: Rival) -> bool {
        self.decade(code)
            && (0..3).all(|i| {
                (0..3).all(|j| {
                    let drift = (self.coarse.stress_gpa[i][j] - self.tight.stress_gpa[i][j]).abs();
                    drift + self.coarse.resolution_gpa[i][j] + self.tight.resolution_gpa[i][j]
                        <= self.budget_gpa
                })
            })
    }

    pub(crate) fn pressure(&self, code: Rival, budget: f64) -> Option<f64> {
        let error = trace(&self.coarse.resolution_gpa) + trace(&self.tight.resolution_gpa);
        let drift = (self.coarse.pressure() - self.tight.pressure()).abs();
        (self.decade(code) && drift + error <= budget.min(self.budget_gpa))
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

pub(crate) fn printed_energy(code: Rival, stdout: &str) -> Option<(f64, f64)> {
    let (token, ha_per_unit) = match code {
        Rival::Qe => {
            let line =
                (stdout.lines()).rfind(|l| l.trim_start().starts_with("!    total energy"))?;
            (line.split_whitespace().rev().nth(1)?, 0.5)
        }
        Rival::Abinit => {
            let line = (stdout.lines()).rfind(|l| l.trim_start().starts_with("ETOT "))?;
            (line.split_whitespace().nth(2)?, 1.0)
        }
    };
    component(token, ha_per_unit)
}

pub(crate) fn printed_pressure(code: Rival, stdout: &str) -> Option<(f64, f64)> {
    let (stress, resolution) = printed_tensor(code, stdout).ok().flatten()?;
    Some((pressure_from_tensor(&stress), trace(&resolution)))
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
        stop: f64,
        run: &RivalRun,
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
            let stop = job.code.stop_kind(Mode::Stress).request(stop);
            let residual = stop.confirmation(run, observable)?;
            Ok(Sample {
                stop,
                residual,
                steps: run.steps.len(),
                energy_ha: last.free_energy_ha,
                stress_gpa,
                resolution_gpa,
                moments: job.code.adapter().moments(&run.stdout).unwrap_or_default(),
                retried: Some(run.retried),
                deck_sha256: run.deck_sha256.clone(),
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

    pub(crate) fn measure_reference(
        &self,
        job: &Job,
        jth: &[(String, Vec<u8>)],
        stop: f64,
        observable: Observable,
        execution: (Clocks, Duration),
    ) -> Result<Pair, String> {
        let run = self
            .run(job, jth, stop, Mode::Stress, execution.0, execution.1)
            .map_err(why)?;
        let coarse = self.stress_sample(job, stop, &run, observable)?;
        self.checked_reference(job, jth, coarse, observable, execution)
    }

    pub(crate) fn checked_reference(
        &self,
        job: &Job,
        jth: &[(String, Vec<u8>)],
        mut coarse: Measured,
        observable: Observable,
        execution: (Clocks, Duration),
    ) -> Result<Pair, String> {
        let kind = job.code.stop_kind(Mode::Stress);
        let floor = kind.floor(
            self.settings
                .setup(job.code)
                .stop_floor_ha
                .unwrap_or_default(),
        );
        let (clocks, timeout) = execution;
        let budget = observable.budget();
        let quantity = observable.name();
        let state = coarse.sample.moments.clone();
        let mut tried = false;
        for stop in stops(coarse.sample.stop.value(), floor).skip(1) {
            tried = true;
            let start = self.refusals.borrow().len();
            let next = self
                .run(job, jth, stop, Mode::Stress, clocks, timeout)
                .map_err(why)
                .inspect_err(|reason| self.include_coarse(job, &coarse, start, reason))?;
            let start = self.refusals.borrow().len();
            let tight = self
                .stress_sample(job, stop, &next, observable)
                .inspect_err(|reason| self.include_coarse(job, &coarse, start, reason))?;
            let runs = [
                (coarse.sample.stop.value(), coarse.files.as_ref()),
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
                Observable::Pressure { .. } => pair.pressure(job.code, budget).is_some(),
                Observable::Stress { .. } => pair.stress_converged(job.code),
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
        if stops(coarse.sample.stop.value(), floor).nth(1).is_none() {
            let unit = kind.unit();
            let reason = format!(
                "{quantity} unmeasured: no passing decade before the stop floor {floor:e}{unit}"
            );
            if !tried {
                self.refused(job, &[(coarse.sample.stop.value(), &coarse.files)], &reason);
            }
            return Err(reason);
        }
        Err(format!(
            "{quantity} unmeasured: no passing pair in {MAX_PAIRS} decades"
        ))
    }
}
