use super::super::rival::{ABINIT, INPUT, PW, RIVALS, TUNED, rivals_tree};
use crate::{Tree, write};
use serde_json::{Value, json};
use std::{fs, path::Path};
use xtask::Env;

const CELL: &str = "benchmarks/1_a/input.toml";

fn env(root: &Tree) -> Env {
    Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    }
}

fn record(dir: &Path) -> Value {
    let mut rows = fs::read_dir(dir).unwrap();
    let file = rows.next().unwrap().unwrap();
    assert!(rows.next().is_none());
    serde_json::from_slice(&fs::read(file.path()).unwrap()).unwrap()
}

fn fixture(name: &str, abinit: &str, qe: &str) -> Tree {
    let input = INPUT.replace("[scf]", "[scf]\nmax_iterations = 37");
    let root = rivals_tree(
        name,
        &input,
        TUNED,
        &format!("t=0.01\n{PW}\n{qe}"),
        &format!("t=0.01\n{ABINIT}\n{abinit}"),
    );
    let settings = RIVALS
        .replace("[abinit]", "[abinit]\nstop_floor_ha = 1e-10")
        .replace("[qe]", "[qe]\nstop_floor_ha = 1e-10");
    write(&root, "benchmarks/RIVALS.toml", &settings);
    root
}

fn replay(root: &Tree, code: &str) -> (Vec<String>, Value) {
    let findings = xtask::run(
        &[
            "rivals",
            "reference",
            code,
            "--cell",
            CELL,
            "--calibration-cutoff-ha",
            "10",
        ],
        root,
        &env(root),
    );
    let row = record(&root.join(format!("target/rival-references/{code}")));
    (findings, row)
}

const ABINIT_OUTPUT: &str = r#"v=$(awk '/^toldfe / {print ($2 > 5e-10 ? "0.000010" : "0.000020")}' run.abi)
echo " ETOT  2  -2.00000000   -1.25D-08   1E-4  0.0"
echo " At SCF step 2, converged"
echo " Magnetization (Bohr magneton)= 0.25"
echo ' Integrated electronic and magnetization densities in atomic spheres'
echo ' Atom type up down density magnetization'
echo ' 1 1 3 1 4 +1.25'
echo ' 2 1 1 2 3 -1.00'
echo ' ---'
echo 'Cartesian components of stress tensor (hartree/bohr^3)'
echo " sigma(1 1)= $v  sigma(3 2)= 0.000006"
echo ' sigma(2 2)= 0.000002  sigma(3 1)= 0.000005'
echo ' sigma(3 3)= 0.000003  sigma(2 1)= 0.000004'
echo native > run.abo
echo diagnostic >&2"#;

const QE_OUTPUT: &str = r#"v=$(awk '/conv_thr/ {print ($3 > 1e-9 ? "0.000010" : "0.000020")}' pw.in)
echo ' iteration # 7'
echo ' estimated scf accuracy    <  2.50E-08 Ry'
echo ' convergence has been achieved in 7 iterations'
echo ' total magnetization       = 0.25 Bohr mag/cell'
echo ' Magnetic moment per site'
echo ' atom: 1 charge: 4.0 magn= 1.25'
echo ' atom: 2 charge: 3.0 magn= -1.00'
echo
echo 'total stress (Ry/bohr**3)  (kbar)'
echo " $v 0.000004 0.000005 0 0 0"
echo ' 0.000004 0.000002 0.000006 0 0 0'
echo ' 0.000005 0.000006 0.000003 0 0 0'
echo native > pw.out
echo diagnostic >&2"#;

