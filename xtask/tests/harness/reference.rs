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
