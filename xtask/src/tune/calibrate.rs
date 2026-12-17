use super::{Cells, STOP_HA, TIMEOUT, TuningCell, failed};
use crate::harness::reference::{
    Measured, Rung, pressure_budget, printed_energy, printed_pressure,
};
use crate::harness::speed::{Gap, Judged, judged};
use crate::harness::{Block, engine, pressure_gpa, reuse::sha256};
use crate::{
    harness::rival::Rival,
    harness::rival::{
        Cell, Clocks, Criterion, Job, Mode, ReferenceRun, Rivals, Row, SETTINGS, Setup, StopRow,
        TUNED, TimedStop,
    },
};
use std::path::Path;

pub(super) fn calibrate(
    rivals: &mut Rivals,
    code: Rival,
    cells: &Cells,
    only: &[String],
) -> (bool, Vec<String>) {
    let target = &rivals.settings.target;
    let (scale, target) = (
        target.volume_scale,
        (target.energy_difference_ha_per_atom, target.pressure_gpa),
    );
    let mut frozen: Vec<(&str, &Cell, f64)> = Vec::new();
    let mut proofs = std::collections::BTreeMap::new();
    let mut calibration = std::collections::BTreeMap::new();
    let mut failures = Vec::new();
    let mut kept_rows = std::collections::BTreeMap::new();
    for TuningCell { path: name, .. } in cells
        .iter()
        .filter(|cell| !only.is_empty() && !only.contains(&cell.path))
    {
        match kept(rivals, code, name) {
            Ok(rows) => _ = kept_rows.insert(name, rows),
            Err(e) => failures.push(e),
        }
    }
    if !failures.is_empty() {
        return (false, failures);
    }
    for TuningCell {
        path: name,
        cell,
        jth_files,
    } in cells
    {
        let rows = match kept_rows.remove(name) {
            Some(rows) => Ok((
                rows,
                rivals
                    .tuned
                    .of(code)
                    .pressure_references
                    .get(name)
                    .cloned()
                    .unwrap_or_default(),
            )),
            None => {
                let mut pairs = Vec::new();
                let result = measure(rivals, code, (name, cell, jth_files), scale, &mut pairs);
                let refusals = rivals.take_refusals();
                if !refusals.is_empty() || (result.is_err() && !pairs.is_empty()) {
                    let high = rivals.settings.setup(code).converged_ha;
                    let high_certified = pairs.iter().any(|r| r.cutoff_ha == high);
                    let unmeasured =
                        (!high_certified).then_some("no certified high-cutoff reference");
                    let pressure_references: Vec<_> = pairs
                        .iter()
                        .map(|rung| {
                            let mut row = serde_json::json!(rung);
                            if let Some(reason) = unmeasured {
                                row["pressure_unmeasured"] = reason.into();
                            }
                            row
                        })
                        .collect();
                    let record = serde_json::json!({
                        "cell": name, "code": code.adapter().name(), "required_high_cutoff_ha": high,
                        "high_reference_certified": high_certified, "pressure_unmeasured": unmeasured,
                        "pressure_references": pressure_references, "refused_pairs": refusals,
                    });
                    let dir = rivals
                        .evidence_dir()
                        .join("calibration")
                        .join(code.adapter().name());
                    let hash = crate::harness::reuse::sha256(name.as_bytes());
                    let path = dir.join(format!("{hash}.json"));
                    if let Err(e) = std::fs::create_dir_all(&dir)
                        .and_then(|()| std::fs::write(&path, record.to_string()))
                    {
                        eprintln!("rivals: evidence unavailable: {}: {e}", path.display());
                    }
                    if let Err(reason) = &result {
                        failures.push(crate::harness::reference::refusal_finding(
                            reason,
                            &record["refused_pairs"],
                        ));
                        continue;
                    }
                }
                result.map(|rows| (rows, pairs))
            }
        };
        let (rows, checked) = match rows {
            Ok(rows) => rows,
            Err(e) => {
                failures.push(e);
                continue;
            }
        };
        let meets = |r: &Row| meets(r, target);
        let from = rows.iter().rposition(|r| !meets(r)).map_or(0, |i| i + 1);
        match rows.get(from).filter(|_| from + 1 < rows.len()) {
            Some(row) => frozen.push((name, cell, row[0])),
            None => failures.push(format!(
                "{name}: no rung of the ladder meets the target with a rung above it that meets it too"
            )),
        }
        proofs.insert(name.clone(), checked);
        calibration.insert(name.clone(), rows);
    }
    let mut least: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    for &(_, cell, cutoff) in &frozen {
        for element in cell.elements() {
            let slot = least.entry(element.to_owned()).or_insert(cutoff);
            *slot = slot.min(cutoff);
        }
    }
    for &(name, cell, cutoff) in &frozen {
        let back = (cell.elements().iter())
            .map(|e| least[*e])
            .fold(0.0, f64::max);
        if back != cutoff {
            failures.push(format!(
                "{name} froze at {cutoff} Ha, but its elements give it back {back} Ha: another cell holds all of them \
                 at a lower rung; calibrate each element in a cell of its own"
            ));
            return (false, failures);
        }
    }
    if frozen.is_empty() {
        return (false, failures);
    }
    rivals.tuned.of_mut(code).pressure_references = proofs;
    rivals.tuned.of_mut(code).calibration = calibration;
    rivals.tuned.of_mut(code).volume_scale = Some(scale);
    rivals.tuned.of_mut(code).cutoff_ha = least;
    (true, failures)
}

