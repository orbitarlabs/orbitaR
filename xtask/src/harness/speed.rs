use super::rival::{Criterion, Rival};
use super::{
    Block, Metrics,
    engine::{self, Failure, Run, Step},
    load::{During, Gate, Reading},
};
use crate::case::Speed;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use statrs::statistics::{Data, Median, Statistics};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    num::{NonZeroU64, NonZeroUsize},
};

pub(crate) const DELTA_HA_PER_ATOM: f64 = 1e-4 / 27.211_386_245_988;
pub(crate) const TIGHTER: f64 = 10.0;
pub(crate) const SHARE: f64 = 1e-2;
pub(crate) const INPUT_STOP: &str = "the input's scf.energy_tolerance_ha";
pub(crate) const TUNED_STOP: &str = "TUNED.toml timed_stop";
const RECALIBRATE: &str = "recalibrate, then claim on new held-out variants";

pub(crate) struct ExitReading {
    pub(crate) energy_ha: f64,
    pub(crate) energy_resolution_ha: f64,
    pub(crate) pressure_gpa: f64,
    pub(crate) pressure_resolution_gpa: f64,
    pub(crate) reference: super::reference::PressureReference,
    pub(crate) budget_gpa: f64,
}

pub(crate) type ExitCheck<'a> = &'a dyn Fn(&Block, &Run) -> Result<ExitReading, String>;

pub(crate) struct Checks<'a> {
    pub(crate) guard: Option<f64>,
    pub(crate) exit: Option<ExitCheck<'a>>,
    pub(crate) misses: Misses,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Misses {
    Fatal,
    Collected,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Judged {
    pub(crate) energy_change_ha_per_atom: f64,
    pub(crate) energy_resolution_ha_per_atom: f64,
    pub(crate) energy_scatter_ha_per_atom: f64,
    pub(crate) energy_bound_ha_per_atom: f64,
    pub(crate) pressure_change_gpa: f64,
    pub(crate) pressure_resolution_gpa: f64,
    pub(crate) pressure_scatter_gpa: f64,
    pub(crate) pressure_bound_gpa: f64,
    pub(crate) passes: bool,
}

impl Judged {
    fn within(&self) -> bool {
        self.energy_change_ha_per_atom
            + self.energy_resolution_ha_per_atom
            + self.energy_scatter_ha_per_atom
            <= self.energy_bound_ha_per_atom
            && self.pressure_change_gpa + self.pressure_resolution_gpa + self.pressure_scatter_gpa
                <= self.pressure_bound_gpa
    }

    fn proven(&self) -> bool {
        let terms = [
            self.energy_change_ha_per_atom,
            self.energy_resolution_ha_per_atom,
            self.energy_scatter_ha_per_atom,
            self.energy_bound_ha_per_atom,
            self.pressure_change_gpa,
            self.pressure_resolution_gpa,
            self.pressure_scatter_gpa,
            self.pressure_bound_gpa,
        ];
        terms.iter().all(|t| *t >= 0.0) && self.passes && self.within()
    }
}

pub(crate) struct Gap<'a> {
    pub(crate) change: f64,
    pub(crate) resolutions: &'a [f64],
    pub(crate) scatter: f64,
}

pub(crate) fn judged(atoms: usize, energy_ha: Gap, pressure_gpa: Gap, budget_gpa: f64) -> Judged {
    let n = atoms as f64;
    let energy_change_ha_per_atom = energy_ha.change.abs() / n;
    let energy_resolution_ha_per_atom = energy_ha.resolutions.iter().sum::<f64>() / n;
    let energy_scatter_ha_per_atom = energy_ha.scatter.abs() / n;
    let energy_bound_ha_per_atom = SHARE * DELTA_HA_PER_ATOM;
    let pressure_change_gpa = pressure_gpa.change.abs();
    let pressure_resolution_gpa = pressure_gpa.resolutions.iter().sum::<f64>();
    let pressure_scatter_gpa = pressure_gpa.scatter.abs();
    let mut row = Judged {
        energy_change_ha_per_atom,
        energy_resolution_ha_per_atom,
        energy_scatter_ha_per_atom,
        energy_bound_ha_per_atom,
        pressure_change_gpa,
        pressure_resolution_gpa,
        pressure_scatter_gpa,
        pressure_bound_gpa: budget_gpa,
        passes: false,
    };
    row.passes = row.within();
    row
}

fn exit_row(at: &ExitReading, (e_ref, shift): (f64, f64), atoms: usize) -> Judged {
    let reference = at.reference;
    judged(
        atoms,
        Gap {
            change: at.energy_ha - e_ref,
            resolutions: &[at.energy_resolution_ha],
            scatter: shift,
        },
        Gap {
            change: at.pressure_gpa - reference.pressure_gpa,
            resolutions: &[at.pressure_resolution_gpa, reference.resolution_gpa],
            scatter: reference.scatter_gpa,
        },
        at.budget_gpa,
    )
}

pub(crate) type Runner<'a> = &'a dyn Fn(&Block, f64, Pass) -> Result<Run, Failure>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pass {
    Reference,
    Check,
    Timed,
}

pub(crate) struct Timed {
    pub(crate) stdout: String,
    pub(crate) runs: Vec<Run>,
    pub(crate) record: BlockRecord,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Code {
    Orbitar,
    #[serde(untagged)]
    Rival(Rival),
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Code::Orbitar => "orbitar",
            Code::Rival(rival) => rival.adapter().name(),
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct BlockRecord {
    pub(crate) code: Code,
    pub(crate) input: String,
    pub(crate) threads: NonZeroUsize,
    pub(crate) atoms: usize,
    pub(crate) e_ref_ha: Option<f64>,
    pub(crate) e_ref_shift_ha: Option<f64>,
    pub(crate) delta_ha: f64,
    pub(crate) warmup: Value,
    #[serde(default)]
    pub(crate) step_cap: Option<usize>,
    #[serde(default)]
    pub(crate) steps: Vec<usize>,
    #[serde(default)]
    pub(crate) e_ref_steps: Option<[usize; 2]>,
    pub(crate) t_delta_s: Vec<f64>,
    pub(crate) wall_s: Vec<f64>,
    #[serde(
        default,
        alias = "timed_stop_ha",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) timed_stop: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) timed_criterion: Option<Criterion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) timed_stop_source: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) exit_checks: Vec<Judged>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reference_stop: Option<f64>,
    pub(crate) peak_rss_bytes: Vec<u64>,
    pub(crate) peak_pss_bytes: Vec<u64>,
    pub(crate) losses: Vec<String>,
    #[serde(default)]
    pub(crate) load: Vec<Reading>,
    #[serde(default)]
    pub(crate) during: Vec<During>,
    pub(crate) noisy: bool,
    #[serde(flatten)]
    pub(crate) timing: Option<Timing>,
    pub(crate) rival: Option<Value>,
    pub(crate) accuracy: Option<super::reference::Accuracy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) refused: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) failed_peak_bytes: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) gamma: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) e_v2_ha: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) p_ref_gpa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pressure_reference: Option<super::reference::Pair>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) refused_pairs: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reuse_key: Option<super::reuse::Key>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) reused: Option<super::reuse::Source>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Timing {
    pub(crate) median_t_delta_s: f64,
    pub(crate) range_t_delta_s: [f64; 2],
    pub(crate) cv_t_delta: Option<f64>,
    pub(crate) median_peak_rss_bytes: f64,
    pub(crate) median_peak_pss_bytes: f64,
}

