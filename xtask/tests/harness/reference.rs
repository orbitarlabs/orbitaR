mod evidence;

use super::rival::{ABINIT, INPUT, PW, TUNED, rivals_tree};
use xtask::Env;

#[test]
fn a_tensor_reference_checks_shear_even_when_pressure_is_constant() {
    let abinit = format!(
        "{ABINIT}\nh=$(sed -n 's/^tolvrs //p' run.abi)\nabinit_stress 0 | awk -v h=$h '{{if (/sigma\\(3 2\\)/) $6=(h>5e-13 ? \"1.000000000e-5\" : \"2.000000000e-5\"); print}}'"
    );
    let root = rivals_tree("live-tensor", INPUT, TUNED, PW, &abinit);
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let dir = root.join("target/rival-references/abinit");
    for (name, extra) in [
        ("pressure", vec![]),
        ("stress", vec!["--stress-bound-gpa", "0.1"]),
    ] {
        let mut args = vec![
            "rivals",
            "reference",
            "abinit",
            "--cell",
            "benchmarks/1_a/input.toml",
        ];
        args.extend(extra);
        let findings = xtask::run(&args, &root, &env);
        assert!(findings.is_empty(), "{findings:?}");
        let file = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .find(|e| {
                e.file_name()
                    .to_string_lossy()
                    .ends_with(&format!("-8-{name}.json"))
            })
            .unwrap();
        let row: serde_json::Value =
            serde_json::from_slice(&std::fs::read(file.path()).unwrap()).unwrap();
        let pair = &row[format!("{name}_reference")];
        assert_eq!(pair["pressure_change_gpa"], 0.0);
        let h = pair["coarse"]["tolvrs"].as_f64().unwrap();
        assert_eq!(h > 5e-13, name == "pressure", "{row}");
    }
}

