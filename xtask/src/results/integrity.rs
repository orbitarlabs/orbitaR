use crate::harness::{
    reference::{Accuracy, Ours, Theirs, difference_gap, gap, score},
    rival,
    speed::{self, BlockRecord, Code},
};
use serde_json::Value;
use std::path::Path;

const FROZEN: [&str; 6] = [
    "cutoff_ha",
    "datasets",
    "mixing",
    "mpiexec",
    "stop_floor_ha",
    "thread_env",
];

pub(super) fn digest(text: &str, len: usize) -> bool {
    text.len() == len
        && (text.bytes()).all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && text.bytes().any(|b| b != b'0')
}

pub(super) fn refusal(root: &Path, record: &Value) -> Option<String> {
    let id = record["case"].as_str().unwrap_or("a record");
    let why = checked(root, record).err()?;
    Some(format!("{id}: {why}"))
}

fn checked(root: &Path, record: &Value) -> Result<(), String> {
    digests(record)?;
    let blocks = parsed(record)?;
    let rows = match record["outcome"] == "pass" {
        true => speed::ExitRows::Proven,
        false => speed::ExitRows::Evidence,
    };
    for b in &blocks {
        speed::samples_hold(root, b, rows)?;
    }
    speed::one_stop_source(&blocks)?;
    if let Some(b) = (blocks.iter()).find(|b| b.refused.is_some() && record["outcome"] == "pass") {
        return Err(format!("passes with a refused block for {}", at(b)));
    }
    let measured = blocks.iter().any(|b| b.code != Code::Orbitar);
    for (raw, b) in raws(record).iter().zip(&blocks) {
        kept(record, raw, b, measured, rows)?;
    }
    accuracies(root, record, &blocks)
}

fn digests(record: &Value) -> Result<(), String> {
    for held in record["held_out"].as_array().into_iter().flatten() {
        if !digest(held["sha256"].as_str().unwrap_or(""), 64) {
            return Err(format!(
                "names held-out {} with sha256 {}, not 64 lowercase hex digits with one past zero",
                held["input"], held["sha256"]
            ));
        }
    }
    Ok(())
}

fn raws(record: &Value) -> &[Value] {
    record["speed"].as_array().map_or(&[][..], Vec::as_slice)
}

fn parsed(record: &Value) -> Result<Vec<BlockRecord>, String> {
    (raws(record).iter())
        .map(|raw| {
            serde_json::from_value(raw.clone()).map_err(|e| {
                format!(
                    "holds a speed block for {} {} at {} threads that does not parse: {e}",
                    raw["code"].as_str().unwrap_or(""),
                    raw["input"].as_str().unwrap_or(""),
                    raw["threads"]
                )
            })
        })
        .collect()
}

fn at(b: &BlockRecord) -> String {
    format!("{} {} at {} threads", b.code, b.input, b.threads)
}

fn kept(
    record: &Value,
    raw: &Value,
    b: &BlockRecord,
    measured: bool,
    rows: speed::ExitRows,
) -> Result<(), String> {
    let evidence = rows == speed::ExitRows::Evidence && b.accuracy.is_none();
    if b.refused.is_some() || evidence {
        return Ok(());
    }
    let rival = b.code != Code::Orbitar;
    match (&b.accuracy, rival) {
        (None, _) if measured => {
            return Err(format!("holds no accuracy block for {}", at(b)));
        }
        (Some(Accuracy::Ours(_)), true) => {
            return Err(format!(
                "holds orbitaR's kind of accuracy block for {}",
                at(b)
            ));
        }
        (Some(Accuracy::Theirs(_)), false) => {
            return Err(format!(
                "holds a rival's kind of accuracy block for {}",
                at(b)
            ));
        }
        _ if !rival => return Ok(()),
        _ => {}
    }
    let key = (b.reuse_key.as_ref())
        .and_then(|key| serde_json::to_value(key).ok())
        .ok_or_else(|| format!("holds no reuse key for {}", at(b)))?;
    let differs = (FROZEN.iter()).find(|&&f| raw["rival"][f] != key[f]);
    let layout = [&key["frozen"], &key["fitted"]].contains(&&raw["rival"]["layout"]);
    let package = record["node"][b.code.to_string()] == key["package"];
    let what = match (differs, layout, package) {
        (Some(field), _, _) => *field,
        (None, false, _) => "layout",
        (None, true, false) => "package",
        (None, true, true) => return Ok(()),
    };
    Err(format!(
        "runs {} with a {what} that its reuse key does not hold",
        at(b)
    ))
}

fn same(stored: Option<f64>, made: Option<f64>) -> bool {
    match (stored, made) {
        (Some(a), Some(b)) => a.to_bits() == b.to_bits(),
        (None, made) => made.is_none_or(|b| !b.is_finite()),
        (Some(_), None) => false,
    }
}

fn shown(value: Option<f64>) -> Value {
    serde_json::json!(value)
}

fn calibration(b: &BlockRecord) -> &Value {
    (b.reuse_key.as_ref()).map_or(&Value::Null, |key| &key.identity["calibration"])
}

