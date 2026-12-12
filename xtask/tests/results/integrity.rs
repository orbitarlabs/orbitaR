use super::claim::{Claims, cells, claim_cases, claim_record, collected, speed_block, summed};
use super::{commit, read, s11};
use crate::{Tree, has, lever, write};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const ZEROS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

fn accurate(mut record: Value) -> Value {
    speed_block(&mut record, "orbitar", "input")["accuracy"] = json!({
        "d_ha_per_atom": 0.0, "d_e1_ha_per_atom": 0.0,
        "e2_orbitar_ha": -1.9, "e2_abinit_ha": -1.9,
        "e_ha_per_atom": 1e-6, "target_energy_difference_ha_per_atom": 3.674_932_217_565_499e-5,
        "p_orbitar_gpa": 1.0, "p_abinit_gpa": 1.03125, "d_p_gpa": 0.03125, "e_p_gpa": 0.0125,
        "target_pressure_gpa": 0.1, "pressure_holds": true,
    });
    record
}

fn valid(name: &str) -> (Tree, Value) {
    let root = claim_cases(name, &cells(), Claims::Memory);
    let head = commit(&root, "head");
    let record = accurate(claim_record(&root, &head, &cells()));
    (root, record)
}

fn refused(name: &str, edit: impl Fn(&Tree, &mut Value), why: &str) {
    let (root, mut record) = valid(name);
    edit(&root, &mut record);
    let found = collected(&root, &record);
    assert!(has(&found, why), "{why}: {found:?}");
    assert!(!root.join("benchmarks/RESULTS.toml").exists());
}

fn doubled_rival_times(root: &Tree, record: &mut Value) {
    let qe = speed_block(record, "qe", "b");
    qe["t_delta_s"] = json!(vec![64.0; 5]);
    qe["median_t_delta_s"] = json!(64.0);
    qe["range_t_delta_s"] = json!([64.0, 64.0]);
    *record = summed(root, record.clone());
}

#[test]
fn a_valid_record_with_its_accuracy_block_is_collected_rendered_and_kept_by_science() {
    let (root, record) = valid("integrity-valid");
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    assert!(lever(&["results", "render"], &root).is_empty());
    assert_eq!(s11(&root), Vec::<String>::new());
}

#[test]
fn a_time_to_accuracy_past_its_run_s_wall_time_is_refused_even_with_summaries_to_match() {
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
fn render_and_science_refuse_a_pinned_record_edited_with_its_hash() {
    let (root, record) = valid("integrity-pinned");
    assert!(collected(&root, &record).is_empty());
    let mut edited = record.clone();
    doubled_rival_times(&root, &mut edited);
    let (old, new) = (record.to_string(), edited.to_string());
    let hex = |text: &str| {
        (Sha256::digest(text.as_bytes()).iter())
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    write(&root, "benchmarks/RECORDS.jsonl", &format!("{new}\n"));
    let results = read(&root, "benchmarks/RESULTS.toml").replace(&hex(&old), &hex(&new));
    write(&root, "benchmarks/RESULTS.toml", &results);
    let why = "times qe b at 8 threads to accuracy in 64 s of a 33 s run";
    let rendered = lever(&["results", "render"], &root);
    assert!(
        has(&rendered, "pins a record that no row may keep") && has(&rendered, why),
        "{rendered:?}"
    );
    let science = s11(&root);
    assert!(
        has(
            &science,
            "its record in benchmarks/RECORDS.jsonl is refused"
        ) && has(&science, why),
        "{science:?}"
    );
}
