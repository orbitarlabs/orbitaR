mod evidence;

use super::rival::{ABINIT, INPUT, PW, TUNED, rivals_tree};
use xtask::Env;

#[test]
fn a_tensor_reference_checks_shear_even_when_pressure_is_constant() {
    let abinit = format!(
        "{ABINIT}\nh=$(sed -n 's/^toldfe //p' run.abi)\nabinit_stress 0 | awk -v h=$h '{{if (/sigma\\(3 2\\)/) $6=(h>5e-10 ? \"1.000000000e-5\" : \"2.000000000e-5\"); print}}'"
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
        let h = pair["coarse"]["stop_ha"].as_f64().unwrap();
        assert_eq!(h > 5e-10, name == "pressure", "{row}");
    }
}

#[test]
fn a_reference_still_drifting_after_six_decades_without_a_floor_is_unmeasured() {
    let cell = "benchmarks/1_a/input.toml";
    let root = rivals_tree("reference-six-decades", INPUT, TUNED, PW, ABINIT);
    let log = root.join("stops");
    let abinit = format!(
        "t=0.01\n{ABINIT}\nh=$(sed -n 's/^toldfe //p' run.abi)\necho \"$h\" >> '{}'\np=$(awk -v h=$h 'BEGIN {{print log(h)}}')\nabinit_stress $p",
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
    assert_eq!(stops.len(), 7, "{stops:?}");
    for pair in stops.windows(2) {
        assert_eq!(pair[1], pair[0] / 10.0);
    }
    let reason = "pressure unmeasured: no passing pair in 6 decades";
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
            crate::has(&findings, &format!("{name} unmeasured: no passing pair")),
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
fn a_reference_at_zero_stop_has_no_tighter_check() {
    let empty = INPUT
        .replace("[\"Si\"]", "[]")
        .replace("[[0.0, 0.0, 0.25]]", "[]");
    let findings = abinit_reference("reference-zero-stop", &empty, "abinit_stress 0", &[]);
    assert!(
        crate::has(&findings, "no passing decade before the stop floor"),
        "{findings:?}"
    );
}

#[test]
fn a_failed_tighter_reference_reports_the_rivals_diagnostic() {
    let printed = "if awk '/^toldfe / {exit !($2 < 5e-10)}' run.abi; then echo 'failed at tighter stop' >&2; exit 7; fi\nabinit_stress 0";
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
        crate::has(&findings, "stress unmeasured: no passing pair"),
        "{findings:?}"
    );
}