fn reference_key<'a>(b: &Block<'a>) -> (Code, &'a str, Vec<String>) {
    let lines = (b.rival.as_ref()).map_or_else(Vec::new, |job| job.layout.lines().to_vec());
    (b.code(), b.input, lines)
}

fn number(x: f64) -> Option<f64> {
    (!x.is_nan()).then_some(x)
}

pub(crate) fn time(
    run: Runner,
    blocks: &[Block],
    speed: &Speed,
    repeats: usize,
    seed: u64,
    gate: Option<&Gate>,
    checks: Checks,
) -> Result<(Vec<Timed>, Option<Failure>), Failure> {
    let Checks {
        guard,
        exit,
        misses,
    } = checks;
    for b in blocks {
        timed_stop(b)?;
        reference_stop(b)?;
    }
    type Key<'a> = (Code, &'a str, Vec<String>);
    let key = reference_key;
    let peaks: RefCell<Vec<(Comparable, Peak)>> = RefCell::default();
    type Owned = (Code, String, Vec<String>);
    let owned = |b: &Block| -> Owned {
        let (code, input, lines) = key(b);
        (code, input.to_owned(), lines)
    };
    let over: RefCell<BTreeMap<Owned, String>> = RefCell::default();
    let failed: RefCell<BTreeMap<Owned, Vec<u64>>> = RefCell::default();
    let run = |b: &Block, stop: f64, pass: Pass| {
        if let Some(why) = over.borrow().get(&owned(b)) {
            return Err(Failure::Engine(why.clone()));
        }
        engine::forget_peaks();
        let ran = run(b, stop, pass);
        let measured = match &ran {
            Ok(r) => Some([r.peak_rss_bytes, r.peak_pss_bytes]),
            Err(_) => engine::last_peaks(),
        };
        let measured = measured.map(peak_bytes);
        if let (Err(_), Some(bytes)) = (&ran, measured) {
            failed.borrow_mut().entry(owned(b)).or_default().push(bytes);
        }
        if let Some(limit) = guard
            && let Some(bytes) = measured
        {
            let peak = Peak {
                atoms: b.atoms,
                in_flight: b.in_flight().map_err(Failure::Harness)?,
                bytes: bytes as f64,
            };
            peaks.borrow_mut().push((b.comparable(), peak));
            if past_the_guard(bytes as f64, limit) {
                let why = format!(
                    "{}: refused after a run: its measured peak {:.2} GB passes the {} GB guard",
                    b.at(),
                    bytes as f64 / 1e9,
                    limit / 1e9
                );
                println!("speed: {why}");
                over.borrow_mut().entry(owned(b)).or_insert(why);
            }
        }
        ran.map_err(|f| named(b, f))
    };
    let mut fatal: Option<Failure> = None;
    let lost = |b: &Block, f: Failure| match (b.rival.is_some(), f) {
        (true, Failure::Engine(e)) => Ok(e),
        (_, f) => Err(f),
    };
    type Reference = Result<(f64, f64, [usize; 2]), String>;
    let mut references: BTreeMap<Key, Reference> = BTreeMap::new();
    let mut refused: BTreeMap<Key, String> = BTreeMap::new();
    let mut order: Vec<usize> = (0..blocks.len()).collect();
    if guard.is_some() {
        order.sort_by_key(|&i| blocks[i].atoms);
    }
    for b in order.into_iter().map(|i| &blocks[i]) {
        let key = key(b);
        if references.contains_key(&key) {
            continue;
        }
        if let Some(limit) = guard
            && let Some(why) = refusal(b, &peaks.borrow(), limit).map_err(Failure::Harness)?
        {
            println!("speed: {why}");
            references.insert(key.clone(), Err(why.clone()));
            refused.insert(key, why);
            continue;
        }
        let stop = reference_stop(b)?;
        let energy = |stop: f64, pass: Pass| -> Result<(f64, usize), Failure> {
            let reference = run(b, stop, pass)?;
            let last = reference.steps.last().ok_or_else(|| {
                Failure::Engine(format!("{}: no SCF step lines on stderr", b.at()))
            })?;
            Ok((last.free_energy_ha, reference.steps.len()))
        };
        let checked = energy(stop, Pass::Reference).and_then(|(e_ref, n)| {
            let (check, m) = energy(tighter_stop(stop), Pass::Check)?;
            let shift = check - e_ref;
            if !e_ref_holds(shift, delta_ha(b.atoms)) {
                return Err(Failure::Engine(format!(
                    "{}: E_ref moves by {shift:e} Ha at a {TIGHTER}× tighter stop, past {SHARE} δ · atoms",
                    b.at()
                )));
            }
            Ok((e_ref, shift, [n, m]))
        });
        if let Some(why) = over.borrow().get(&owned(b)).cloned() {
            references.insert(key.clone(), Err(why.clone()));
            refused.insert(key, why);
            continue;
        }
        let checked = match checked.map_err(|f| lost(b, f)) {
            Ok(pair) => Ok(pair),
            Err(Ok(loss)) if b.exit_checked() => {
                fatal = Some(Failure::Harness(format!(
                    "{}: no exit check at the frozen stop: E_ref lost: {loss}; {RECALIBRATE}",
                    b.at()
                )));
                break;
            }
            Err(Ok(loss)) => Err(loss),
            Err(Err(f)) => {
                fatal = Some(f);
                break;
            }
        };
        match &checked {
            Ok((e_ref, shift, [n, m])) => {
                println!(
                    "speed: {}: E_ref {e_ref} Ha after {n} steps, shift {shift:e} Ha after {m}",
                    b.at()
                )
            }
            Err(loss) => println!("speed: {}: E_ref lost: {loss}", b.at()),
        }
        references.insert(key, checked);
    }
    let e_ref = |b: &Block| -> Result<(f64, f64), Failure> {
        let &(e_ref, shift, _) = (references.get(&key(b)))
            .ok_or_else(|| Failure::Engine(format!("{}: no E_ref", b.at())))?
            .as_ref()
            .map_err(|e| Failure::Engine(e.clone()))?;
        Ok((e_ref, shift))
    };
    let reached = |b: &Block, run: &Run| {
        let met = settled(&run.steps, e_ref(b)?.0, delta_ha(b.atoms));
        met.map(|(_, t)| t).ok_or_else(|| {
            Failure::Engine(format!(
                "{}: the run never held |E − E_ref| < δ to its end",
                b.at()
            ))
        })
    };
    let exits: RefCell<Vec<Vec<Judged>>> =
        RefCell::new(blocks.iter().map(|_| Vec::new()).collect());
    let missed: RefCell<Vec<String>> = RefCell::default();
    let exit_holds = |i: usize, exit: ExitCheck, run: &Run| -> Result<(), Failure> {
        let b = &blocks[i];
        let unmade = |e: String| {
            Failure::Harness(format!(
                "{}: no exit check at the frozen stop: {e}; {RECALIBRATE}",
                b.at()
            ))
        };
        let reference = e_ref(b)?;
        let row = exit_row(&exit(b, run).map_err(unmade)?, reference, b.atoms);
        let miss = format!(
            "frozen stop for {} misses on {} at {} threads: {RECALIBRATE}; exit check {row:?}",
            b.code(),
            b.input,
            b.threads.unwrap_or(NonZeroUsize::MIN)
        );
        let passes = row.passes;
        exits.borrow_mut()[i].push(row);
        match (passes, misses) {
            (true, _) => Ok(()),
            (false, Misses::Collected) => {
                missed.borrow_mut().push(miss);
                Ok(())
            }
            (false, Misses::Fatal) => Err(Failure::Harness(miss)),
        }
    };
    let timed_run = |i: usize| -> Result<Result<(f64, Run), String>, Failure> {
        let b = &blocks[i];
        let ran = run(b, timed_stop(b)?, Pass::Timed);
        if let (Some(exit), Ok(r)) = (exit, &ran) {
            exit_holds(i, exit, r)?;
        }
        let attempt = ran.and_then(|r| match reached(b, &r) {
            Ok(t) => Ok((t, r)),
            Err(f) => {
                let bytes = peak_bytes([r.peak_rss_bytes, r.peak_pss_bytes]);
                failed.borrow_mut().entry(owned(b)).or_default().push(bytes);
                Err(f)
            }
        });
        let timed = match attempt {
            Ok(pair) => Ok(pair),
            Err(f) => Err(lost(b, f)?),
        };
        match &timed {
            Ok((t, r)) => println!(
                "speed: {}: T(δ) {t} s, wall {} s, {} steps",
                b.at(),
                r.seconds,
                r.steps.len()
            ),
            Err(loss) => println!("speed: {}: lost: {loss}", b.at()),
        }
        Ok(timed)
    };
    let load: RefCell<Vec<Vec<Reading>>> =
        RefCell::new(blocks.iter().map(|_| Vec::new()).collect());
    let during: RefCell<Vec<Vec<During>>> =
        RefCell::new(blocks.iter().map(|_| Vec::new()).collect());
    let gated = |i: usize| -> Result<Result<(f64, Run), String>, Failure> {
        let Some(gate) = gate else {
            return timed_run(i);
        };
        let at = blocks[i].at();
        let (reading, start) = gate.before(&at, speed)?;
        load.borrow_mut()[i].push(reading);
        let out = timed_run(i);
        during.borrow_mut()[i].push(gate.after(&at, speed, start)?);
        out
    };
    let mut warmups = vec![Value::Null; blocks.len()];
    for i in shuffled(seed, 0, blocks.len())
        .into_iter()
        .filter(|_| fatal.is_none())
    {
        let stopped = over.borrow().get(&owned(&blocks[i])).cloned();
        if let Some(why) = refused.get(&key(&blocks[i])).cloned().or(stopped) {
            warmups[i] = json!({ "refused": why });
            continue;
        }
        warmups[i] = match gated(i) {
            Err(f) => {
                fatal = Some(f);
                break;
            }
            Ok(Ok((t, warm))) => {
                json!({ "t_delta_s": t, "wall_s": warm.seconds, "peak_rss_bytes": warm.peak_rss_bytes, "peak_pss_bytes": warm.peak_pss_bytes, "steps": warm.steps.len() })
            }
            Ok(Err(loss)) => json!({ "loss": loss }),
        };
    }
    let mut runs: Vec<Vec<Run>> = blocks.iter().map(|_| Vec::new()).collect();
    let mut times: Vec<Vec<f64>> = blocks.iter().map(|_| Vec::new()).collect();
    let mut losses: Vec<Vec<String>> = blocks.iter().map(|_| Vec::new()).collect();
    let mut target: Vec<usize> = (blocks.iter())
        .map(|b| match refused.contains_key(&key(b)) {
            true => 0,
            false => repeats,
        })
        .collect();
    'rounds: for round in 1.. {
        if fatal.is_some() {
            break;
        }
        let due: Vec<usize> = (0..blocks.len())
            .filter(|&i| runs[i].len() + losses[i].len() < target[i])
            .filter(|&i| !over.borrow().contains_key(&owned(&blocks[i])))
            .collect();
        if due.is_empty() {
            let grown: Vec<usize> = (0..blocks.len())
                .filter(|&i| target[i] == repeats && runs_for(&times[i], speed, repeats) > repeats)
                .collect();
            if grown.is_empty() {
                break;
            }
            grown
                .into_iter()
                .for_each(|i| target[i] = runs_for(&times[i], speed, repeats));
            continue;
        }
        for k in shuffled(seed, round, due.len()) {
            let (b, i) = (&blocks[due[k]], due[k]);
            match gated(i) {
                Err(f) => {
                    fatal = Some(f);
                    break 'rounds;
                }
                Ok(Ok((t, next))) => {
                    if b.rival.is_none()
                        && let Err(f) = engine::same_output(&runs[i], &next)
                    {
                        let bytes = peak_bytes([next.peak_rss_bytes, next.peak_pss_bytes]);
                        failed.borrow_mut().entry(owned(b)).or_default().push(bytes);
                        fatal = Some(named(b, f));
                        break 'rounds;
                    }
                    times[i].push(t);
                    runs[i].push(next);
                }
                Ok(Err(loss)) => losses[i].push(loss),
            }
        }
    }
    let timed = (blocks
        .iter()
        .enumerate()
        .zip(runs)
        .zip(times)
        .zip(warmups)
        .zip(losses)
        .zip(load.into_inner())
        .zip(during.into_inner())
        .zip(exits.into_inner()))
    .map(
        |((((((((_, b), runs), t), warmup), losses), load), during), exit_checks)| {
            let refusal =
                (refused.get(&key(b)).cloned()).or_else(|| over.borrow().get(&owned(b)).cloned());
            let noisy = refusal.is_none() && noisy(&t, losses.len(), repeats);
            let rss: Vec<u64> = runs.iter().map(|r| r.peak_rss_bytes).collect();
            let pss: Vec<u64> = runs.iter().map(|r| r.peak_pss_bytes).collect();
            let (e_ref_ha, e_ref_shift_ha, e_ref_steps) =
                (references.get(&key(b)).and_then(|r| r.as_ref().ok()))
                    .map_or((None, None, None), |&(e, s, n)| (Some(e), Some(s), Some(n)));
            let record = BlockRecord {
                code: b.code(),
                input: b.input.to_owned(),
                threads: b.threads.unwrap_or(NonZeroUsize::MIN),
                atoms: b.atoms,
                e_ref_ha,
                e_ref_shift_ha,
                delta_ha: delta_ha(b.atoms),
                warmup,
                step_cap: b.step_cap(),
                steps: runs.iter().map(|r| r.steps.len()).collect(),
                e_ref_steps,
                wall_s: runs.iter().map(|r| r.seconds).collect(),
                timed_stop: (b.stop()).map(|s| b.criterion().map_or(s, |c| c.as_written(s))),
                timed_criterion: b.criterion(),
                timed_stop_source: (b.stop()).map(|_| {
                    match b.exit_checked() {
                        true => TUNED_STOP,
                        false => INPUT_STOP,
                    }
                    .to_owned()
                }),
                reference_stop: (b.rival.is_none() && b.exit_checked())
                    .then(|| reference_stop(b).ok())
                    .flatten(),
                exit_checks,
                timing: timing(&t, &rss, &pss),
                peak_rss_bytes: rss,
                peak_pss_bytes: pss,
                losses,
                load,
                during,
                rival: (b.rival.as_ref()).map(|r| {
                    let claim = r.claim.as_ref();
                    json!({
                        "cutoff_ha": r.cutoff_ha,
                        "layout": r.layout,
                        "fitted": r.layout.added_to(&r.frozen),
                        "thread_env": super::rival::thread_env(&r.layout),
                        "mixing": r.mixing,
                        "mpiexec": r.mpiexec,
                        "datasets": claim.map(|c| &c.files),
                        "stop_floor_ha": claim.and_then(|c| c.floor_ha),
                        "busy_cores": claim.map(|c| c.busy_cores),
                    })
                }),
                accuracy: None,
                refused: refusal,
                failed_peak_bytes: failed.borrow().get(&owned(b)).cloned().unwrap_or_default(),
                gamma: b.gamma(),
                e_v2_ha: None,
                p_ref_gpa: None,
                pressure_reference: None,
                refused_pairs: Vec::new(),
                reuse_key: None,
                reused: None,
                noisy,
                t_delta_s: t,
            };
            Timed {
                stdout: runs.first().map(|r| r.stdout.clone()).unwrap_or_default(),
                runs,
                record,
            }
        },
    )
    .collect();
    let missed = missed.into_inner();
    let fatal = fatal.or_else(|| (!missed.is_empty()).then(|| Failure::Harness(missed.join("; "))));
    Ok((timed, fatal))
}