fn accuracies(root: &Path, record: &Value, blocks: &[BlockRecord]) -> Result<(), String> {
    if blocks.iter().all(|b| b.accuracy.is_none()) {
        return Ok(());
    }
    let target = rival::settings(root)?.target;
    let (target_e, target_p) = (target.energy_difference_ha_per_atom, target.pressure_gpa);
    for b in blocks {
        let Some(a) = &b.accuracy else { continue };
        let (stored_e, stored_p) = a.targets();
        for (key, stored, protocol) in [
            ("target_energy_difference_ha_per_atom", stored_e, target_e),
            ("target_pressure_gpa", stored_p, target_p),
        ] {
            if stored.to_bits() != protocol.to_bits() {
                return Err(format!(
                    "gives {} {key} {}, but {} sets {protocol}",
                    at(b),
                    shown(Some(stored)),
                    rival::SETTINGS
                ));
            }
        }
        if let Some((key, v)) =
            (a.residuals().into_iter()).find(|(_, v)| v.is_some_and(|v| v < 0.0))
        {
            return Err(format!(
                "gives {} {key} {}, not a residual ≥ 0",
                at(b),
                shown(v)
            ));
        }
        if let Accuracy::Theirs(theirs) = a {
            rowed(b, theirs)?;
        }
    }
    let case = record["case"].as_str().unwrap_or("");
    let pass = record["outcome"] == "pass";
    let mut judged: Vec<&str> = Vec::new();
    for b in blocks {
        let Some(Accuracy::Ours(a)) = &b.accuracy else {
            continue;
        };
        let abinit = speed::abinit_block(blocks, &b.input);
        if let Some(abinit) = abinit {
            beside(case, b, a, abinit)?;
        }
        let holds_p = derived(b, a, abinit)?;
        if !pass || judged.contains(&b.input.as_str()) {
            continue;
        }
        judged.push(&b.input);
        let holds =
            (a.d_ha_per_atom.zip(a.e_ha_per_atom)).is_some_and(|(d, e)| score(d, e) <= target_e);
        if !holds || holds_p != Some(true) {
            return Err(format!(
                "passes, but {} misses its accuracy target: 2d + e holds {holds}, pressure_holds {holds_p:?}",
                at(b)
            ));
        }
    }
    Ok(())
}

fn rowed(b: &BlockRecord, theirs: &Theirs) -> Result<(), String> {
    let row = &calibration(b)[0];
    for (key, stored, column) in [
        ("e_ha_per_atom", theirs.e_ha_per_atom, 1),
        ("e_p_gpa", theirs.e_p_gpa, 2),
        ("e_abs_ha_per_atom", theirs.e_abs_ha_per_atom, 3),
        ("p_gpa", theirs.p_gpa, 4),
    ] {
        let want = row[column].as_f64();
        if !same(stored, want) {
            return Err(format!(
                "gives {} {key} {}, but its reuse key's calibration row gives {}",
                at(b),
                shown(stored),
                shown(want)
            ));
        }
    }
    Ok(())
}

fn beside(case: &str, b: &BlockRecord, a: &Ours, abinit: &BlockRecord) -> Result<(), String> {
    let Some(Accuracy::Theirs(theirs)) = &abinit.accuracy else {
        return Ok(());
    };
    let own = calibration(abinit)[1] == rival::input_path(case, &b.input);
    let p_abinit = match (calibration(abinit)[0].is_array(), own) {
        (false, _) => None,
        (true, true) => theirs.p_gpa,
        (true, false) => abinit.p_ref_gpa,
    };
    for (key, stored, want) in [
        ("e_ha_per_atom", a.e_ha_per_atom, theirs.e_ha_per_atom),
        (
            "e_abs_ha_per_atom",
            a.e_abs_ha_per_atom,
            theirs.e_abs_ha_per_atom,
        ),
        ("e_p_gpa", a.e_p_gpa, theirs.e_p_gpa),
        ("e2_abinit_ha", a.e2_abinit_ha, abinit.e_v2_ha),
        ("p_abinit_gpa", a.p_abinit_gpa, p_abinit),
    ] {
        if !same(stored, want) {
            return Err(format!(
                "gives {} {key} {}, but {} gives {}",
                at(b),
                shown(stored),
                at(abinit),
                shown(want)
            ));
        }
    }
    Ok(())
}

fn derived(
    b: &BlockRecord,
    a: &Ours,
    abinit: Option<&BlockRecord>,
) -> Result<Option<bool>, String> {
    let atoms = b.atoms as f64;
    let (ours, theirs) = (b.e_ref_ha, abinit.and_then(|o| o.e_ref_ha));
    let d_e1 = (ours.zip(theirs)).map(|(o, t)| gap(o, t) / atoms);
    let d = match (ours, a.e2_orbitar_ha, theirs, a.e2_abinit_ha) {
        (Some(o1), Some(o2), Some(a1), Some(a2)) => Some(difference_gap([o1, o2], [a1, a2], atoms)),
        _ => None,
    };
    let d_p = match (a.p_orbitar_gpa, a.p_abinit_gpa) {
        (Some(o), Some(t)) if a.e_p_gpa.is_some_and(f64::is_finite) => Some(gap(o, t)),
        _ => None,
    };
    for (key, stored, made) in [
        ("d_e1_ha_per_atom", a.d_e1_ha_per_atom, d_e1),
        ("d_ha_per_atom", a.d_ha_per_atom, d),
        ("d_p_gpa", a.d_p_gpa, d_p),
    ] {
        if !same(stored, made) {
            return Err(format!(
                "gives {} {key} {}, but its energies and pressures give {made:?}",
                at(b),
                shown(stored)
            ));
        }
    }
    let target_p = a.target_pressure_gpa;
    let holds_p = (d_p.zip(a.e_p_gpa)).map(|(d_p, e_p)| score(d_p, e_p) <= target_p);
    if a.pressure_holds != holds_p {
        return Err(format!(
            "flags {} pressure_holds {}, but 2 d_P + e_P against {target_p} GPa gives {holds_p:?}",
            at(b),
            serde_json::json!(a.pressure_holds)
        ));
    }
    Ok(holds_p)
}