fn kept(rivals: &Rivals, code: Rival, name: &str) -> Result<Vec<Row>, String> {
    let rows = (rivals.tuned.of(code).calibration.get(name))
        .ok_or(format!("{name}: {TUNED} holds no rows of it; calibrate it"))?;
    if rows
        .iter()
        .any(|r| r[2].is_finite() && !rivals.certified_row(code, name, *r)[2].is_finite())
    {
        return Err(format!(
            "{name}: pressure unmeasured in the saved rows; recalibrate this ladder"
        ));
    }
    let rungs: Vec<f64> = rows.iter().map(|r| r[0]).collect();
    match rungs == rivals.settings.setup(code).ladder_ha {
        true => {
            println!(
                "rivals: {} {name}: keeps its {} {TUNED} rows",
                code.adapter().name(),
                rows.len()
            );
            Ok(rows.clone())
        }
        false => Err(format!(
            "{name}: its {TUNED} rows hold rungs {rungs:?}, not today's ladder; calibrate it"
        )),
    }
}

struct Ran {
    e: f64,
    sample: Option<Result<Measured, String>>,
    job: Job,
    moments: Option<Vec<f64>>,
    seconds: f64,
}

impl Ran {
    fn refused(&self, rivals: &Rivals, reason: &str) {
        if let Some(Ok(sample)) = &self.sample {
            rivals.refuse_sample(&self.job, sample, reason);
        }
    }
}