pub(crate) fn memory(records: &[&BlockRecord], logs: Logs) -> Metrics {
    let mut by_atoms: BTreeMap<usize, f64> = BTreeMap::new();
    for r in (records.iter()).filter(|r| r.code == Code::Orbitar && r.refused.is_none()) {
        let rss = (r.timing.as_ref()).map_or(f64::NAN, |t| t.median_peak_rss_bytes);
        let worst = by_atoms.entry(r.atoms).or_insert(rss);
        *worst = super::worst(*worst, rss);
    }
    let mut sizes = by_atoms.iter().rev();
    let exponent = match (sizes.next(), sizes.next()) {
        (Some((&n, &big)), Some((&m, &small))) => {
            logs.ln(big / small) / logs.ln(n as f64 / m as f64)
        }
        _ => f64::NAN,
    };
    Metrics::from([(RSS_EXPONENT.to_owned(), exponent)])
}

pub(crate) fn abinit_block<'a>(
    records: impl IntoIterator<Item = &'a BlockRecord>,
    input: &str,
) -> Option<&'a BlockRecord> {
    (records.into_iter()).find(|r| r.code == Code::Rival(Rival::Abinit) && r.input == input)
}

pub(crate) fn one_stop_source(blocks: &[BlockRecord]) -> Result<(), String> {
    let (frozen, other): (Vec<&BlockRecord>, Vec<&BlockRecord>) =
        (blocks.iter()).partition(|b| b.timed_stop_source.as_deref() == Some(TUNED_STOP));
    match (frozen.first(), other.first()) {
        (Some(f), Some(o)) => Err(format!(
            "holds a TUNED.toml timed stop for {} {} at {} threads but not for {} {} at {} threads; every block holds one, or none does",
            f.code, f.input, f.threads, o.code, o.input, o.threads
        )),
        _ => Ok(()),
    }
}

