use super::{Cells, STOP_HA, TIMEOUT, TuningCell, failed};
use crate::harness::reference::{
    Measured, Rung, pressure_budget, printed_energy, printed_pressure,
};
use crate::harness::speed::{DELTA_HA_PER_ATOM, SHARE};
use crate::harness::{at_abinit_cutoff, at_threads, engine, pressure_gpa};
use crate::{
    harness::rival::Rival,
    harness::rival::{Cell, Clocks, Job, Mode, Rivals, Row, StopRow, TUNED, TimedStop},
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

pub(crate) const STOP_MARGIN: f64 = 2.0;
pub(crate) const STOP_DECADES_HA: [f64; 7] = [1e-3, 1e-4, 1e-5, 1e-6, 1e-7, 1e-8, 1e-9];
const STOP_REFERENCE_TIGHTER: f64 = 100.0;
const STOP_RULE: &str = "the loosest decade from which every tighter decade passes on every tuning cell; a row passes \
     when |ΔE| per atom plus both runs' printed resolution ≤ SHARE · δ / margin and |ΔP| plus both resolutions ≤ the \
     pressure budget / margin, each against one run of the same code reference_stop_ha deep";

pub(crate) struct Exit {
    pub(crate) energy_ha: f64,
    pub(crate) energy_resolution_ha: f64,
    pub(crate) pressure_gpa: f64,
    pub(crate) pressure_resolution_gpa: f64,
    pub(crate) steps: usize,
    pub(crate) seconds: f64,
}

pub(crate) fn stop_row(
    (cell, atoms): (&str, usize),
    stop_ha: f64,
    at: &Exit,
    reference: &Exit,
    budget_gpa: f64,
) -> StopRow {
    let n = atoms as f64;
    let energy_change_ha_per_atom = (at.energy_ha - reference.energy_ha).abs() / n;
    let energy_resolution_ha_per_atom =
        (at.energy_resolution_ha + reference.energy_resolution_ha) / n;
    let energy_bound_ha_per_atom = SHARE * DELTA_HA_PER_ATOM / STOP_MARGIN;
    let pressure_change_gpa = (at.pressure_gpa - reference.pressure_gpa).abs();
    let pressure_resolution_gpa = at.pressure_resolution_gpa + reference.pressure_resolution_gpa;
    let pressure_bound_gpa = budget_gpa / STOP_MARGIN;
    StopRow {
        cell: cell.to_owned(),
        stop_ha,
        steps: at.steps,
        seconds: at.seconds,
        energy_change_ha_per_atom,
        energy_resolution_ha_per_atom,
        energy_bound_ha_per_atom,
        pressure_change_gpa,
        pressure_resolution_gpa,
        pressure_bound_gpa,
        passes: energy_change_ha_per_atom + energy_resolution_ha_per_atom
            <= energy_bound_ha_per_atom
            && pressure_change_gpa + pressure_resolution_gpa <= pressure_bound_gpa,
    }
}

pub(crate) fn loosest_stop(rows: &[StopRow]) -> Result<f64, String> {
    if let Some(r) = rows.iter().find(|r| {
        r.energy_resolution_ha_per_atom > r.energy_bound_ha_per_atom
            || r.pressure_resolution_gpa > r.pressure_bound_gpa
    }) {
        return Err(format!(
            "{} at {:e} Ha: the printed digits alone ({:e} Ha per atom, {:e} GPa) exceed the bounds ({:e} Ha per atom, \
             {:e} GPa), so no stop is shown below that print floor",
            r.cell,
            r.stop_ha,
            r.energy_resolution_ha_per_atom,
            r.pressure_resolution_gpa,
            r.energy_bound_ha_per_atom,
            r.pressure_bound_gpa
        ));
    }
    STOP_DECADES_HA
        .into_iter()
        .find(|&d| {
            let tighter: Vec<&StopRow> = rows.iter().filter(|r| r.stop_ha <= d).collect();
            !tighter.is_empty() && tighter.iter().all(|r| r.passes)
        })
        .ok_or_else(|| {
            "no decade passes on every tuning cell with every tighter decade passing too".to_owned()
        })
}

pub(crate) fn reference_stop_ha(floor_ha: f64) -> f64 {
    (STOP_DECADES_HA[STOP_DECADES_HA.len() - 1] / STOP_REFERENCE_TIGHTER).max(floor_ha)
}

pub(super) fn timed_stops(
    root: &Path,
    rivals: &mut Rivals,
    codes: &[Rival],
    cells: &Cells,
    bin: &Path,
) -> (bool, Vec<String>) {
    let Some(&threads) = rivals.settings.threads.first() else {
        return (
            false,
            vec!["rivals stop: RIVALS.toml names no thread count".into()],
        );
    };
    let budget = pressure_budget(rivals.settings.target.pressure_gpa);
    let (mut wrote, mut failures) = (false, Vec::new());
    for code in std::iter::once(None).chain(codes.iter().copied().map(Some)) {
        let name = code.map_or("orbitar", |c| c.adapter().name());
        let floor = code.map_or(0.0, |c| {
            rivals.settings.setup(c).stop_floor_ha.unwrap_or(0.0)
        });
        let deepest = reference_stop_ha(floor);
        let decades: Vec<f64> = (STOP_DECADES_HA.into_iter())
            .filter(|&d| d >= deepest * STOP_REFERENCE_TIGHTER)
            .collect();
        let exit = |cell: &TuningCell, stop: f64| match code {
            Some(code) => rival_exit(rivals, code, cell, threads, stop),
            None => orbitar_exit(root, rivals, bin, cell, threads, stop),
        };
        let mut rows = Vec::new();
        let measured: Result<(), String> = (cells.iter())
            .filter(|cell| code.is_none_or(|c| rivals.settings.skips(c, &cell.path).is_none()))
            .try_for_each(|cell| {
                let reference = exit(cell, deepest).map_err(|e| format!("{}: {e}", cell.path))?;
                for &stop in &decades {
                    let at = exit(cell, stop).map_err(|e| format!("{}: {e}", cell.path))?;
                    let row = stop_row(
                        (&cell.path, cell.cell.atoms()),
                        stop,
                        &at,
                        &reference,
                        budget,
                    );
                    println!("rivals stop: {name}: {row:?}");
                    rows.push(row);
                }
                Ok(())
            });
        let chosen = measured.and_then(|()| loosest_stop(&rows));
        match chosen {
            Ok(stop_ha) => {
                println!("rivals stop: {name}: timed stop {stop_ha:e} Ha");
                let frozen = Some(TimedStop {
                    stop_ha,
                    rule: STOP_RULE.to_owned(),
                    margin: STOP_MARGIN,
                    reference_stop_ha: deepest,
                    rows,
                });
                match code {
                    Some(code) => rivals.tuned.of_mut(code).timed_stop = frozen,
                    None => rivals.tuned.orbitar.timed_stop = frozen,
                }
                wrote = true;
            }
            Err(e) => failures.push(format!("rivals stop: {name}: {e}")),
        }
    }
    (wrote, failures)
}

fn rival_exit(
    rivals: &Rivals,
    code: Rival,
    cell: &TuningCell,
    threads: usize,
    stop: f64,
) -> Result<Exit, String> {
    let job = rivals.job(code, cell.cell.clone(), threads, &cell.jth_files)?;
    let run = (rivals.run(
        &job,
        &cell.jth_files,
        stop,
        Mode::EnergyStress,
        Clocks::Warning,
        TIMEOUT,
    ))
    .map_err(failed)?;
    let (energy_ha, energy_resolution_ha) = printed_energy(code, &run.stdout)
        .ok_or(format!("at {stop:e} Ha: no printed total energy"))?;
    let (pressure_gpa, pressure_resolution_gpa) = printed_pressure(code, &run.stdout)
        .ok_or(format!("at {stop:e} Ha: no printed stress tensor"))?;
    Ok(Exit {
        energy_ha,
        energy_resolution_ha,
        pressure_gpa,
        pressure_resolution_gpa,
        steps: run.steps.len(),
        seconds: run.seconds,
    })
}

fn orbitar_exit(
    root: &Path,
    rivals: &Rivals,
    bin: &Path,
    cell: &TuningCell,
    threads: usize,
    stop: f64,
) -> Result<Exit, String> {
    let text = std::fs::read_to_string(root.join(&cell.path)).map_err(|e| e.to_string())?;
    let table: toml::Table = toml::from_str(&text).map_err(|e| e.to_string())?;
    let (mut table, _) = at_abinit_cutoff(&table, &rivals.claim_cutoff())?;
    let p = std::num::NonZeroUsize::new(threads).ok_or("zero threads")?;
    at_threads(&mut table, p, false)?;
    engine::set(&mut table, "scf", "energy_tolerance_ha", stop.into())?;
    engine::set(&mut table, "outputs", "stress", true.into())?;
    let input = toml::to_string(&table).map_err(|e| e.to_string())?;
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
    })
}