fn measure(
    rivals: &Rivals,
    code: Rival,
    (name, cell, jth): (&str, &Cell, &[(String, Vec<u8>)]),
    scale: f64,
    proofs: &mut Vec<Rung>,
) -> Result<Vec<Row>, String> {
    let setup = rivals.settings.setup(code);
    let (ladder, converged, ratio) = (&setup.ladder_ha, setup.converged_ha, setup.density_ratio);
    let layout = code.calibration_layout(cell);
    let (compressed, v2) = (cell.scaled(scale), format!("{scale} V₁"));
    let frozen = &rivals.tuned.of(code).mixing.input;
    let other: Vec<String> = (code.adapter().mixings().into_iter())
        .chain([Vec::new()])
        .find(|m| m != frozen)
        .unwrap_or_default();
    let one = |cell: &Cell,
               cutoff_ha: f64,
               mode: Mode,
               mixing: Option<&[String]>|
     -> Result<Ran, String> {
        let mut job = rivals.tune_job(code, cell, cutoff_ha, layout.clone(), jth)?;
        if let Some(mixing) = mixing {
            job.mixing = mixing.to_vec();
        }
        let stop = code.stop_kind(mode).start_or(STOP_HA);
        let run = (rivals.run(&job, jth, stop, mode, Clocks::Warning, TIMEOUT)).map_err(failed)?;
        let sample = (mode == Mode::Stress)
            .then(|| rivals.stress_sample(&job, stop, &run, rivals.pressure_observable()));
        let e = run
            .steps
            .last()
            .ok_or(format!("{name} at {cutoff_ha} Ha: no step lines"))?
            .free_energy_ha;
        Ok(Ran {
            e,
            sample,
            job,
            moments: code.adapter().moments(&run.stdout),
            seconds: run.seconds,
        })
    };
    let settled = |(cell, volume): (&Cell, &str),
                   cutoff_ha: f64,
                   mode: Mode,
                   state: Option<&[f64]>|
     -> Result<Ran, String> {
        let ran = one(cell, cutoff_ha, mode, None)?;
        let Some(state) = state.filter(|s| !cell.same_state(ran.moments.as_deref(), s)) else {
            return Ok(ran);
        };
        ran.refused(
            rivals,
            "the rung differs from the high-cutoff magnetic state",
        );
        let first = ran.moments;
        println!(
            "rivals: {} {name} at {volume}, {cutoff_ha} Ha: moments {first:?} μB, not the converged run's {state:?}: \
             another magnetic state, so once more on {other:?}",
            code.adapter().name()
        );
        let again = one(cell, cutoff_ha, mode, Some(&other))?;
        match cell.same_state(again.moments.as_deref(), state) {
            true => {
                println!(
                    "rivals: {} {name} at {volume}, {cutoff_ha} Ha on {other:?}: moments {:?} μB, the converged run's \
                     state",
                    code.adapter().name(),
                    again.moments
                );
                Ok(again)
            }
            false => Err(format!(
                "moments {first:?} μB on the frozen mixing {frozen:?} and {:?} on {other:?}, not the converged run's \
                 {state:?}",
                again.moments
            )).inspect_err(|reason| again.refused(rivals, reason)),
        }
    };
    let magnetic_state = |ran: &Ran| -> Result<Vec<f64>, String> {
        let moments = ran.moments.clone().unwrap_or_default();
        match cell.same_state(Some(&moments), &moments) {
            true => Ok(moments),
            false => Err(format!(
                "{name} at {} Ha: moments {:?} μB, no moment on an atom that the cell starts magnetic",
                ran.job.cutoff_ha, ran.moments
            )),
        }
    };
    let mut at = |cutoff_ha: f64, state: Option<&[f64]>| -> Result<(Ran, f64), String> {
        let independent_energy = code.stop_kind(Mode::Stress).needs_energy_run();
        let mut ran = match settled((cell, "V₁"), cutoff_ha, Mode::Stress, state) {
            Err(reason) if independent_energy && state.is_some() => {
                println!(
                    "rivals: {} {name} at {cutoff_ha} Ha: {reason}",
                    code.adapter().name()
                );
                return Ok((
                    settled((cell, "V₁"), cutoff_ha, Mode::Energy, state)?,
                    f64::NAN,
                ));
            }
            result => result?,
        };
        if state.is_none() {
            magnetic_state(&ran).inspect_err(|reason| ran.refused(rivals, reason))?;
        }
        let pair = ran
            .sample
            .take()
            .ok_or("no stress run")?
            .and_then(|coarse| {
                rivals.checked_reference(
                    &ran.job,
                    jth,
                    coarse,
                    rivals.pressure_observable(),
                    (Clocks::Warning, TIMEOUT),
                )
            });
        let p = match pair {
            Ok(pair) => {
                let p = pair.tight.pressure();
                proofs.push(Rung { cutoff_ha, pair });
                p
            }
            Err(e) if state.is_some() => {
                println!(
                    "rivals: {} {name} at {cutoff_ha} Ha: {e}",
                    code.adapter().name()
                );
                f64::NAN
            }
            Err(e) => return Err(e),
        };
        let energy = if independent_energy {
            settled(
                (cell, "V₁"),
                cutoff_ha,
                Mode::Energy,
                ran.moments.as_deref(),
            )?
        } else {
            ran
        };
        Ok((energy, p))
    };
    let at_v2 = |cutoff_ha: f64, state: Option<&[f64]>| -> Result<Ran, String> {
        settled((&compressed, &v2), cutoff_ha, Mode::Energy, state)
            .map_err(|e| format!("{name} at {scale} V₁, {cutoff_ha} Ha: {e}"))
    };
    let converged_v2 = at_v2(converged, None);
    let (c1, p0) = match at(converged, None) {
        Ok(high) => high,
        Err(reason) => {
            println!(
                "rivals: {} {name} at {converged} Ha: {reason}",
                code.adapter().name()
            );
            for &cutoff in ladder {
                if let Err(e) = at(cutoff, None) {
                    println!(
                        "rivals: {} {name} at {cutoff} Ha: {e}",
                        code.adapter().name()
                    );
                }
            }
            return Err(reason);
        }
    };
    let c2 = converged_v2?;
    let (s1, s2) = (magnetic_state(&c1)?, magnetic_state(&c2)?);
    let (e0, s0) = ((c1.e, c2.e), c1.seconds);
    println!(
        "rivals: {} {name} at {converged} Ha on {layout:?}: E(V₁) {} Ha, E({scale} V₁) {} Ha, P {p0} GPa in \
         {s0:.0} s at V₁; its {} rungs below take about {:.0} s at V₁, and as many runs at V₂",
        code.adapter().name(),
        e0.0,
        e0.1,
        ladder.len(),
        ladder.len() as f64 * s0
    );
    let atoms = cell.atoms() as f64;
    let mut rows = Vec::new();
    for &cutoff in ladder {
        let say = |e: &str| {
            println!(
                "rivals: {} {name} at {cutoff} Ha: {e}",
                code.adapter().name()
            )
        };
        let (e1, p) = match at(cutoff, Some(&s1)) {
            Ok((ran, p)) => (ran.e, p),
            Err(e) => {
                say(&e);
                (f64::NAN, f64::NAN)
            }
        };
        let e2 = at_v2(cutoff, Some(&s2)).map_or_else(
            |e| {
                say(&e);
                f64::NAN
            },
            |ran| ran.e,
        );
        let row = row(cutoff, [e1, e2], p, (e0, p0), atoms);
        println!(
            "rivals: {} {name}: [cutoff Ha, |Δ(E₁ − E₂)| Ha per atom, |ΔP| GPa, |ΔE₁| Ha per atom, P GPa] = {row:?}, \
             density cutoff {} Ha",
            code.adapter().name(),
            cutoff * ratio
        );
        rows.push(row);
    }
    Ok(rows)
}

