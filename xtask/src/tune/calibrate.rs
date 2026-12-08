use super::{Cells, STOP_HA, TIMEOUT, TuningCell, failed};
use crate::harness::reference::{Measured, Rung};
use crate::{
    harness::rival::Rival,
    harness::rival::{Cell, Clocks, Job, Mode, Rivals, Row, TUNED},
};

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
        let stop = code.stop_kind(mode).start().unwrap_or(STOP_HA);
        let run = (rivals.run(&job, jth, stop, mode, Clocks::Warning, TIMEOUT)).map_err(failed)?;
        let sample = (mode == Mode::Stress)
            .then(|| rivals.stress_sample(&job, jth, stop, &run, rivals.pressure_observable()));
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