#[test]
fn a_reference_still_drifting_through_the_six_tolvrs_decades_is_unmeasured() {
    let cell = "benchmarks/1_a/input.toml";
    let root = rivals_tree("reference-six-decades", INPUT, TUNED, PW, ABINIT);
    let log = root.join("stops");
    let abinit = format!(
        "t=0.01\n{ABINIT}\nh=$(sed -n 's/^tolvrs //p' run.abi)\necho \"$h\" >> '{}'\np=$(awk -v h=$h 'BEGIN {{print log(h)}}')\nabinit_stress $p",
        log.display()
    );
    super::rival::script(&root.join("rivals/abinit/bin/abinit"), &abinit);
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let findings = xtask::run(
        &["rivals", "reference", "abinit", "--cell", cell],
        &root,
        &env,
    );
    let runs = std::fs::read_to_string(log).unwrap();
    let stops: Vec<f64> = runs.lines().map(|line| line.parse().unwrap()).collect();
    assert_eq!(
        stops,
        [1e-12, 1e-13, 1e-14, 1e-15, 1e-16, 1e-17, 1e-18],
        "{stops:?}"
    );
    assert_eq!(
        stops[0], 1e-12,
        "ABINIT accuracy level 6 sets tolvrs to 1.0d-12: https://docs.abinit.org/variables/basic/#accuracy"
    );
    assert_eq!(
        stops[6], 1e-18,
        "ABINIT uses this residual for accurate forces and stresses in structural optimization: https://docs.abinit.org/tutorial/elastic/"
    );
    let reason = "pressure unmeasured: no passing decade before the stop floor 1e-18 (tolvrs)";
    assert!(crate::has(&findings, reason), "{findings:?}");
    let file = std::fs::read_dir(root.join("target/rival-references/abinit"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let row: serde_json::Value =
        serde_json::from_slice(&std::fs::read(file.path()).unwrap()).unwrap();
    assert_eq!(row["pressure_unmeasured"], reason);
    assert!(row["pressure_reference"].is_null());
}

#[test]
fn a_missing_tensor_is_reported_for_the_requested_stress() {
    let findings = abinit_reference(
        "missing-stress-reference",
        INPUT,
        "",
        &["--stress-bound-gpa", "0.1"],
    );
    assert!(
        crate::has(&findings, "stress unmeasured: missing full stress tensor"),
        "{findings:?}"
    );
}

fn abinit_reference(name: &str, input: &str, output: &str, extra: &[&str]) -> Vec<String> {
    let abinit = format!("t=0.01\n{ABINIT}\n{output}");
    let root = rivals_tree(name, input, TUNED, PW, &abinit);
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let mut args = vec![
        "rivals",
        "reference",
        "abinit",
        "--cell",
        "benchmarks/1_a/input.toml",
    ];
    args.extend_from_slice(extra);
    xtask::run(&args, &root, &env)
}

#[test]
fn the_rounding_of_both_runs_counts_against_the_reference_budget() {
    let printed = "abinit_stress 0 | awk '/sigma/ {$3=$6=\"0.0000000\"} {print}'";
    for (name, extra) in [
        ("pressure", &[][..]),
        ("stress", &["--stress-bound-gpa", "0.025"][..]),
    ] {
        let findings = abinit_reference("reference-rounded-pair", INPUT, printed, extra);
        assert!(
            crate::has(&findings, &format!("{name} unmeasured: no passing decade")),
            "{findings:?}"
        );
    }
}

#[test]
fn a_nonfinite_printed_stress_component_leaves_the_tensor_unmeasured() {
    let findings = abinit_reference(
        "reference-nan-component",
        INPUT,
        "abinit_stress 0 | awk '/sigma/ {$6=\"NaN\"} {print}'",
        &[],
    );
    assert!(
        crate::has(&findings, "pressure unmeasured: missing full stress tensor"),
        "{findings:?}"
    );
}

#[test]
fn a_wrong_abinit_tensor_index_is_refused_even_when_the_other_indices_match() {
    for (field, wrong) in [(1, "sigma(2"), (2, "2)="), (4, "sigma(2"), (5, "1)=")] {
        let printed =
            format!("abinit_stress 0 | awk '/sigma\\(1 1\\)/ {{${field}=\"{wrong}\"}} {{print}}'");
        let findings = abinit_reference("reference-wrong-index", INPUT, &printed, &[]);
        assert!(
            crate::has(&findings, "pressure unmeasured: missing full stress tensor"),
            "{field}: {findings:?}"
        );
    }
}

#[test]
fn an_abinit_pressure_reference_is_independent_of_the_energy_stop_floor() {
    let root = rivals_tree(
        "energy-floor-independent",
        INPUT,
        TUNED,
        PW,
        &format!("{ABINIT}\nabinit_stress 0"),
    );
    crate::write(
        &root,
        "benchmarks/RIVALS.toml",
        &super::rival::RIVALS.replace("[abinit]", "[abinit]\nstop_floor_ha = 1.0"),
    );
    let findings = xtask::run(
        &[
            "rivals",
            "reference",
            "abinit",
            "--cell",
            "benchmarks/1_a/input.toml",
        ],
        &root,
        &Env {
            rivals: Some(root.join("rivals")),
            ..crate::env(false)
        },
    );
    assert!(findings.is_empty(), "{findings:?}");
}

#[test]
fn a_failed_tighter_reference_reports_the_rivals_diagnostic() {
    let printed = "if awk '/^tolvrs / {exit !($2 < 5e-13)}' run.abi; then echo 'failed at tighter stop' >&2; exit 7; fi\nabinit_stress 0";
    let findings = abinit_reference("reference-failed-check", INPUT, printed, &[]);
    assert!(
        crate::has(&findings, "failed at tighter stop"),
        "{findings:?}"
    );
}

#[test]
fn a_component_bound_whose_drift_budget_underflows_leaves_stress_unmeasured() {
    let findings = abinit_reference(
        "stress-zero-budget",
        INPUT,
        "abinit_stress 0",
        &["--stress-bound-gpa", "5e-324"],
    );
    assert!(
        crate::has(&findings, "stress unmeasured: no passing decade"),
        "{findings:?}"
    );
}

#[test]
fn a_reported_tolvrs_that_differs_from_the_requested_stop_cannot_certify_a_pair() {
    let output = "abinit_stress 0 | sed 's/1.00E-13 =>converged/1.00E-12 =>converged/'";
    let findings = abinit_reference("different-tolvrs", INPUT, output, &[]);
    assert!(
        crate::has(&findings, "ABINIT did not confirm tolvrs 1e-13"),
        "{findings:?}"
    );
}

#[test]
fn a_reported_residual_above_the_requested_tolvrs_cannot_certify_a_pair() {
    let output = "abinit_stress 0 | sed 's/5.00E-14 </5.00E-12 </'";
    let findings = abinit_reference("unreached-tolvrs", INPUT, output, &[]);
    assert!(
        crate::has(&findings, "ABINIT did not confirm tolvrs 1e-13"),
        "{findings:?}"
    );
}

#[test]
fn the_first_tolvrs_sample_records_the_residual_printed_by_abinit() {
    let output = "abinit_stress 0 | sed 's/^ At SCF step .*1.00E-12 =>converged.$/ At SCF step   31       nres2   =  6.14E-13 < tolvrs=  1.00E-12 =>converged./'";
    let root = rivals_tree(
        "abinit-reported-residual",
        INPUT,
        TUNED,
        PW,
        &format!("{ABINIT}\n{output}"),
    );
    let findings = xtask::run(
        &[
            "rivals",
            "reference",
            "abinit",
            "--cell",
            "benchmarks/1_a/input.toml",
        ],
        &root,
        &Env {
            rivals: Some(root.join("rivals")),
            ..crate::env(false)
        },
    );
    assert!(findings.is_empty(), "{findings:?}");
    let path = std::fs::read_dir(root.join("target/rival-references/abinit"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let row: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let sample = &row["pressure_reference"]["coarse"];
    assert_eq!(sample["residual"], 6.14e-13);
    assert_eq!(sample["tolvrs"], 1e-12);
}

#[test]
fn an_unfloored_qe_pressure_reference_stops_after_six_pairs() {
    let pw = format!(
        "t=0.01\n{PW}\nh=$(awk '/conv_thr/ {{print $3/2}}' pw.in)\np=$(awk -v h=$h 'BEGIN {{print log(h)}}')\nqe_stress $p"
    );
    let root = rivals_tree("qe-reference-six-decades", INPUT, TUNED, &pw, ABINIT);
    let findings = xtask::run(
        &[
            "rivals",
            "reference",
            "qe",
            "--cell",
            "benchmarks/1_a/input.toml",
        ],
        &root,
        &Env {
            rivals: Some(root.join("rivals")),
            ..crate::env(false)
        },
    );
    assert!(
        crate::has(
            &findings,
            "pressure unmeasured: no passing pair in 6 decades"
        ),
        "{findings:?}"
    );
}

#[test]
fn a_qe_reference_at_zero_energy_stop_has_no_tighter_check() {
    let empty = INPUT
        .replace("[\"Si\"]", "[]")
        .replace("[[0.0, 0.0, 0.25]]", "[]");
    let root = rivals_tree(
        "qe-reference-zero-stop",
        &empty,
        TUNED,
        &format!("{PW}\nqe_stress 0"),
        ABINIT,
    );
    let findings = xtask::run(
        &[
            "rivals",
            "reference",
            "qe",
            "--cell",
            "benchmarks/1_a/input.toml",
        ],
        &root,
        &Env {
            rivals: Some(root.join("rivals")),
            ..crate::env(false)
        },
    );
    assert!(
        crate::has(&findings, "no passing decade before the stop floor"),
        "{findings:?}"
    );
}

#[test]
fn every_certified_calibration_row_of_the_committed_tuned_toml_stays_certified() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let rows = xtask::harness::certified_calibration_rows(repo).unwrap();
    for code in ["qe", "abinit"] {
        let [kept, lost] = &rows[code];
        assert!(!kept.is_empty(), "{code}: no certified row read");
        assert_eq!(lost, &Vec::<String>::new(), "{code}");
    }
}

#[test]
fn a_calibration_row_counts_as_certified_or_lost_only_when_both_its_pressure_terms_are_finite() {
    let tuned = super::rival::TUNED.replace(
        "[[10.0, 1e-6, 0.0, 2e-6, 0.0], [13.0, 1e-6, 0.0, 2e-6, 0.0]]",
        "[[10.0, 1e-6, 0.0, 2e-6, 0.0], [11.0, 1e-6, nan, 2e-6, 0.0], [12.0, 1e-6, 0.0, 2e-6, nan]]",
    );
    assert_ne!(tuned, super::rival::TUNED);
    let root = rivals_tree("certified-rows-finite", INPUT, &tuned, PW, ABINIT);
    let rows = xtask::harness::certified_calibration_rows(&root).unwrap();
    assert_eq!(
        rows["abinit"],
        [
            vec!["benchmarks/1_a/input.toml at 10 Ha".to_owned()],
            Vec::new()
        ]
    );
    assert_eq!(rows["qe"], [Vec::<String>::new(), Vec::new()]);
}