fn row(
    cutoff: f64,
    [e1, e2]: [f64; 2],
    p: f64,
    ((c1, c2), cp): ((f64, f64), f64),
    atoms: f64,
) -> Row {
    [
        cutoff,
        ((e1 - e2) - (c1 - c2)).abs() / atoms,
        (p - cp).abs(),
        (e1 - c1).abs() / atoms,
        p,
    ]
}

fn meets(r: &Row, (energy, pressure): (f64, f64)) -> bool {
    r[1] <= energy && r[2] <= pressure
}

const STOP_DECADES_HA: [f64; 9] = [1e-3, 1e-4, 1e-5, 1e-6, 1e-7, 1e-8, 1e-9, 1e-10, 1e-11];
const TOLVRS_DECADES: [f64; 13] = [
    1e-6, 1e-7, 1e-8, 1e-9, 1e-10, 1e-11, 1e-12, 1e-13, 1e-14, 1e-15, 1e-16, 1e-17, 1e-18,
];
const STOP_RULE: &str = "the loosest decade from which every tighter decade passes on every tuning cell, and which is \
     not the loosest decade run; each code runs every decade of its own residual stop criterion on its timed deck \
     down to its floor (orbitaR energy_tolerance_ha and QE conv_thr in Ha from 1e-3, ABINIT tolvrs from 1e-6 to the \
     timed_stop_floor of RIVALS.toml); a row passes when |ΔE| per atom plus both runs' printed resolution plus the \
     reference scatter ≤ SHARE · δ, and |ΔP| plus both resolutions plus the reference's pressure scatter ≤ the \
     pressure budget, each against the code's pressure-reference run: the pressure-reference deck at the \
     reference_stop of RIVALS.toml, its scatter against that deck one decade looser (ABINIT tolvrs 1e-14 and 1e-13), \
     or where RIVALS.toml names no reference_stop, the deepest decade run, its scatter against the second deepest; \
     the pressure-reference deck may append ABINIT's capped retry, and each run records the deck that ran and whether \
     it retried";

