use crate::harness::{
    reference::{energy_score, pressure_score},
    rival,
    speed::{self, BlockRecord},
};
use serde_json::Value;
use std::path::Path;

const ACCURACY: [&str; 12] = [
    "d_ha_per_atom",
    "d_e1_ha_per_atom",
    "e2_orbitar_ha",
    "e2_abinit_ha",
    "e_ha_per_atom",
    "target_energy_difference_ha_per_atom",
    "p_orbitar_gpa",
    "p_abinit_gpa",
    "d_p_gpa",
    "e_p_gpa",
    "target_pressure_gpa",
    "pressure_holds",
];
const RESIDUALS: [&str; 3] = ["e_ha_per_atom", "e_abs_ha_per_atom", "e_p_gpa"];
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
    let why = (digests(record).err())
        .or_else(|| samples(record).err())
        .or_else(|| frozen(record).err())
        .or_else(|| accuracies(root, record).err())?;
    Some(format!("{id}: {why}"))
}

fn digests(record: &Value) -> Result<(), String> {
    for (key, len) in [("commit", 40), ("engine_sha256", 64)] {
        if !digest(record[key].as_str().unwrap_or(""), len) {
            return Err(format!(
                "names {key} {}, not {len} lowercase hex digits with one past zero",
                record[key]
            ));
        }
    }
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

fn blocks(record: &Value) -> &[Value] {
    record["speed"].as_array().map_or(&[][..], Vec::as_slice)
}

fn samples(record: &Value) -> Result<(), String> {
    for value in blocks(record) {
        let block: BlockRecord = serde_json::from_value(value.clone())
            .map_err(|e| format!("holds a speed block that does not parse: {e}"))?;
        speed::samples_hold(&block)?;
    }
    Ok(())
}

fn frozen(record: &Value) -> Result<(), String> {
    for b in blocks(record).iter().filter(|b| b["code"] != "orbitar") {
        let (code, key) = (b["code"].as_str().unwrap_or(""), &b["reuse_key"]);
        if key.is_null() {
            continue;
        }
        let differs = (FROZEN.iter()).find(|&&f| b["rival"][f] != key[f]);
        let layout = [&key["frozen"], &key["fitted"]].contains(&&b["rival"]["layout"]);
        let package = record["node"][code][code] == key["package"][code];
        let what = match (differs, layout, package) {
            (Some(field), _, _) => *field,
            (None, false, _) => "layout",
            (None, true, false) => "package",
            (None, true, true) => continue,
        };
        return Err(format!(
            "runs {} with a {what} that its reuse key does not hold",
            at(b)
        ));
    }
    Ok(())
}

fn same(stored: &Value, made: Option<f64>) -> bool {
    match (stored.as_f64(), made) {
        (Some(a), Some(b)) => a.to_bits() == b.to_bits(),
        (None, Some(b)) => stored.is_null() && !b.is_finite(),
        (None, None) => stored.is_null(),
        _ => false,
    }
}

fn at(b: &Value) -> String {
    let code = b["code"].as_str().unwrap_or("");
    let input = b["input"].as_str().unwrap_or("");
    format!("{code} {input} at {} threads", b["threads"])
}

fn accuracies(root: &Path, record: &Value) -> Result<(), String> {
    let blocks = blocks(record);
    let abinit =
        |input: &Value| (blocks.iter()).find(|o| o["code"] == "abinit" && &o["input"] == input);
    let pass = record["outcome"] == "pass";
    let measured: Vec<&Value> = (blocks.iter())
        .filter(|b| b["accuracy"].is_object())
        .collect();
    if measured.is_empty() {
        return Ok(());
    }
    let target = rival::settings(root)?.target;
    let (target_e, target_p) = (target.energy_difference_ha_per_atom, target.pressure_gpa);
    for b in &measured {
        let a = &b["accuracy"];
        for (key, protocol) in [
            ("target_energy_difference_ha_per_atom", target_e),
            ("target_pressure_gpa", target_p),
        ] {
            if !same(&a[key], Some(protocol)) {
                return Err(format!(
                    "gives {} {key} {}, but {} sets {protocol}",
                    at(b),
                    a[key],
                    rival::SETTINGS
                ));
            }
        }
        let negative = |k: &&&str| !a[**k].is_null() && !a[**k].as_f64().is_some_and(|v| v >= 0.0);
        if let Some(key) = RESIDUALS.iter().find(negative) {
            return Err(format!(
                "gives {} {key} {}, not a residual ≥ 0",
                at(b),
                a[*key]
            ));
        }
    }
    let mut judged: Vec<&Value> = Vec::new();
    for b in measured.into_iter().filter(|b| b["code"] == "orbitar") {
        let (a, input, at) = (&b["accuracy"], &b["input"], at(b));
        if let Some(key) = ACCURACY.iter().find(|k| a.get(**k).is_none()) {
            return Err(format!("holds an accuracy block for {at} without {key}"));
        }
        let atoms = b["atoms"].as_f64().unwrap_or(f64::NAN);
        let theirs = abinit(input).and_then(|o| o["e_ref_ha"].as_f64());
        let ours = b["e_ref_ha"].as_f64();
        let d_e1 = theirs.zip(ours).map(|(t, o)| (o - t).abs() / atoms);
        let d = match (
            ours,
            a["e2_orbitar_ha"].as_f64(),
            theirs,
            a["e2_abinit_ha"].as_f64(),
        ) {
            (Some(o1), Some(o2), Some(a1), Some(a2)) => Some(((o1 - o2) - (a1 - a2)).abs() / atoms),
            _ => None,
        };
        let e_p = a["e_p_gpa"].as_f64();
        let d_p = match (a["p_orbitar_gpa"].as_f64(), a["p_abinit_gpa"].as_f64()) {
            (Some(o), Some(t)) if e_p.is_some_and(f64::is_finite) => Some((o - t).abs()),
            _ => None,
        };
        let holds_p = d_p
            .zip(e_p)
            .map(|(d_p, e_p)| pressure_score(d_p, e_p) <= target_p);
        for (key, made) in [
            ("d_e1_ha_per_atom", d_e1),
            ("d_ha_per_atom", d),
            ("d_p_gpa", d_p),
        ] {
            if !same(&a[key], made) {
                return Err(format!(
                    "gives {at} {key} {}, but its energies and pressures give {made:?}",
                    a[key]
                ));
            }
        }
        if a["pressure_holds"].as_bool() != holds_p {
            return Err(format!(
                "flags {at} pressure_holds {}, but 2 d_P + e_P against {target_p} GPa gives {holds_p:?}",
                a["pressure_holds"]
            ));
        }
        if !pass || judged.contains(&input) {
            continue;
        }
        judged.push(input);
        let e = a["e_ha_per_atom"].as_f64();
        let holds = d
            .zip(e)
            .is_some_and(|(d, e)| energy_score(d, e) <= target_e);
        if !holds || holds_p != Some(true) {
            return Err(format!(
                "passes, but {at} misses its accuracy target: 2d + e holds {holds}, pressure_holds {holds_p:?}"
            ));
        }
    }
    Ok(())
}
