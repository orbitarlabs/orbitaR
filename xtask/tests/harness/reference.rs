use super::rival::{ABINIT, INPUT, PW, TUNED, rivals_tree};
use xtask::Env;

#[test]
fn a_tensor_reference_checks_shear_even_when_pressure_is_constant() {
    let abinit = format!(
        "{ABINIT}\nh=$(sed -n 's/^toldfe //p' run.abi)\nabinit_stress 0 | awk -v h=$h '{{if (h>5e-10 && /sigma\\(3 2\\)/) $6=\"1.000000000e-5\"; print}}'"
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
    let abinit = format!(
        "t=0.01\n{ABINIT}\np=$(awk '/^toldfe / {{print log($2)}}' run.abi)\nabinit_stress $p"
    );
    let root = rivals_tree("reference-six-decades", INPUT, TUNED, PW, &abinit);
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let findings = xtask::run(
        &["rivals", "reference", "abinit", "--cell", cell],
        &root,
        &env,
    );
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
    let root = rivals_tree("missing-stress-reference", INPUT, TUNED, PW, ABINIT);
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let findings = xtask::run(
        &[
            "rivals",
            "reference",
            "abinit",
            "--cell",
            "benchmarks/1_a/input.toml",
            "--stress-bound-gpa",
            "0.1",
        ],
        &root,
        &env,
    );
    assert!(
        crate::has(&findings, "stress unmeasured: missing full stress tensor"),
        "{findings:?}"
    );
}