pub(crate) struct Exit {
    pub(crate) energy_ha: f64,
    pub(crate) energy_resolution_ha: f64,
    pub(crate) pressure_gpa: f64,
    pub(crate) pressure_resolution_gpa: f64,
    pub(crate) steps: usize,
    pub(crate) seconds: f64,
    pub(crate) retried: bool,
    pub(crate) deck_sha256: String,
    pub(crate) output_sha256: String,
}

fn ladder(criterion: Criterion, floor: f64) -> Vec<f64> {
    let decades: &[f64] = match criterion {
        Criterion::Tolvrs => &TOLVRS_DECADES,
        Criterion::EnergyToleranceHa | Criterion::ConvThr => &STOP_DECADES_HA,
    };
    decades.iter().copied().filter(|&d| d >= floor).collect()
}

fn timed_floor(setup: &Setup, criterion: Criterion) -> Result<f64, String> {
    match (criterion, setup.timed_stop_floor) {
        (_, Some(floor)) => Ok(floor),
        (Criterion::Tolvrs, None) => Err(format!(
            "{SETTINGS} names no timed_stop_floor, the tightest {} at which its timed deck converges on every \
             tuning cell",
            criterion.name()
        )),
        (Criterion::EnergyToleranceHa | Criterion::ConvThr, None) => {
            Ok(setup.stop_floor_ha.unwrap_or(0.0))
        }
    }
}

pub(crate) fn stop_rows(
    (cell, atoms): (&str, usize),
    ladder: &[f64],
    exits: &[Exit],
    [second, deepest]: [&Exit; 2],
    budget_gpa: f64,
) -> Vec<StopRow> {
    (ladder.iter().zip(exits))
        .map(|(&stop, at)| {
            let Judged {
                energy_change_ha_per_atom,
                energy_resolution_ha_per_atom,
                energy_scatter_ha_per_atom,
                energy_bound_ha_per_atom,
                pressure_change_gpa,
                pressure_resolution_gpa,
                pressure_scatter_gpa,
                pressure_bound_gpa,
                passes,
            } = judged(
                atoms,
                Gap {
                    change: at.energy_ha - deepest.energy_ha,
                    resolutions: &[at.energy_resolution_ha, deepest.energy_resolution_ha],
                    scatter: second.energy_ha - deepest.energy_ha,
                },
                Gap {
                    change: at.pressure_gpa - deepest.pressure_gpa,
                    resolutions: &[at.pressure_resolution_gpa, deepest.pressure_resolution_gpa],
                    scatter: second.pressure_gpa - deepest.pressure_gpa,
                },
                budget_gpa,
            );
            StopRow {
                cell: cell.to_owned(),
                stop,
                steps: at.steps,
                seconds: at.seconds,
                energy_change_ha_per_atom,
                energy_resolution_ha_per_atom,
                energy_bound_ha_per_atom,
                pressure_change_gpa,
                pressure_resolution_gpa,
                pressure_bound_gpa,
                energy_scatter_ha_per_atom,
                pressure_scatter_gpa,
                passes,
                retried: at.retried,
                deck_sha256: at.deck_sha256.clone(),
                output_sha256: at.output_sha256.clone(),
            }
        })
        .collect()
}