#[test]
fn a_refused_decade_keeps_each_rivals_printed_values_and_cold_files_in_its_finding_and_record() {
    for (code, scale, steps, native, deck) in [
        ("abinit", 29421.015697, 2, "run.abo", "run.abi"),
        ("qe", -29421.015697 / 2.0, 7, "pw.out", "pw.in"),
    ] {
        let root = fixture("refusal-evidence", ABINIT_OUTPUT, QE_OUTPUT);
        let (findings, row) = replay(&root, code);
        assert_eq!(findings.len(), 1, "{findings:?}");
        let (_, published) = findings[0].rsplit_once("; refused pairs: ").unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(published).unwrap(),
            row["refused_pairs"]
        );
        assert!(row["pressure_reference"].is_null());
        let pairs = row["refused_pairs"].as_array().unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0]["code"], code);
        assert_eq!(pairs[0]["cutoff_ha"], 10.0);
        let samples = pairs[0]["samples"].as_array().unwrap();
        assert_eq!(samples.len(), 2);
        let evidence = root.join("target/rival-evidence");
        assert_eq!(fs::read_dir(evidence.join("runs")).unwrap().count(), 2);
        for (i, sample) in samples.iter().enumerate() {
            assert_eq!(sample["requested_stop_ha"], [1e-9, 1e-10][i]);
            assert_eq!(sample["step_cap"], 37);
            assert_eq!(sample["steps"], steps);
            let (delta, accuracy, message) = match code {
                "abinit" => (json!(-1.25e-8), Value::Null, "At SCF step 2, converged"),
                _ => (
                    Value::Null,
                    json!(1.25e-8),
                    "convergence has been achieved in 7 iterations",
                ),
            };
            assert_eq!(sample["last_energy_change_ha"], delta);
            assert_eq!(sample["estimated_accuracy_ha"], accuracy);
            assert_eq!(sample["stop_message"], message);
            assert_eq!(sample["total_moment_mu_b"], 0.25);
            assert_eq!(sample["site_moments_mu_b"], json!([1.25, -1.0]));
            let v = [10., 20.][i];
            let values = [[v, 4., 5.], [4., 2., 6.], [5., 6., 3.]];
            let near = |value: &Value, expected: f64| {
                assert!(
                    (value.as_f64().unwrap() - expected).abs() < 1e-13,
                    "{value} vs {expected}"
                );
            };
            for (j, r) in values.iter().enumerate() {
                for (k, entry) in r.iter().enumerate() {
                    near(&sample["stress_gpa"][j][k], entry * 1e-6 * scale);
                    near(&sample["resolution_gpa"][j][k], 0.5e-6 * scale.abs());
                }
            }
            near(&sample["pressure_gpa"], -(v + 5.0) / 3.0 * 1e-6 * scale);
            near(&sample["pressure_resolution_gpa"], 0.5e-6 * scale.abs());
            let dir = evidence.join(sample["output_dir"].as_str().unwrap());
            assert!(dir.join(deck).is_file());
            assert_eq!(fs::read_to_string(dir.join(native)).unwrap(), "native\n");
            assert_eq!(
                fs::read_to_string(dir.join("stderr")).unwrap(),
                "diagnostic\n"
            );
            use sha2::{Digest, Sha256};
            assert_eq!(
                sample["output_sha256"],
                crate::harness::hex(&Sha256::digest(fs::read(dir.join("stdout")).unwrap()))
            );
        }
    }
}

