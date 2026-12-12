use crate::harness::{
    reference::pressure_score,
    speed::{self, BlockRecord},
};
use serde_json::Value;

pub(super) fn digest(text: &str, len: usize) -> bool {
    text.len() == len
        && (text.bytes()).all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && text.bytes().any(|b| b != b'0')
}

pub(super) fn refusal(record: &Value) -> Option<String> {
    let id = record["case"].as_str().unwrap_or("a record");
    let why = (digests(record).err())
        .or_else(|| samples(record).err())
        .or_else(|| accuracies(record).err())?;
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

fn samples(record: &Value) -> Result<(), String> {
    for value in record["speed"].as_array().into_iter().flatten() {
        let block: BlockRecord = serde_json::from_value(value.clone())
            .map_err(|e| format!("holds a speed block that does not parse: {e}"))?;
        let at = format!(
            "{} {} at {} threads",
            block.code, block.input, block.threads
        );
        let runs = block.t_delta_s.len();
        let lengths = [
            block.wall_s.len(),
            block.peak_rss_bytes.len(),
            block.peak_pss_bytes.len(),
        ];
        let steps = block.steps.len();
        if lengths.iter().any(|&n| n != runs) || (steps != 0 && steps != runs) {
            return Err(format!(
                "holds for {at} {runs} times to accuracy, {} wall times, {} RSS peaks, {} PSS peaks and {steps} step counts; each run gives one of each",
                lengths[0], lengths[1], lengths[2]
            ));
        }
        let warmup = (block.warmup["t_delta_s"].as_f64()).zip(block.warmup["wall_s"].as_f64());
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
            != speed::timing(
                &block.t_delta_s,
                &block.peak_rss_bytes,
                &block.peak_pss_bytes,
            )
        {
            return Err(format!(
                "the speed block of {at} sums up other numbers than its samples give"
            ));
        }
    }
    Ok(())
}

fn same(stored: &Value, made: Option<f64>) -> bool {
    match (stored.as_f64(), made) {
        (Some(a), Some(b)) => a.to_bits() == b.to_bits(),
        (None, None) => stored.is_null(),
        _ => false,
    }
}

fn accuracies(record: &Value) -> Result<(), String> {
    let blocks = record["speed"].as_array().map_or(&[][..], Vec::as_slice);
    let pass = record["outcome"] == "pass";
    let mut judged: Vec<&str> = Vec::new();
    for b in blocks {
        let a = &b["accuracy"];
        if b["code"] != "orbitar" || a.get("pressure_holds").is_none() {
            continue;
        }
        let input = b["input"].as_str().unwrap_or("");
        let at = format!("orbitar {input} at {} threads", b["threads"]);
        let atoms = b["atoms"].as_f64().unwrap_or(f64::NAN);
        let theirs = (blocks.iter())
            .find(|o| o["code"] == "abinit" && o["input"] == input)
            .and_then(|o| o["e_ref_ha"].as_f64());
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
        let target_p = a["target_pressure_gpa"].as_f64().unwrap_or(f64::NAN);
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
        let target = a["target_energy_difference_ha_per_atom"]
            .as_f64()
            .unwrap_or(f64::NAN);
        let holds = d.zip(e).is_some_and(|(d, e)| 2.0 * d + e <= target);
        if !holds || holds_p != Some(true) {
            return Err(format!(
                "passes, but {at} misses its accuracy target: 2d + e holds {holds}, pressure_holds {holds_p:?}"
            ));
        }
    }
    Ok(())
}