pub(crate) fn loosest_stop(ladder: &[f64], rows: &[StopRow]) -> Result<f64, String> {
    if let Some(r) = rows.iter().find(|r| {
        r.energy_resolution_ha_per_atom > r.energy_bound_ha_per_atom
            || r.pressure_resolution_gpa > r.pressure_bound_gpa
    }) {
        return Err(format!(
            "{} at {:e}: the printed digits alone ({:e} Ha per atom, {:e} GPa) exceed the bounds ({:e} Ha per atom, \
             {:e} GPa), so no stop is shown below that print floor",
            r.cell,
            r.stop,
            r.energy_resolution_ha_per_atom,
            r.pressure_resolution_gpa,
            r.energy_bound_ha_per_atom,
            r.pressure_bound_gpa
        ));
    }
    let stop = (ladder.iter().copied())
        .find(|&d| {
            let tighter: Vec<&StopRow> = rows.iter().filter(|r| r.stop <= d).collect();
            !tighter.is_empty() && tighter.iter().all(|r| r.passes)
        })
        .ok_or_else(|| {
            "no decade passes on every tuning cell with every tighter decade passing too".to_owned()
        })?;
    match ladder.first() {
        Some(&loosest) if loosest == stop => Err(format!(
            "the loosest decade run, {stop:e}, passes on every tuning cell, so the ladder does not show where the stop lies"
        )),
        _ => Ok(stop),
    }
}

pub(super) fn timed_stops(
    root: &Path,
    rivals: &mut Rivals,
    codes: &[Rival],
    cells: &Cells,
    bin: &Path,
) -> (bool, Vec<String>) {
    let Some(threads) =
        (rivals.settings.threads.first().copied()).and_then(std::num::NonZeroUsize::new)
    else {
        return (
            false,
            vec!["rivals stop: RIVALS.toml names no thread count".into()],
        );
    };
    let budget = pressure_budget(rivals.settings.target.pressure_gpa);
    let engine_sha256 = std::fs::read(bin).map(|bytes| sha256(&bytes));
    let mut failures = Vec::new();
    for code in std::iter::once(None).chain(codes.iter().copied().map(Some)) {
        let name = code.map_or("orbitar", |c| c.adapter().name());
        let criterion = Criterion::timed(code);
        let setup = code.map(|c| rivals.settings.setup(c));
        let floor = setup.map_or(Ok(0.0), |s| timed_floor(s, criterion));
        let ladder = ladder(criterion, *floor.as_ref().unwrap_or(&0.0));
        let reference_stop = setup.and_then(|s| s.reference_stop);
        let exit = |cell: &TuningCell, stop: f64, mode: Mode| match code {
            Some(code) => rival_exit(rivals, code, cell, threads.get(), (stop, mode)),
            None => orbitar_exit(root, rivals, bin, cell, threads, stop),
        };
        let skip = |cell: &TuningCell| code.and_then(|c| rivals.settings.skips(c, &cell.path));
        let skipped: Vec<String> = (cells.iter())
            .filter_map(|cell| skip(cell).map(|why| format!("{}: {why}", cell.path)))
            .collect();
        let calibrated: Vec<&TuningCell> = cells.iter().filter(|c| skip(c).is_none()).collect();
        let mut rows = Vec::new();
        let mut references = Vec::new();
        let measured: Result<(), String> = floor.and_then(|_| {
            calibrated.iter().try_for_each(|cell| {
                let run = |stop: f64, mode: Mode| {
                    exit(cell, stop, mode)
                        .map_err(|e| format!("{} at {} {stop:e}: {e}", cell.path, criterion.name()))
                };
                let exits = (ladder.iter())
                    .map(|&stop| run(stop, Mode::TimedStress))
                    .collect::<Result<Vec<Exit>, String>>()?;
                let referenced = match reference_stop {
                    Some(stop) => {
                        let looser = stop * 10.0;
                        Some([
                            (looser, run(looser, Mode::Stress)?),
                            (stop, run(stop, Mode::Stress)?),
                        ])
                    }
                    None => None,
                };
                let reference = match (&referenced, &exits[..]) {
                    (Some([(_, second), (_, deepest)]), _) | (None, [.., second, deepest]) => {
                        [second, deepest]
                    }
                    (None, _) => return Ok(()),
                };
                for row in stop_rows(
                    (&cell.path, cell.cell.atoms()),
                    &ladder,
                    &exits,
                    reference,
                    budget,
                ) {
                    println!("rivals stop: {name}: {row:?}");
                    rows.push(row);
                }
                for (stop, run) in referenced.iter().flatten() {
                    references.push(reference_run(&cell.path, *stop, run));
                }
                Ok(())
            })
        });
        let chosen = measured.and_then(|()| loosest_stop(&ladder, &rows));
        match &chosen {
            Ok(stop) => println!(
                "rivals stop: {name}: timed stop {} {stop:e}",
                criterion.name()
            ),
            Err(e) => failures.push(format!("rivals stop: {name}: {e}")),
        }
        let frozen = Some(TimedStop {
            criterion,
            stop: chosen.as_ref().ok().copied(),
            refused: chosen.err(),
            rule: STOP_RULE.to_owned(),
            reference_stop: reference_stop.or(ladder.last().copied()).unwrap_or(0.0),
            engine_sha256: code.is_none().then(|| {
                engine_sha256
                    .as_ref()
                    .map_or_else(|e| format!("unread: {e}"), Clone::clone)
            }),
            version: code.map(|c| rivals.version(c)),
            cells: calibrated.iter().map(|c| c.path.clone()).collect(),
            skipped,
            rows,
            references,
        });
        match code {
            Some(code) => rivals.tuned.of_mut(code).timed_stop = frozen,
            None => rivals.tuned.orbitar.timed_stop = frozen,
        }
    }
    (true, failures)
}