fn exits_hold(
    root: &std::path::Path,
    block: &BlockRecord,
    at: &str,
    rows: ExitRows,
) -> Result<(), String> {
    let warm = usize::from(block.warmup["t_delta_s"].as_f64().is_some());
    let runs = block.t_delta_s.len() + warm;
    if rows == ExitRows::Proven && block.exit_checks.len() != runs {
        return Err(format!(
            "holds for {at} {} exit checks for {runs} runs to accuracy at a TUNED.toml stop; each such run gives one",
            block.exit_checks.len()
        ));
    }
    let budget =
        super::reference::pressure_budget(super::rival::settings(root)?.target.pressure_gpa);
    let energy_scatter = block
        .e_ref_shift_ha
        .map(|shift| shift.abs() / block.atoms as f64);
    let pair_start = match block.code {
        Code::Orbitar => block.reference_stop,
        Code::Rival(_) => (block.pressure_reference.as_ref()).map(|pair| pair.coarse_stop()),
    };
    if let Some(stop) = block.timed_stop.filter(|_| !block.exit_checks.is_empty()) {
        let written = (pair_start.zip(block.timed_criterion)).map(|(p, c)| c.as_written(p));
        if !written.is_some_and(|p| super::rival::pair_fits(p, stop)) {
            return Err(format!(
                "holds for {at} exit checks against a pressure pair that starts at {written:?}, not at or below its \
                 frozen stop {stop:e}"
            ));
        }
    }
    let pressure_scatter = match block.code {
        Code::Orbitar => None,
        Code::Rival(_) => Some(
            (block.pressure_reference.as_ref()).map(|pair| pair.pressure_reference().scatter_gpa),
        ),
    };
    for row in &block.exit_checks {
        if rows == ExitRows::Proven && !row.proven() {
            return Err(format!(
                "holds for {at} an exit check that its own numbers do not pass: {row:?}; the frozen stop needs recalibration"
            ));
        }
        if row.energy_bound_ha_per_atom != SHARE * DELTA_HA_PER_ATOM {
            return Err(format!(
                "holds for {at} an exit check on a {:e} Ha per atom energy bound, but SHARE · δ is {:e} Ha per atom",
                row.energy_bound_ha_per_atom,
                SHARE * DELTA_HA_PER_ATOM
            ));
        }
        if row.pressure_bound_gpa != budget {
            return Err(format!(
                "holds for {at} an exit check on a {:e} GPa pressure bound, but {}'s pressure budget is {budget:e} GPa",
                row.pressure_bound_gpa,
                super::rival::SETTINGS
            ));
        }
        if energy_scatter != Some(row.energy_scatter_ha_per_atom) {
            return Err(format!(
                "holds for {at} an exit check whose E_ref scatter {:e} Ha per atom is not its block's E_ref shift per atom",
                row.energy_scatter_ha_per_atom
            ));
        }
        if pressure_scatter.is_some_and(|pair| pair != Some(row.pressure_scatter_gpa)) {
            return Err(format!(
                "holds for {at} an exit check whose pressure scatter {:e} GPa is not its block's pressure pair change",
                row.pressure_scatter_gpa
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExitRows {
    Proven,
    Evidence,
}

pub(crate) fn samples_hold(
    root: &std::path::Path,
    block: &BlockRecord,
    rows: ExitRows,
) -> Result<(), String> {
    let at = format!(
        "{} {} at {} threads",
        block.code, block.input, block.threads
    );
    let own = Criterion::timed(match block.code {
        Code::Orbitar => None,
        Code::Rival(code) => Some(code),
    });
    match (block.timed_stop_source.as_deref(), block.timed_criterion) {
        (Some(TUNED_STOP), Some(criterion)) if criterion == own => {
            if block.timed_stop.is_none() {
                return Err(format!(
                    "holds for {at} a TUNED.toml timed stop on {} without its value",
                    own.name()
                ));
            }
            exits_hold(root, block, &at, rows)?;
        }
        (Some(TUNED_STOP), criterion) => {
            return Err(format!(
                "holds for {at} a TUNED.toml timed stop on {}, but its code's timed criterion is {}",
                criterion.map_or("no criterion", Criterion::name),
                own.name()
            ));
        }
        (_, Some(criterion)) => {
            return Err(format!(
                "holds for {at} a timed criterion {} without a TUNED.toml timed stop",
                criterion.name()
            ));
        }
        _ if !block.exit_checks.is_empty() => {
            return Err(format!(
                "holds for {at} exit checks without a TUNED.toml timed stop"
            ));
        }
        _ => {}
    }
    let runs = block.t_delta_s.len();
    let lengths = [
        block.wall_s.len(),
        block.peak_rss_bytes.len(),
        block.peak_pss_bytes.len(),
    ];
    if lengths.iter().any(|&n| n != runs) {
        return Err(format!(
            "holds for {at} {runs} times to accuracy, {} wall times, {} RSS peaks and {} PSS peaks; each run gives one of each",
            lengths[0], lengths[1], lengths[2]
        ));
    }
    let warm = |key: &str| &block.warmup[key];
    let warmup = match (warm("t_delta_s").as_f64(), warm("wall_s").as_f64()) {
        (Some(t), Some(wall)) => Some((t, wall)),
        _ if warm("t_delta_s").is_null() && warm("wall_s").is_null() => None,
        (Some(_), None) => return Err(format!("measures the warm-up of {at} without its wall_s")),
        (None, _) => {
            return Err(format!(
                "measures the warm-up of {at} without its t_delta_s"
            ));
        }
    };
    let pairs = (block.t_delta_s.iter().copied())
        .zip(block.wall_s.iter().copied())
        .chain(warmup);
    for (t, wall) in pairs {
        if !(t > 0.0 && t <= wall && wall.is_finite()) {
            return Err(format!(
                "times {at} to accuracy in {t} s of a {wall} s run; a run reaches accuracy within (0, wall]"
            ));
        }
    }
    if block.timing
        != timing(
            &block.t_delta_s,
            &block.peak_rss_bytes,
            &block.peak_pss_bytes,
        )
    {
        return Err(format!(
            "the speed block of {at} sums up other numbers than its samples give"
        ));
    }
    Ok(())
}

pub(crate) fn timing(t: &[f64], rss: &[u64], pss: &[u64]) -> Option<Timing> {
    let (low, high) = (t.iter()).fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), &x| {
        (l.min(x), h.max(x))
    });
    let bytes = |b: &[u64]| median(&b.iter().map(|&x| x as f64).collect::<Vec<_>>());
    (!t.is_empty()).then(|| Timing {
        median_t_delta_s: median(t),
        range_t_delta_s: [low, high],
        cv_t_delta: number(cv(t)),
        median_peak_rss_bytes: bytes(rss),
        median_peak_pss_bytes: bytes(pss),
    })
}

pub(crate) const RSS_EXPONENT: &str = "rss_exponent";
pub(crate) const T_DELTA_EXPONENT: &str = "t_delta_exponent";
pub(crate) const PSS_EXPONENT: &str = "pss_exponent";
pub(crate) const SERIES: [&str; 2] = [T_DELTA_EXPONENT, PSS_EXPONENT];

pub(crate) struct Expected<'a> {
    pub(crate) code: Code,
    pub(crate) input: &'a str,
    pub(crate) atoms: usize,
    pub(crate) skipped: Option<&'a str>,
}

struct Point<'a> {
    expected: &'a Expected<'a>,
    status: String,
    t_delta_s: Option<f64>,
    pss_bytes: Option<f64>,
    polled: [usize; 2],
}

pub(crate) struct Series {
    pub(crate) entries: Value,
    pub(crate) exponents: Metrics,
    pub(crate) holes: Vec<String>,
}

pub(crate) fn series(records: &[&BlockRecord], expected: &[Expected], logs: Logs) -> Series {
    let mut codes: Vec<Code> = expected.iter().map(|e| e.code).collect();
    codes.sort();
    codes.dedup();
    let (mut entries, mut exponents, mut holes) = (Vec::new(), Metrics::new(), Vec::new());
    for code in codes {
        let mut points: Vec<Point> = Vec::new();
        for e in expected.iter().filter(|e| e.code == code) {
            let record = (records.iter())
                .find(|r| r.code == code && r.input == e.input)
                .copied();
            let t_delta = record
                .and_then(|r| r.timing.as_ref())
                .map(|t| t.median_t_delta_s);
            let measured: Vec<f64> = (record.into_iter())
                .flat_map(|r| r.peak_pss_bytes.iter())
                .filter(|&&bytes| bytes > 0)
                .map(|&bytes| bytes as f64)
                .collect();
            let pss = (!measured.is_empty()).then(|| median(&measured));
            let runs = record.map_or(0, |r| r.peak_pss_bytes.len());
            let status = match (record, e.skipped) {
                (None, Some(why)) => format!("skipped: {why}"),
                (None, None) => "no block".to_owned(),
                (Some(r), _) if r.refused.is_some() => "refused".to_owned(),
                (Some(r), _) if t_delta.is_none() => format!("lost: {} losses", r.losses.len()),
                (Some(_), _) if pss.is_none() => "pss unmeasured: no Pss poll landed".to_owned(),
                (Some(_), _) => "measured".to_owned(),
            };
            if status != "measured" {
                holes.push(format!("{code} {}: {status}", e.input));
            }
            points.push(Point {
                expected: e,
                status,
                t_delta_s: t_delta,
                pss_bytes: pss,
                polled: [measured.len(), runs],
            });
        }
        points.sort_by_key(|p| (p.expected.atoms, p.expected.input));
        let fit = |y: fn(&Point) -> Option<f64>| {
            let sized: Option<Vec<(NonZeroU64, f64)>> = (points.iter())
                .filter_map(|p| Some((p.expected.atoms, y(p)?)))
                .map(|(atoms, value)| Some((NonZeroU64::new(u64::try_from(atoms).ok()?)?, value)))
                .collect();
            sized.map_or(f64::NAN, |sized| log_log_slope(&sized, logs))
        };
        let (t_alpha, pss_alpha) = (fit(|p| p.t_delta_s), fit(|p| p.pss_bytes));
        exponents.insert(format!("{T_DELTA_EXPONENT}_{code}"), t_alpha);
        exponents.insert(format!("{PSS_EXPONENT}_{code}"), pss_alpha);
        let full = points.iter().all(|p| p.status == "measured");
        entries.push(json!({
            "code": code,
            "coverage": if full { "full" } else { "partial" },
            "t_delta_exponent": finite(t_alpha),
            "pss_exponent": finite(pss_alpha),
            "points": (points.iter()).map(|p| json!({
                "input": p.expected.input,
                "atoms": p.expected.atoms,
                "status": p.status,
                "median_t_delta_s": p.t_delta_s,
                "median_peak_pss_bytes": p.pss_bytes,
                "pss_polled_runs": p.polled,
            })).collect::<Vec<_>>(),
        }));
    }
    Series {
        entries: Value::Array(entries),
        exponents,
        holes,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Logs {
    Platform,
    Pinned,
}

impl Logs {
    pub fn of_schema(schema: u64) -> Option<Logs> {
        match schema {
            4 => Some(Logs::Platform),
            5 | 6 => Some(Logs::Pinned),
            _ => None,
        }
    }

    fn ln(self, x: f64) -> f64 {
        match self {
            Logs::Platform => x.ln(),
            Logs::Pinned => libm::log(x),
        }
    }

    fn exp(self, x: f64) -> f64 {
        match self {
            Logs::Platform => x.exp(),
            Logs::Pinned => libm::exp(x),
        }
    }

    pub fn geometric_mean(self, values: &[f64]) -> f64 {
        let (mut count, mut sum) = (0.0, 0.0);
        for &x in values {
            count += 1.0;
            sum += self.ln(x);
        }
        self.exp(sum / count)
    }
}

pub fn log_log_slope(sized: &[(NonZeroU64, f64)], logs: Logs) -> f64 {
    let points: Vec<(f64, f64)> = (sized.iter())
        .map(|&(atoms, y)| (logs.ln(atoms.get() as f64), logs.ln(y)))
        .collect();
    let n = points.len() as f64;
    let (mx, my) = (
        points.iter().map(|p| p.0).sum::<f64>() / n,
        points.iter().map(|p| p.1).sum::<f64>() / n,
    );
    let sxx: f64 = points.iter().map(|p| (p.0 - mx) * (p.0 - mx)).sum();
    let sxy: f64 = points.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    match sxx > 0.0 {
        true => sxy / sxx,
        false => f64::NAN,
    }
}

pub const PEAK_PSS_GUARD_BYTES: f64 = 14e9;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Peak {
    pub atoms: usize,
    pub in_flight: usize,
    pub bytes: f64,
}

pub fn estimated_peak(smaller: &[Peak], atoms: usize, in_flight: usize) -> Option<f64> {
    let largest = |below: usize| {
        (smaller.iter())
            .filter(|p| p.atoms < below)
            .max_by(|a, b| (a.atoms.cmp(&b.atoms)).then(a.bytes.total_cmp(&b.bytes)))
    };
    let m = largest(atoms)?;
    let size = atoms as f64 / m.atoms as f64;
    let dense = size.powi(2) * in_flight as f64 / m.in_flight as f64;
    let fitted = largest(m.atoms)
        .map(|l| (m.bytes / l.bytes).ln() / (m.atoms as f64 / l.atoms as f64).ln())
        .filter(|alpha| alpha.is_finite())
        .map_or(0.0, |alpha| size.powf(alpha));
    Some(m.bytes * dense.max(fitted))
}

pub fn past_the_guard(bytes: f64, limit: f64) -> bool {
    bytes > limit
}

pub(crate) fn peak_bytes([rss, pss]: [u64; 2]) -> u64 {
    rss.max(pss)
}

pub(crate) type Comparable = (Code, String, Option<NonZeroUsize>, Vec<String>);

pub const ORBITAR_SOLVES_IN_FLIGHT: usize = 2;

fn refusal(b: &Block, peaks: &[(Comparable, Peak)], limit: f64) -> Result<Option<String>, String> {
    let same = b.comparable();
    let smaller: Vec<Peak> = (peaks.iter())
        .filter(|(of, _)| *of == same)
        .map(|(_, peak)| *peak)
        .collect();
    let estimate = estimated_peak(&smaller, b.atoms, b.in_flight()?);
    Ok(estimate.filter(|&e| past_the_guard(e, limit)).map(|e| {
        format!(
            "{}: refused before it runs: its peak memory estimate {:.2} GB from the smaller sizes of {} passes the {} \
             GB guard",
            b.at(),
            e / 1e9,
            b.code(),
            limit / 1e9
        )
    }))
}

pub(crate) const R_MIN: f64 = 1.0;
pub const G_MIN: f64 = 1.0;
pub const G_M4: f64 = 1.25;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Milestone {
    #[default]
    M3,
    M4,
}

impl Milestone {
    pub(crate) fn g_holds(self, g: f64, low: f64) -> bool {
        match self {
            Milestone::M3 => low >= G_MIN,
            Milestone::M4 => g >= G_M4 && low > G_MIN,
        }
    }

    fn g_point_min(self) -> Option<f64> {
        match self {
            Milestone::M3 => None,
            Milestone::M4 => Some(G_M4),
        }
    }
}

pub const G_RESAMPLES: usize = 10_000;
pub const G_SEED: u64 = 0x2026_1113_0095_0001;
const R_POLLS: u32 = 20;

pub(crate) struct Compared {
    pub(crate) entries: Vec<Value>,
    pub(crate) failures: Vec<String>,
    pub(crate) lines: Vec<String>,
}

pub(crate) fn versus(records: &[&BlockRecord], milestone: Milestone, logs: Logs) -> Compared {
    let timed = records;
    let lost = |i: usize, values: Vec<f64>| -> Vec<f64> {
        let losses = timed[i].losses.len();
        (values.into_iter())
            .chain(std::iter::repeat_n(f64::INFINITY, losses))
            .collect()
    };
    let runs = |i: usize| lost(i, timed[i].t_delta_s.clone());
    let times = |i: usize| median(&runs(i));
    let pss = |i: usize| {
        lost(
            i,
            timed[i].peak_pss_bytes.iter().map(|&b| b as f64).collect(),
        )
    };
    let pss = |i: usize| median(&pss(i));
    let walls = |i: usize| median(&lost(i, timed[i].wall_s.clone()));
    let mut codes: Vec<Rival> = (records.iter())
        .filter_map(|b| match b.code {
            Code::Rival(code) => Some(code),
            Code::Orbitar => None,
        })
        .collect();
    codes.sort_by_key(|&code| Code::Rival(code));
    codes.dedup();
    let (mut entries, mut failures, mut lines) = (Vec::new(), Vec::new(), Vec::new());
    for code in codes {
        let (mut pairs, mut t_ratios, mut pss_ratios) = (Vec::new(), Vec::new(), Vec::new());
        let (mut t_runs, mut wall_ratios) = (Vec::new(), Vec::new());
        let mut stops = BTreeSet::new();
        let mut unproven = false;
        for (r, b) in (records.iter().enumerate()).filter(|(_, b)| b.code == Code::Rival(code)) {
            let Some(o) = (0..records.len()).find(|&o| {
                records[o].code == Code::Orbitar
                    && records[o].input == b.input
                    && records[o].threads == b.threads
            }) else {
                failures.push(format!(
                    "{}: {} at {} threads: orbitaR has no block of the same input and threads",
                    b.code, b.input, b.threads
                ));
                continue;
            };
            if timed[r].refused.is_some() || timed[o].refused.is_some() {
                continue;
            }
            let (t_delta, peak_pss) = ([times(r), times(o)], [pss(r), pss(o)]);
            let (t, m) = (t_delta[0] / t_delta[1], peak_pss[0] / peak_pss[1]);
            let wall = [walls(r), walls(o)];
            for b in [timed[r], timed[o]] {
                match (b.timed_stop, &b.timed_stop_source) {
                    (Some(stop), Some(source)) => {
                        let unit = b.timed_criterion.map_or("Ha", Criterion::unit);
                        _ = stops.insert((source.clone(), unit, stop.to_bits()))
                    }
                    _ => unproven = true,
                }
            }
            wall_ratios.push(wall[0] / wall[1]);
            let shortest = (timed[r].wall_s.iter())
                .chain(&timed[o].wall_s)
                .copied()
                .fold(f64::INFINITY, f64::min);
            let in_r = shortest >= (engine::POLL * R_POLLS).as_secs_f64();
            t_ratios.push(t);
            t_runs.push([runs(r), runs(o)]);
            if in_r {
                pss_ratios.push(m);
            }
            pairs.push(json!({
                "input": b.input,
                "threads": b.threads.get(),
                "medians_t_delta_s": t_delta.map(finite),
                "medians_peak_pss_bytes": peak_pss.map(finite),
                "t_ratio": finite(t),
                "medians_wall_s": wall.map(finite),
                "wall_ratio": finite(wall[0] / wall[1]),
                "pss_ratio": finite(m),
                "in_r": in_r,
                "shortest_run_s": finite(shortest),
                "losses": timed[r].losses.len(),
            }));
        }
        let (n, long) = (pairs.len(), pss_ratios.len());
        let (g, r) = (
            logs.geometric_mean(&t_ratios),
            logs.geometric_mean(&pss_ratios),
        );
        let [low, high] = g_interval(&t_runs, G_RESAMPLES, G_SEED, logs);
        let g_wall = logs.geometric_mean(&wall_ratios);
        let name = Code::Rival(code);
        if long == 0 {
            failures.push(format!(
                "R against {name} is unmeasured: no pair whose runs all last {R_POLLS} RSS polls ({} s)",
                (engine::POLL * R_POLLS).as_secs_f64()
            ));
        } else if !r_holds(r) {
            failures.push(format!(
                "R against {name} = {r} over {long} pairs is below {R_MIN}: orbitaR holds more memory"
            ));
        }
        let bar = match milestone {
            Milestone::M3 => format!("lower ≥ {G_MIN}"),
            Milestone::M4 => format!("M4: G ≥ {G_M4}, lower > {G_MIN}"),
        };
        if !milestone.g_holds(g, low) {
            failures.push(match milestone {
                Milestone::M3 => format!(
                    "G against {name} = {g} over {n} pairs has a 95% CI [{low}, {high}] whose lower bound is not at \
                     least {G_MIN}: orbitaR is not shown faster"
                ),
                Milestone::M4 => format!(
                    "G against {name} = {g} over {n} pairs with a 95% CI [{low}, {high}] misses M4 (README Benchmark status): G ≥ \
                     {G_M4} and a lower bound > {G_MIN}"
                ),
            });
        }
        lines.push(format!(
            "versus {name}: R {r} (judged, ≥ {R_MIN}) over {long} pairs, G {g} with 95% CI [{low}, {high}] (judged, \
             {bar}) over {n} pairs; G on wall to exit {g_wall} (not judged)"
        ));
        entries.push(json!({
            "code": name,
            "r": finite(r),
            "r_min": R_MIN,
            "g": finite(g),
            "g_ci": [finite(low), finite(high)],
            "g_wall": finite(g_wall),
            "wall_stop": wall_stop(&stops, unproven),
            "g_min": G_MIN,
            "milestone": milestone,
            "g_point_min": milestone.g_point_min(),
            "g_resamples": G_RESAMPLES,
            "g_seed": G_SEED,
            "g_judged": true,
            "pairs": pairs,
        }));
    }
    Compared {
        entries,
        failures,
        lines,
    }
}

fn finite(x: f64) -> Value {
    if x.is_finite() {
        json!(x)
    } else {
        json!(x.to_string())
    }
}

pub(crate) fn read_finite(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok())
}

pub(crate) fn r_holds(r: f64) -> bool {
    r >= R_MIN
}

pub fn g_interval(pairs: &[[Vec<f64>; 2]], resamples: usize, seed: u64, logs: Logs) -> [f64; 2] {
    let mut state = seed;
    let mut draw = |runs: &[f64]| -> f64 {
        let n = runs.len() as u128;
        let drawn: Vec<f64> = (0..runs.len())
            .map(|_| runs[((u128::from(engine::splitmix(&mut state)) * n) >> 64) as usize])
            .collect();
        median(&drawn)
    };
    let mut g: Vec<f64> = (0..resamples)
        .map(|_| {
            let ratios: Vec<f64> = (pairs.iter())
                .map(|[rival, ours]| draw(rival) / draw(ours))
                .collect();
            logs.geometric_mean(&ratios)
        })
        .collect();
    g.sort_by(f64::total_cmp);
    let k = resamples / 40;
    let at = |rank: usize| rank.checked_sub(1).and_then(|i| g.get(i)).copied();
    [at(k), at(resamples - k)].map(|x| x.unwrap_or(f64::NAN))
}

pub(crate) fn e_ref_holds(shift: f64, delta_ha: f64) -> bool {
    shift.abs() < SHARE * delta_ha
}

fn named(b: &Block, failure: Failure) -> Failure {
    match failure {
        Failure::Engine(e) => Failure::Engine(format!("{}: {e}", b.at())),
        harness => harness,
    }
}

pub(crate) fn delta_ha(atoms: usize) -> f64 {
    DELTA_HA_PER_ATOM * atoms as f64
}

fn wall_stop(stops: &BTreeSet<(String, &str, u64)>, unproven: bool) -> String {
    let value = |bits: &u64| f64::from_bits(*bits);
    let nominal = stops.iter().all(|(source, _, _)| source == INPUT_STOP);
    match &stops.iter().collect::<Vec<_>>()[..] {
        [(_, _, bits)] if nominal && !unproven => {
            format!("nominal {:e} Ha stop for every code", value(bits))
        }
        all if nominal && (unproven || all.is_empty()) => "nominal stop for every code".to_owned(),
        all => (all.iter())
            .map(|(source, unit, bits)| format!("{:e} {unit} from {source}", value(bits)))
            .chain(unproven.then(|| "a stop the record cannot prove".to_owned()))
            .collect::<Vec<_>>()
            .join("; "),
    }
}

fn timed_stop(b: &Block) -> Result<f64, Failure> {
    b.stop().ok_or_else(|| {
        Failure::Harness(
            "a timed input needs a number scf.energy_tolerance_ha: its timed runs stop there"
                .into(),
        )
    })
}

pub(crate) fn tighter_stop(stop: f64) -> f64 {
    decades(stop, -1)
}

pub(crate) fn decades(stop: f64, shift: i32) -> f64 {
    let written = format!("{stop:e}");
    let shifted = (written.split_once('e'))
        .and_then(|(mantissa, exp)| Some((mantissa, exp.parse::<i32>().ok()? + shift)))
        .and_then(|(mantissa, exp)| format!("{mantissa}e{exp}").parse().ok());
    shifted.unwrap_or(stop)
}

pub(crate) const DECADE_ROUNDING: f64 = 1e-12;

pub(crate) fn same_stop(a: f64, b: f64) -> bool {
    (a / b - 1.0).abs() <= DECADE_ROUNDING
}

pub(crate) fn reference_stop(b: &Block) -> Result<f64, Failure> {
    let energy = start_stop(&b.at(), b.atoms, b.floor_ha())?;
    Ok(match (&b.rival, b.pair_start()) {
        (None, Some(pair)) => energy.min(pair),
        _ => energy,
    })
}

pub(crate) fn start_stop(at: &str, atoms: usize, floor: f64) -> Result<f64, Failure> {
    let bound = SHARE * delta_ha(atoms);
    if TIGHTER * floor > bound {
        return Err(Failure::Harness(format!(
            "{}: its stop floor {floor:e} Ha puts E_ref's stop at TIGHTER × floor = {:e} Ha, past the bound {bound:e} \
             Ha, so E_ref cannot be shown good to SHARE · δ · atoms",
            at,
            TIGHTER * floor
        )));
    }
    Ok((bound / TIGHTER).max(TIGHTER * floor))
}

pub(crate) fn settled(steps: &[Step], reference: f64, delta: f64) -> Option<(usize, f64)> {
    let outside = (steps.iter()).rposition(|s| (s.free_energy_ha - reference).abs() >= delta);
    let from = outside.map_or(0, |i| i + 1);
    steps.get(from).map(|s| (from, s.seconds))
}

fn shuffled(seed: u64, round: u64, n: usize) -> Vec<usize> {
    let mut state = seed ^ round.wrapping_mul(0xd1b5_4a32_d192_ed03);
    let mut order: Vec<usize> = (0..n).collect();
    for i in (1..n).rev() {
        let j = (engine::splitmix(&mut state) % (i as u64 + 1)) as usize;
        order.swap(i, j);
    }
    order
}

pub(crate) fn never_grown(speed: &Speed) -> Speed {
    Speed {
        factor: 1,
        ..*speed
    }
}

pub(crate) fn runs_for(first: &[f64], speed: &Speed, repeats: usize) -> usize {
    let cv = cv(first);
    if first.len() == repeats && (cv.is_nan() || cv > speed.cv_max) {
        speed.factor * repeats
    } else {
        repeats
    }
}

pub(crate) fn noisy(t: &[f64], lost: usize, repeats: usize) -> bool {
    let spread = match t.len() {
        0 | 1 => lost == 0,
        _ => !cv(t).is_finite(),
    };
    t.len() + lost < repeats || spread
}

fn cv(values: &[f64]) -> f64 {
    values.std_dev() / values.mean()
}

pub(crate) fn median(values: &[f64]) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    Data::new(values.to_vec()).median()
}
