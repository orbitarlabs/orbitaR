use super::claim::{Claims, P_REFERENCE, cells, claim_cases, claim_record, collected, speed_block};
use super::{commit, read, s11};
use crate::{Tree, git, has, lever, write};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const ZEROS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

fn valid(name: &str) -> (Tree, Value) {
    let root = claim_cases(name, &cells(), Claims::Memory);
    let head = commit(&root, "head");
    let record = claim_record(&root, &head, &cells());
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
        "holds for orbitar c at 8 threads 5 times to accuracy, 5 wall times, 5 RSS peaks and 2 PSS peaks",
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
        |_, r| speed_block(r, "orbitar", "input")["accuracy"]["pressure_holds"] = json!(false),
        "flags orbitar input at 8 threads pressure_holds false, but 2 d_P + e_P against 0.1 GPa gives Some(true)",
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
        "measures the warm-up of qe b at 8 threads without its wall_s",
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
        "holds a speed block for orbitar input at 8 threads that does not parse: missing field `pressure_holds`",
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

#[test]
fn a_rival_cutoff_or_version_that_its_reuse_key_does_not_hold_is_refused() {
    refused(
        "integrity-cutoff",
        |_, r| speed_block(r, "qe", "b")["rival"]["cutoff_ha"] = json!(1.0),
        "runs qe b at 8 threads with a cutoff_ha that its reuse key does not hold",
    );
    refused(
        "integrity-version",
        |_, r| r["node"]["qe"]["qe"] = json!("99.0 h19104ac_2 sha256:00"),
        "runs qe input at 8 threads with a package that its reuse key does not hold",
    );
    refused(
        "integrity-library",
        |_, r| r["node"]["qe"]["fftw"] = json!("3.3.11 h0 sha256:04"),
        "runs qe input at 8 threads with a package that its reuse key does not hold",
    );
}

#[test]
fn a_rival_block_holds_its_accuracy_block_and_its_reuse_key() {
    let block = |r: &mut Value, key: &str| {
        let qe = speed_block(r, "qe", "b").as_object_mut().unwrap();
        qe.remove(key);
    };
    refused(
        "integrity-rival-unmeasured",
        move |_, r| block(r, "accuracy"),
        "holds no accuracy block for qe b at 8 threads",
    );
    refused(
        "integrity-rival-unkeyed",
        move |_, r| block(r, "reuse_key"),
        "holds no reuse key for qe b at 8 threads",
    );
    refused(
        "integrity-orbitar-unmeasured",
        |_, r| speed_block(r, "orbitar", "b")["accuracy"] = Value::Null,
        "holds no accuracy block for orbitar b at 8 threads",
    );
}

#[test]
fn a_rival_accuracy_block_holds_each_residual_of_its_calibration_row() {
    refused(
        "integrity-rival-residual-gone",
        |_, r| {
            let a = &mut speed_block(r, "qe", "b")["accuracy"];
            a.as_object_mut().unwrap().remove("e_ha_per_atom");
        },
        "holds a speed block for qe b at 8 threads that does not parse: missing field `e_ha_per_atom`",
    );
    refused(
        "integrity-rival-residual-zero",
        |_, r| speed_block(r, "qe", "b")["accuracy"]["e_p_gpa"] = json!(0.0),
        "gives qe b at 8 threads e_p_gpa 0.0, but its reuse key's calibration row gives 0.0125",
    );
    refused(
        "integrity-rival-row-gone",
        |_, r| {
            speed_block(r, "abinit", "c")["reuse_key"]["identity"]["calibration"][0][4] =
                Value::Null
        },
        "gives abinit c at 8 threads p_gpa 1.03125, but its reuse key's calibration row gives null",
    );
}

#[test]
fn an_orbitar_accuracy_block_takes_its_residuals_and_abinit_values_from_the_abinit_block() {
    refused(
        "integrity-ours-residual",
        |_, r| speed_block(r, "orbitar", "input")["accuracy"]["e_ha_per_atom"] = json!(0.0),
        "gives orbitar input at 8 threads e_ha_per_atom 0.0, but abinit input at 8 threads gives",
    );
    refused(
        "integrity-ours-v2",
        |_, r| speed_block(r, "abinit", "c")["e_v2_ha"] = json!(-1.8),
        "gives orbitar c at 8 threads e2_abinit_ha -1.93",
    );
    refused(
        "integrity-ours-own-pressure",
        |_, r| {
            let a = &mut speed_block(r, "orbitar", "input")["accuracy"];
            a["p_abinit_gpa"] = json!(1.0);
            a["d_p_gpa"] = json!(0.0);
        },
        "gives orbitar input at 8 threads p_abinit_gpa 1.0, but abinit input at 8 threads gives 1.03125",
    );
    refused(
        "integrity-ours-borrowed-pressure",
        |_, r| {
            let a = &mut speed_block(r, "orbitar", "held-out-b")["accuracy"];
            a["p_abinit_gpa"] = json!(1.03125);
            a["d_p_gpa"] = json!(0.03125);
        },
        &format!(
            "gives orbitar held-out-b at 8 threads p_abinit_gpa 1.03125, but abinit held-out-b at 8 threads gives {}",
            json!(P_REFERENCE)
        ),
    );
}

#[test]
fn an_energy_gap_is_measured_against_abinit_per_atom() {
    refused(
        "integrity-gap-per-cell",
        |_, r| {
            let a = &mut speed_block(r, "orbitar", "d")["accuracy"];
            a["d_e1_ha_per_atom"] = json!(128.0 / 131_072.0);
        },
        "gives orbitar d at 8 threads d_e1_ha_per_atom 0.0009765625, but its energies and pressures give Some(7.62939453125e-6)",
    );
    refused(
        "integrity-gap-unmeasured",
        |_, r| speed_block(r, "orbitar", "c")["accuracy"]["d_ha_per_atom"] = Value::Null,
        "gives orbitar c at 8 threads d_ha_per_atom null, but its energies and pressures give Some(",
    );
    refused(
        "integrity-gap-without-abinit",
        |_, r| speed_block(r, "abinit", "c")["e_ref_ha"] = Value::Null,
        "gives orbitar c at 8 threads d_e1_ha_per_atom 7.62939453125e-6, but its energies and pressures give None",
    );
}

#[test]
fn a_speed_record_under_a_schema_without_pinned_logs_is_refused() {
    refused(
        "integrity-schema",
        |_, r| r["schema"] = json!(4),
        "its schema 4 sums up its speed blocks with the platform's logarithms",
    );
}

fn summed_again(root: &Tree, r: &mut Value) {
    let made = xtask::harness::claim_summaries(root, r).unwrap();
    r["versus"] = made.versus;
    r["series"] = made.series;
    r["skipped"] = made.skipped;
}

#[test]
fn a_memory_readout_is_replayed_when_the_record_names_it_or_states_it() {
    refused(
        "integrity-readout-named",
        |root, r| {
            r["readouts"] = json!(["rss_exponent"]);
            summed_again(root, r);
        },
        "the record's metrics.rss_exponent is null",
    );
    refused(
        "integrity-readout-stated",
        |_, r| r["metrics"]["rss_exponent"] = json!(0.5),
        "the record's metrics.rss_exponent is 0.5",
    );
}

fn kept(name: &str, edit: impl Fn(&mut Value)) {
    let (root, mut record) = valid(name);
    record["outcome"] = json!("fail");
    record["failures"] =
        json!(["input: at ABINIT's frozen cutoff, the pressure misses its target"]);
    edit(&mut record);
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    assert_eq!(lever(&["results", "render"], &root), Vec::<String>::new());
    assert_eq!(s11(&root), Vec::<String>::new());
}

#[test]
fn a_failing_record_whose_accuracy_misses_its_target_is_kept() {
    kept("integrity-fail-kept", |r| {
        let a = &mut speed_block(r, "orbitar", "input")["accuracy"];
        a["p_orbitar_gpa"] = json!(1.25);
        a["d_p_gpa"] = json!(0.21875);
        a["pressure_holds"] = json!(false);
    });
}

#[test]
fn an_unmeasured_pressure_is_kept_as_unmeasured() {
    kept("integrity-unmeasured-kept", |r| {
        let a = &mut speed_block(r, "orbitar", "input")["accuracy"];
        a["p_orbitar_gpa"] = Value::Null;
        a["d_p_gpa"] = Value::Null;
        a["pressure_holds"] = Value::Null;
        a["pressure_unmeasured"] = json!("no reference run with stress");
    });
}

#[test]
fn render_draws_a_record_whose_commit_a_shallow_clone_lacks() {
    let (root, record) = valid("integrity-shallow");
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    commit(&root, "rows");
    for args in [
        &["checkout", "-q", "--orphan", "shallow"][..],
        &["commit", "-q", "-m", "shallow"],
    ] {
        git(&root, args);
    }
    assert_eq!(lever(&["results", "render"], &root), Vec::<String>::new());
    let science = s11(&root);
    assert!(has(&science, "which is no ancestor of HEAD"), "{science:?}");
}

#[test]
fn a_block_holds_the_accuracy_kind_of_its_own_code() {
    refused(
        "integrity-kind-rival",
        |_, r| {
            let ours = speed_block(r, "orbitar", "b")["accuracy"].clone();
            speed_block(r, "qe", "b")["accuracy"] = ours;
        },
        "holds orbitaR's kind of accuracy block for qe b at 8 threads",
    );
    refused(
        "integrity-kind-orbitar",
        |_, r| {
            let theirs = speed_block(r, "abinit", "input")["accuracy"].clone();
            speed_block(r, "orbitar", "input")["accuracy"] = theirs;
        },
        "holds a rival's kind of accuracy block for orbitar input at 8 threads",
    );
}

#[test]
fn a_pass_whose_energy_difference_misses_its_target_is_refused() {
    refused(
        "integrity-energy-target",
        |_, r| {
            let e = json!(3e-5);
            let abinit = speed_block(r, "abinit", "input");
            abinit["reuse_key"]["identity"]["calibration"][0][1] = e.clone();
            abinit["accuracy"]["e_ha_per_atom"] = e.clone();
            speed_block(r, "orbitar", "input")["accuracy"]["e_ha_per_atom"] = e;
        },
        "passes, but orbitar input at 8 threads misses its accuracy target: 2d + e holds false, pressure_holds Some(true)",
    );
}

#[test]
fn an_uncertified_pressure_residual_leaves_the_pressure_gap_unmeasured() {
    kept("integrity-uncertified-kept", |r| {
        let abinit = speed_block(r, "abinit", "input");
        abinit["reuse_key"]["identity"]["calibration"][0][2] = Value::Null;
        abinit["accuracy"]["e_p_gpa"] = Value::Null;
        let a = &mut speed_block(r, "orbitar", "input")["accuracy"];
        a["e_p_gpa"] = Value::Null;
        a["d_p_gpa"] = Value::Null;
        a["pressure_holds"] = Value::Null;
        a["pressure_unmeasured"] = json!("uncertified cutoff pressure residual");
    });
}

fn refused_abinit(r: &mut Value) {
    let abinit = speed_block(r, "abinit", "input");
    abinit["refused"] = json!("abinit input at 8 threads passes the memory guard");
    abinit["accuracy"] = Value::Null;
}

#[test]
fn a_failing_record_whose_abinit_block_was_refused_after_its_reference_run_is_kept() {
    kept("integrity-refused-abinit-kept", refused_abinit);
}

#[test]
fn a_pass_with_a_refused_block_is_refused() {
    refused(
        "integrity-refused-pass",
        |_, r| refused_abinit(r),
        "passes with a refused block for abinit input at 8 threads",
    );
}