fn reference_run(cell: &str, stop: f64, run: &Exit) -> ReferenceRun {
    ReferenceRun {
        cell: cell.to_owned(),
        stop,
        retried: run.retried,
        deck_sha256: run.deck_sha256.clone(),
        steps: run.steps,
        seconds: run.seconds,
        energy_ha: run.energy_ha,
        pressure_gpa: run.pressure_gpa,
        output_sha256: run.output_sha256.clone(),
    }
}

fn rival_exit(
    rivals: &Rivals,
    code: Rival,
    cell: &TuningCell,
    threads: usize,
    (stop, mode): (f64, Mode),
) -> Result<Exit, String> {
    let job = rivals.job(code, cell.cell.clone(), threads, &cell.jth_files)?;
    let run = (rivals.run(&job, &cell.jth_files, stop, mode, Clocks::Warning, TIMEOUT))
        .map_err(failed)?;
    let (energy_ha, energy_resolution_ha) =
        printed_energy(code, &run.stdout).ok_or("no printed total energy")?;
    let (pressure_gpa, pressure_resolution_gpa) =
        printed_pressure(code, &run.stdout).ok_or("no printed stress tensor")?;
    Ok(Exit {
        energy_ha,
        energy_resolution_ha,
        pressure_gpa,
        pressure_resolution_gpa,
        steps: run.steps.len(),
        seconds: run.seconds,
        retried: run.retried,
        deck_sha256: run.deck_sha256.clone(),
        output_sha256: sha256(run.stdout.as_bytes()),
    })
}

fn orbitar_exit(
    root: &Path,
    rivals: &Rivals,
    bin: &Path,
    cell: &TuningCell,
    threads: std::num::NonZeroUsize,
    stop: f64,
) -> Result<Exit, String> {
    let text = std::fs::read_to_string(root.join(&cell.path)).map_err(|e| e.to_string())?;
    let table: toml::Table = toml::from_str(&text).map_err(|e| e.to_string())?;
    let data = (&cell.jth_files[..], cell.cell.atoms());
    let block = Block::claimed(&cell.path, 0, Some(threads), &table, Some(rivals), data)?;
    let input = block.input_at(stop, true).map_err(failed)?;
    let run = engine::once(bin, &input, &cell.jth_files, TIMEOUT).map_err(failed)?;
    let out: serde_json::Value =
        serde_json::from_str(&run.stdout).map_err(|e| format!("the outcome is not JSON: {e}"))?;
    let read = |key: &str| {
        out[key]
            .as_f64()
            .ok_or(format!("the outcome holds no {key}"))
    };
    Ok(Exit {
        energy_ha: read("free_energy_ha")?,
        energy_resolution_ha: 0.0,
        pressure_gpa: pressure_gpa(&run.stdout)?,
        pressure_resolution_gpa: 0.0,
        steps: read("scf_steps")? as usize,
        seconds: run.seconds,
        retried: false,
        deck_sha256: sha256(input.as_bytes()),
        output_sha256: sha256(run.stdout.as_bytes()),
    })
}