#[test]
fn an_immediate_pass_keeps_only_the_existing_certificate() {
    let root = fixture("accepted-evidence", "abinit_stress 0", "");
    let findings = xtask::run(
        &["rivals", "reference", "abinit", "--cell", CELL],
        &root,
        &env(&root),
    );
    assert!(findings.is_empty(), "{findings:?}");
    let row = record(&root.join("target/rival-references/abinit"));
    let keys = |v: &Value| {
        v.as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
    };
    let fields = |s: &str| {
        s.split_whitespace()
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(
        keys(&row),
        fields(
            "code input_sha256 threads cutoff_ha layout mixing files pressure_reference pressure_unmeasured"
        )
    );
    let pair = &row["pressure_reference"];
    assert_eq!(
        keys(pair),
        fields("policy budget_gpa coarse tight pressure_change_gpa max_component_change_gpa")
    );
    assert!(row["pressure_unmeasured"].is_null());
    assert_eq!(row["cutoff_ha"], 10.0);
    assert_eq!(row["threads"], 8);
    assert_eq!(pair["policy"], 1);
    assert_eq!(pair["budget_gpa"], 0.1 * 0.1 / 4.0);
    assert_eq!(pair["pressure_change_gpa"], 0.0);
    assert_eq!(pair["max_component_change_gpa"], 0.0);
    let coarse = pair["coarse"]["stop_ha"].as_f64().unwrap();
    assert_eq!(pair["tight"]["stop_ha"], coarse / 10.0);
    assert_ne!(pair["coarse"]["deck_sha256"], pair["tight"]["deck_sha256"]);
    for s in [&pair["coarse"], &pair["tight"]] {
        assert_eq!(s["steps"], 1);
        assert_eq!(s["energy_ha"], -2.0);
        assert_eq!(s["moments"], json!([]));
        assert_eq!(
            s["stress_gpa"],
            serde_json::to_value([[0.0; 3]; 3]).unwrap()
        );
        assert_eq!(s["output_sha256"].as_str().unwrap().len(), 64);
        assert_eq!(
            keys(s),
            fields(
                "stop_ha steps energy_ha stress_gpa resolution_gpa moments deck_sha256 output_sha256"
            )
        );
    }
    assert_eq!(
        fs::read_dir(root.join("target/rival-evidence/runs"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn a_tighter_process_failure_keeps_the_partial_run_with_its_coarse_partner() {
    let shell = r#"abinit_stress 0
if awk '/^toldfe / {exit !($2<5e-10)}' run.abi; then echo 'aborted SCF' >&2; exit 7; fi"#;
    let root = fixture("partial-evidence", shell, "");
    let (findings, row) = replay(&root, "abinit");
    assert!(crate::has(&findings, "aborted SCF"));
    let events = row["refused_pairs"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    let runs = events[0]["samples"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0]["requested_stop_ha"], 1e-9);
    assert_eq!(runs[1]["requested_stop_ha"], 1e-10);
    assert!(runs[1]["total_moment_mu_b"].is_null());
    assert!(runs[1]["site_moments_mu_b"].is_null());
}

#[test]
fn a_failed_high_cutoff_keeps_lower_pairs_without_certifying_or_freezing_them() {
    let shell = r#"p=$(awk '/^ecut / {c=$2} /^toldfe / {h=$2} END {print (c==20 && h<5e-10 ? 1 : 0)}' run.abi)
abinit_stress "$p""#;
    let root = fixture("unanchored-ladder", shell, "");
    let tuned = root.join("benchmarks/TUNED.toml");
    let before = fs::read(&tuned).unwrap();
    let findings = xtask::run(&["rivals", "calibrate", "abinit"], &root, &env(&root));
    assert!(crate::has(&findings, "no passing decade"), "{findings:?}");
    let row = record(&root.join("target/rival-evidence/calibration/abinit"));
    assert_eq!(row["high_reference_certified"], false);
    assert_eq!(row["required_high_cutoff_ha"], 20.0);
    assert_eq!(
        row["pressure_unmeasured"],
        "no certified high-cutoff reference"
    );
    let pairs = row["pressure_references"].as_array().unwrap();
    assert_eq!(pairs.len(), 4);
    for (rung, cutoff) in pairs.iter().zip([6., 8., 10., 12.]) {
        assert_eq!(rung["cutoff_ha"], cutoff);
        assert_eq!(rung["pressure_unmeasured"], row["pressure_unmeasured"]);
        assert_eq!(rung["pair"]["tight"]["stop_ha"], 1e-10);
    }
    assert_eq!(row["refused_pairs"][0]["cutoff_ha"], 20.0);
    assert_eq!(fs::read(tuned).unwrap(), before);
    assert_eq!(
        fs::read_dir(root.join("target/rival-evidence/runs"))
            .unwrap()
            .count(),
        2
    );
}

#[test]
fn passing_after_drift_keeps_only_the_runs_in_the_refused_pair() {
    let shell = r#"p=$(awk '/^toldfe / {print ($2 > 5e-10 ? 1 : 0)}' run.abi)
abinit_stress "$p""#;
    let root = fixture("later-pass", shell, "");
    write(&root, "benchmarks/RIVALS.toml", RIVALS);
    let findings = xtask::run(
        &["rivals", "reference", "abinit", "--cell", CELL],
        &root,
        &env(&root),
    );
    assert!(findings.is_empty(), "{findings:?}");
    let row = record(&root.join("target/rival-references/abinit"));
    let pairs = row["refused_pairs"].as_array().unwrap();
    assert_eq!(pairs.len(), 1);
    assert_eq!(
        pairs[0]["samples"][1]["requested_stop_ha"],
        row["pressure_reference"]["coarse"]["stop_ha"]
    );
    assert_eq!(
        fs::read_dir(root.join("target/rival-evidence/runs"))
            .unwrap()
            .count(),
        2
    );
}

#[test]
fn a_partial_tensor_retains_the_independently_printed_pressure() {
    for (code, pressure, half_unit) in [("qe", 1.25, 0.005), ("abinit", 12.5, 0.05)] {
        let root = fixture(
            "partial-pressure",
            "echo 'stress tensor (GPa) [Pressure= 12.5 GPa]'",
            "echo 'total stress (Ry/bohr**3) (kbar) P= 12.5'",
        );
        let (findings, row) = replay(&root, code);
        assert!(crate::has(&findings, "missing full stress tensor"));
        let sample = &row["refused_pairs"][0]["samples"][0];
        assert_eq!(sample["pressure_gpa"], pressure);
        assert!((sample["pressure_resolution_gpa"].as_f64().unwrap() - half_unit).abs() < 1e-15);
        assert!(sample["stress_gpa"].is_null());
        assert!(sample["resolution_gpa"].is_null());
    }
}
