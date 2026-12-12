use super::claim::{Claims, accuracy, cells, claim_cases, claim_record, collected, speed_block};
use super::{commit, read, s11};
use crate::{Tree, has, lever, write};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const ZEROS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

fn valid(name: &str) -> (Tree, Value) {
    let root = claim_cases(name, &cells(), Claims::Memory);
    let head = commit(&root, "head");
    let mut record = claim_record(&root, &head, &cells());
    speed_block(&mut record, "orbitar", "input")["accuracy"] = accuracy();
    (root, record)
}

fn hex(text: &str) -> String {
    (Sha256::digest(text.as_bytes()).iter())
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn pinned(root: &Tree, good: &Value, edited: &Value) {
    assert_eq!(collected(root, good), Vec::<String>::new());
    let (old, new) = (good.to_string(), edited.to_string());
    write(root, "benchmarks/RECORDS.jsonl", &format!("{new}\n"));
    let results = read(root, "benchmarks/RESULTS.toml").replace(&hex(&old), &hex(&new));
    write(root, "benchmarks/RESULTS.toml", &results);
}

fn refused(name: &str, edit: impl Fn(&Tree, &mut Value), why: &str) {
    let (root, good) = valid(name);
    let mut record = good.clone();
    edit(&root, &mut record);
    let found = collected(&root, &record);
    assert!(has(&found, why), "collect: {why}: {found:?}");
    assert!(!root.join("benchmarks/RESULTS.toml").exists());
    pinned(&root, &good, &record);
    let rendered = lever(&["results", "render"], &root);
    assert!(has(&rendered, why), "render: {why}: {rendered:?}");
    let science = s11(&root);
    assert!(has(&science, why), "science: {why}: {science:?}");
}

fn doubled_rival_times(_: &Tree, record: &mut Value) {
    let qe = speed_block(record, "qe", "b");
    qe["t_delta_s"] = json!(vec![64.0; 5]);
    qe["median_t_delta_s"] = json!(64.0);
    qe["range_t_delta_s"] = json!([64.0, 64.0]);
}

#[test]
fn a_valid_record_with_its_accuracy_blocks_is_collected_rendered_and_kept_by_science() {
    let (root, record) = valid("integrity-valid");
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    assert!(lever(&["results", "render"], &root).is_empty());
    assert_eq!(s11(&root), Vec::<String>::new());
}

#[test]
fn a_time_to_accuracy_past_its_run_s_wall_time_is_refused_whatever_its_summaries() {
    refused(
        "integrity-wall",
        doubled_rival_times,
        "times qe b at 8 threads to accuracy in 64 s of a 33 s run",
    );
}

#[test]
fn a_block_with_fewer_peaks_than_runs_is_refused() {
    refused(
        "integrity-lengths",
        |_, r| {
            let c = speed_block(r, "orbitar", "c");
            c["peak_pss_bytes"].as_array_mut().unwrap().truncate(2);
        },
        "holds for orbitar c at 8 threads 5 times to accuracy, 5 wall times, 5 RSS peaks, 2 PSS peaks",
    );
}

#[test]
fn a_spread_that_its_samples_do_not_give_is_refused() {
    refused(
        "integrity-spread",
        |_, r| speed_block(r, "orbitar", "c")["cv_t_delta"] = json!(0.5),
        "the speed block of orbitar c at 8 threads sums up other numbers than its samples give",
    );
}

#[test]
fn a_zero_filled_engine_hash_or_commit_is_refused() {
    refused(
        "integrity-engine",
        |_, r| r["engine_sha256"] = json!(ZEROS),
        "5_e names no engine sha256",
    );
    refused(
        "integrity-commit",
        |_, r| r["commit"] = json!(&ZEROS[..40]),
        "5_e names no full commit hash",
    );
}

#[test]
fn a_zero_filled_or_missing_held_out_hash_is_refused() {
    let why = "names held-out \"held-out-b\" with sha256";
    refused(
        "integrity-held-zero",
        |_, r| r["held_out"][0]["sha256"] = json!(ZEROS),
        why,
    );
    refused(
        "integrity-held-gone",
        |_, r| {
            r["held_out"][0].as_object_mut().unwrap().remove("sha256");
        },
        why,
    );
}

#[test]
fn a_pressure_gap_that_its_pressures_do_not_give_is_refused() {
    refused(
        "integrity-gap",
        |_, r| {
            let a = &mut speed_block(r, "orbitar", "input")["accuracy"];
            a["d_p_gpa"] = json!(50.0);
            a["pressure_holds"] = json!(false);
        },
        "gives orbitar input at 8 threads d_p_gpa 50.0, but its energies and pressures give Some(0.03125)",
    );
}

#[test]
fn a_pressure_flag_that_contradicts_its_score_is_refused() {
    refused(
        "integrity-flag",
        |_, r| speed_block(r, "orbitar", "input")["accuracy"]["e_p_gpa"] = json!(1.0),
        "flags orbitar input at 8 threads pressure_holds true, but 2 d_P + e_P against 0.1 GPa gives Some(false)",
    );
}

#[test]
fn a_passing_record_with_a_failed_pressure_flag_is_refused() {
    refused(
        "integrity-failed",
        |_, r| {
            let a = &mut speed_block(r, "orbitar", "input")["accuracy"];
            a["p_orbitar_gpa"] = json!(51.03125);
            a["d_p_gpa"] = json!(50.0);
            a["pressure_holds"] = json!(false);
        },
        "passes, but orbitar input at 8 threads misses its accuracy target: 2d + e holds true, pressure_holds Some(false)",
    );
}

#[test]
fn a_memory_readout_that_its_samples_do_not_give_is_refused() {
    refused(
        "integrity-readout",
        |root, r| {
            r["schema"] = json!(5);
            r["readouts"] = json!(["rss_exponent"]);
            let made = xtask::harness::claim_summaries(root, r).unwrap();
            r["versus"] = made.versus;
            r["series"] = made.series;
            r["skipped"] = made.skipped;
            r["metrics"]["rss_exponent"] = json!(made.derived["rss_exponent"] + 0.25);
        },
        "the record's metrics.rss_exponent is",
    );
}

#[test]
fn a_zero_time_to_accuracy_is_refused() {
    refused(
        "integrity-zero",
        |_, r| {
            let c = speed_block(r, "orbitar", "c");
            c["t_delta_s"][0] = json!(0.0);
            c["range_t_delta_s"][0] = json!(0.0);
        },
        "times orbitar c at 8 threads to accuracy in 0 s of a 65 s run",
    );
}

#[test]
fn a_measured_warm_up_needs_both_its_times() {
    refused(
        "integrity-warm-up",
        |_, r| speed_block(r, "qe", "b")["warmup"] = json!({ "t_delta_s": 50.0 }),
        "times qe b at 8 threads to accuracy in 50 s of a NaN s run",
    );
}

#[test]
fn an_accuracy_block_without_its_pressure_flag_is_refused() {
    refused(
        "integrity-no-flag",
        |_, r| {
            let a = &mut speed_block(r, "orbitar", "input")["accuracy"];
            a.as_object_mut().unwrap().remove("pressure_holds");
        },
        "holds an accuracy block for orbitar input at 8 threads without pressure_holds",
    );
}

#[test]
fn a_target_is_read_from_the_rival_settings_never_from_the_record() {
    refused(
        "integrity-target",
        |_, r| {
            let a = &mut speed_block(r, "orbitar", "input")["accuracy"];
            a["target_pressure_gpa"] = json!(101.0);
        },
        "gives orbitar input at 8 threads target_pressure_gpa 101.0, but benchmarks/RIVALS.toml sets 0.1",
    );
}

#[test]
fn a_negative_cutoff_residual_is_refused() {
    refused(
        "integrity-negative",
        |_, r| speed_block(r, "orbitar", "input")["accuracy"]["e_p_gpa"] = json!(-100.0),
        "gives orbitar input at 8 threads e_p_gpa -100.0, not a residual ≥ 0",
    );
}

#[test]
fn render_refuses_a_record_that_only_the_claim_replay_refuses() {
    refused(
        "integrity-duplicate",
        |_, r| {
            let copy = speed_block(r, "abinit", "b").clone();
            r["speed"].as_array_mut().unwrap().push(copy);
        },
        "the harness's claim proof refuses it",
    );
}

fn keyed(record: &mut Value) {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../benchmarks/RECORDS.jsonl");
    let lines = std::fs::read_to_string(path).unwrap();
    let real: Value = (lines.lines())
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|r| r["case"] == "11_speed_scaling")
        .unwrap();
    let qe = (real["speed"].as_array().unwrap().iter())
        .find(|b| b["code"] == "qe")
        .unwrap();
    record["node"]["qe"]["qe"] = qe["reuse_key"]["package"]["qe"].clone();
    let b = speed_block(record, "qe", "b");
    b["rival"] = qe["rival"].clone();
    b["reuse_key"] = qe["reuse_key"].clone();
}

#[test]
fn a_rival_cutoff_or_version_that_its_reuse_key_does_not_hold_is_refused() {
    let (root, mut record) = valid("integrity-keyed");
    keyed(&mut record);
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    refused(
        "integrity-cutoff",
        |_, r| {
            keyed(r);
            speed_block(r, "qe", "b")["rival"]["cutoff_ha"] = json!(1.0);
        },
        "runs qe b at 8 threads with a cutoff_ha that its reuse key does not hold",
    );
    refused(
        "integrity-version",
        |_, r| {
            keyed(r);
            let qe = r["node"]["qe"]["qe"]
                .as_str()
                .unwrap()
                .replacen("7.5 ", "99.0 ", 1);
            r["node"]["qe"]["qe"] = json!(qe);
        },
        "runs qe b at 8 threads with a package that its reuse key does not hold",
    );
}
