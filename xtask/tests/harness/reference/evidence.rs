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
    replay_at(root, code, "10")
}

fn replay_at(root: &Tree, code: &str, cutoff: &str) -> (Vec<String>, Value) {
    let findings = xtask::run(
        &[
            "rivals",
            "reference",
            code,
            "--cell",
            CELL,
            "--calibration-cutoff-ha",
            cutoff,
        ],
        root,
        &env(root),
    );
    let row = record(&root.join(format!("target/rival-references/{code}")));
    (findings, row)
}

fn nio_drift() -> Tree {
    let input = include_str!("../../../../benchmarks/11_speed_scaling/inputs/nio.toml");
    let root = rivals_tree("nio-pressure-drift", input, TUNED, PW, "");
    let atoms = [
        ("pbe", "Ni", r#"<atom Z="28" valence="18"/>"#, None),
        ("pbe", "O", r#"<atom Z="8" valence="6"/>"#, None),
    ];
    for (_, element, atom, _) in atoms {
        write(
            &root,
            &format!("target/datasets/JTH-PBE-v2.0/{element}/{element}.xml"),
            atom,
        );
    }
    write(
        &root,
        "datasets/jth-2.0.toml",
        &crate::harness::jth("file:///nowhere", &atoms),
    );
    write(
        &root,
        "benchmarks/RIVALS.toml",
        &RIVALS.replace("pressure_gpa = 0.1", "pressure_gpa = 0.0001"),
    );
    for (limit, output) in [
        ("1e-12", include_str!("fixtures/nio45-1e-12.abo")),
        ("1e-13", include_str!("fixtures/nio45-1e-13.abo")),
        ("1e-14", include_str!("fixtures/nio45-1e-14.abo")),
    ] {
        write(&root, &format!("nio-{limit}.abo"), output);
    }
    let replay = format!(
        r#"limit=$(awk '/^tolvrs / {{print $2}}' run.abi)
cp '{}/nio-'"$limit"'.abo' run.abo || exit 1
cat run.abo
echo diagnostic >&2"#,
        root.display()
    );
    super::super::rival::script(&root.join("rivals/abinit/bin/abinit"), &replay);
    root
}

fn capped_fixture(name: &str, qe: &str) -> Tree {
    let root = fixture(name, "", qe);
    write(
        &root,
        CELL,
        &INPUT.replace("[scf]", "[scf]\nmax_iterations = 8"),
    );
    let output = include_str!("fixtures/oxygen-capped.abo");
    super::super::rival::script(
        &root.join("rivals/abinit/bin/abinit"),
        &format!("cat <<'OUT'\n{output}OUT"),
    );
    root
}

const QE_OUTPUT: &str = r#"h=$(awk '/conv_thr/ {print $3/2}' pw.in)
if awk -v h="$h" 'BEGIN {exit !(h>5e-10)}'; then
cat <<'OUT'
     iteration # 10     ecut=    16.00 Ry     beta= 0.70
     estimated scf accuracy    <          6.0E-09 Ry
     total magnetization       =     2.00 Bohr mag/cell
     Magnetic moment per site  (integrated on atomic sphere of radius R)
     atom   1 (R=0.413)  charge=  5.8041  magn=  1.9359

     convergence has been achieved in  10 iterations
          total   stress  (Ry/bohr**3)                   (kbar)     P=    -1202.88
  -0.00797601   0.00028893   0.00011273        -1173.31       42.50       16.58
   0.00028893  -0.00849197  -0.00038076           42.50    -1249.21      -56.01
   0.00011273  -0.00038076  -0.00806304           16.58      -56.01    -1186.11
OUT
else
cat <<'OUT'
     iteration # 10     ecut=    16.00 Ry     beta= 0.70
     estimated scf accuracy    <          4.4E-09 Ry
     total magnetization       =     2.00 Bohr mag/cell
     Magnetic moment per site  (integrated on atomic sphere of radius R)
     atom   1 (R=0.413)  charge=  5.8214  magn=  1.9405

     convergence has been achieved in  10 iterations
          total   stress  (Ry/bohr**3)                   (kbar)     P=    -1197.25
  -0.00805236   0.00023799   0.00010118        -1184.54       35.01       14.88
   0.00023799  -0.00840074  -0.00039202           35.01    -1235.79      -57.67
   0.00010118  -0.00039202  -0.00796315           14.88      -57.67    -1171.42
OUT
fi
echo native > pw.out
echo diagnostic >&2"#;

#[test]
fn a_refused_decade_keeps_each_rivals_printed_values_and_cold_files() {
    for (code, scale, native, deck) in [
        ("abinit", 29421.015697, "run.abo", "run.abi"),
        ("qe", -29421.015697 / 2.0, "pw.out", "pw.in"),
    ] {
        let root = if code == "abinit" {
            nio_drift()
        } else {
            fixture("refusal-evidence", "", QE_OUTPUT)
        };
        let cutoff = if code == "abinit" { "45" } else { "10" };
        let (findings, row) = replay_at(&root, code, cutoff);
        if code == "abinit" {
            assert!(findings.is_empty(), "{findings:?}");
            let pair = &row["pressure_reference"];
            assert_eq!(pair["coarse"]["tolvrs"], 1e-13);
            assert_eq!(pair["tight"]["tolvrs"], 1e-14);
            assert_eq!(pair["coarse"]["steps"], 37);
            assert_eq!(pair["tight"]["steps"], 40);
            assert_eq!(pair["budget_gpa"], 0.0001 * 0.1 / 4.0);
            assert!(pair["pressure_change_gpa"].as_f64().unwrap() < 2.5e-6);
        } else {
            assert_eq!(findings.len(), 1, "{findings:?}");
            assert!(findings[0].contains(&row["refused_pairs"].to_string()));
            assert!(row["pressure_reference"].is_null());
        }
        let pairs = row["refused_pairs"].as_array().unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0]["code"], code);
        assert_eq!(pairs[0]["cutoff_ha"], cutoff.parse::<f64>().unwrap());
        let samples = pairs[0]["samples"].as_array().unwrap();
        assert_eq!(samples.len(), 2);
        if code == "abinit" {
            assert!(
                pairs[0]["reason"]
                    .as_str()
                    .unwrap()
                    .contains("drift budget")
            );
            let drift = (samples[0]["pressure_gpa"].as_f64().unwrap()
                - samples[1]["pressure_gpa"].as_f64().unwrap())
            .abs();
            assert!(drift > 2.5e-6);
        }
        let evidence = root.join("target/rival-evidence");
        assert_eq!(fs::read_dir(evidence.join("runs")).unwrap().count(), 2);
        for (i, sample) in samples.iter().enumerate() {
            if code == "abinit" {
                assert_eq!(sample["requested_tolvrs"], [1e-12, 1e-13][i]);
                assert_eq!(sample["residual"], [5.63e-13, 4.44e-14][i]);
            } else {
                assert_eq!(sample["requested_stop_ha"], [1e-9, 1e-10][i]);
            }
            assert_eq!(sample["step_cap"], if code == "abinit" { 500 } else { 37 });
            let (iteration, delta, accuracy, message, total, site, values, rounding) = match (
                code, i,
            ) {
                ("abinit", 0) => (
                    34,
                    json!(-3.18e-12),
                    Value::Null,
                    "At SCF step   34       nres2   =  5.63E-13 < tolvrs=  1.00E-12 =>converged.",
                    0.0,
                    json!([1.122879, -1.122882, 2e-06, 2e-06]),
                    [
                        [-1.68981827e-05, 0.000195542828, 0.000195542813],
                        [0.000195542828, 6.15471177e-05, -8.66085775e-05],
                        [0.000195542813, -8.66085775e-05, 6.1547106e-05],
                    ],
                    [
                        [5e-14, 5e-13, 5e-13],
                        [5e-13, 5e-14, 5e-14],
                        [5e-13, 5e-14, 5e-14],
                    ],
                ),
                ("abinit", 1) => (
                    37,
                    json!(3.69e-12),
                    Value::Null,
                    "At SCF step   37       nres2   =  4.44E-14 < tolvrs=  1.00E-13 =>converged.",
                    0.0,
                    json!([1.122879, -1.122882, 2e-06, 2e-06]),
                    [
                        [-1.68980099e-05, 0.00019554284, 0.000195542839],
                        [0.00019554284, 6.15472886e-05, -8.66085674e-05],
                        [0.000195542839, -8.66085674e-05, 6.15472895e-05],
                    ],
                    [
                        [5e-14, 5e-13, 5e-13],
                        [5e-13, 5e-14, 5e-14],
                        [5e-13, 5e-14, 5e-14],
                    ],
                ),
                ("qe", 0) => (
                    10,
                    Value::Null,
                    json!(3e-09),
                    "convergence has been achieved in  10 iterations",
                    2.0,
                    json!([1.9359]),
                    [
                        [-0.00797601, 0.00028893, 0.00011273],
                        [0.00028893, -0.00849197, -0.00038076],
                        [0.00011273, -0.00038076, -0.00806304],
                    ],
                    [[5e-9, 5e-9, 5e-9], [5e-9, 5e-9, 5e-9], [5e-9, 5e-9, 5e-9]],
                ),
                ("qe", 1) => (
                    10,
                    Value::Null,
                    json!(2.2e-09),
                    "convergence has been achieved in  10 iterations",
                    2.0,
                    json!([1.9405]),
                    [
                        [-0.00805236, 0.00023799, 0.00010118],
                        [0.00023799, -0.00840074, -0.00039202],
                        [0.00010118, -0.00039202, -0.00796315],
                    ],
                    [[5e-9, 5e-9, 5e-9], [5e-9, 5e-9, 5e-9], [5e-9, 5e-9, 5e-9]],
                ),
                _ => unreachable!(),
            };
            assert_eq!(sample["last_iteration"], iteration);
            assert_eq!(sample["last_energy_change_ha"], delta);
            assert_eq!(sample["estimated_accuracy_ha"], accuracy);
            assert_eq!(sample["stop_message"], message);
            assert_eq!(sample["total_moment_mu_b"], total);
            assert_eq!(sample["site_moments_mu_b"], site);
            assert!(sample.get("evidence_errors").is_none(), "{sample}");
            let near = |value: &Value, expected: f64| {
                assert!(
                    (value.as_f64().unwrap() - expected).abs() < 1e-13,
                    "{value} vs {expected}"
                );
            };
            for (j, r) in values.iter().enumerate() {
                for (k, entry) in r.iter().enumerate() {
                    near(&sample["stress_gpa"][j][k], entry * scale);
                    near(
                        &sample["resolution_gpa"][j][k],
                        rounding[j][k] * scale.abs(),
                    );
                }
            }
            near(
                &sample["pressure_gpa"],
                -(values[0][0] + values[1][1] + values[2][2]) * scale / 3.0,
            );
            near(
                &sample["pressure_resolution_gpa"],
                (rounding[0][0] + rounding[1][1] + rounding[2][2]) * scale.abs() / 3.0,
            );
            let dir = evidence.join(sample["output_dir"].as_str().unwrap());
            assert!(dir.join(deck).is_file());
            if code == "abinit" {
                assert_eq!(
                    fs::read(dir.join(native)).unwrap(),
                    fs::read(dir.join("stdout")).unwrap()
                );
            } else {
                assert_eq!(fs::read_to_string(dir.join(native)).unwrap(), "native\n");
            }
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
fn a_calibration_cutoff_applies_only_to_reference_replays_and_must_be_positive_and_finite() {
    let root = fixture("invalid-calibration-cutoff", "", "");
    for (job, cutoff) in [
        ("calibrate", "10"),
        ("reference", "NaN"),
        ("reference", "0"),
    ] {
        let findings = xtask::run(
            &[
                "rivals",
                job,
                "abinit",
                "--cell",
                CELL,
                "--calibration-cutoff-ha",
                cutoff,
            ],
            &root,
            &env(&root),
        );
        assert_eq!(
            findings,
            ["--calibration-cutoff-ha requires a positive finite cutoff and the reference job"],
            "{job} {cutoff}"
        );
    }
}

#[test]
fn a_calibration_replay_on_one_k_point_records_one_abinit_worker() {
    let root = fixture("calibration-workers", "abinit_stress 0", "");
    write(
        &root,
        CELL,
        &INPUT.replace("mesh = [2, 2, 2]", "mesh = [1, 1, 1]"),
    );
    let (findings, row) = replay(&root, "abinit");
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(row["layout"]["ranks"], 1);
    assert_eq!(row["layout"]["threads"], 1);
    assert_eq!(row["threads"], 1);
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
    let coarse = pair["coarse"]["tolvrs"].as_f64().unwrap();
    assert_eq!(pair["tight"]["tolvrs"], coarse / 10.0);
    assert_ne!(pair["coarse"]["deck_sha256"], pair["tight"]["deck_sha256"]);
    for s in [&pair["coarse"], &pair["tight"]] {
        assert_eq!(s["steps"], 1);
        assert_eq!(s["retried"], false);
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
                "tolvrs residual steps energy_ha stress_gpa resolution_gpa moments retried deck_sha256 output_sha256"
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
if awk '/^tolvrs / {exit !($2<5e-13)}' run.abi; then echo 'aborted SCF' >&2; exit 7; fi"#;
    let root = fixture("partial-evidence", shell, "");
    let (findings, row) = replay(&root, "abinit");
    assert!(crate::has(&findings, "aborted SCF"));
    let events = row["refused_pairs"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    let runs = events[0]["samples"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0]["requested_tolvrs"], 1e-12);
    assert_eq!(runs[1]["requested_tolvrs"], 1e-13);
    assert!(runs[1]["total_moment_mu_b"].is_null());
    assert!(runs[1]["site_moments_mu_b"].is_null());
}

#[test]
fn a_failed_high_cutoff_keeps_lower_pairs_without_certifying_or_freezing_them() {
    let shell = r#"p=$(awk '/^ecut / {c=$2} /^tolvrs / {h=$2} END {print (c==20 && h>0 ? log(h) : 0)}' run.abi)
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
        assert_eq!(rung["pair"]["tight"]["tolvrs"], 1e-13);
    }
    assert_eq!(row["refused_pairs"][0]["cutoff_ha"], 20.0);
    assert_eq!(fs::read(tuned).unwrap(), before);
    assert_eq!(
        fs::read_dir(root.join("target/rival-evidence/runs"))
            .unwrap()
            .count(),
        7
    );
}

#[test]
fn a_successful_calibration_writes_its_pairs_only_to_the_tuning_record() {
    let root = fixture("certified-ladder", "abinit_stress 0", "");
    let findings = xtask::run(&["rivals", "calibrate", "abinit"], &root, &env(&root));
    assert!(findings.is_empty(), "{findings:?}");
    let text = fs::read_to_string(root.join("benchmarks/TUNED.toml")).unwrap();
    let tuned: toml::Table = toml::from_str(&text).unwrap();
    assert_eq!(
        tuned["abinit"]["pressure_references"][CELL]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    let sidecars = root.join("target/rival-evidence/calibration/abinit");
    assert!(!sidecars.try_exists().unwrap() || fs::read_dir(sidecars).unwrap().next().is_none());
}

#[test]
fn a_failed_compressed_energy_run_keeps_the_certified_pressure_at_the_original_volume() {
    let shell = "if ! grep -qx '  0.0 5.0 5.0' run.abi; then echo 'compressed energy failed' >&2; exit 7; fi\nabinit_stress 0";
    let root = fixture("compressed-energy-failure", shell, "");
    let findings = xtask::run(&["rivals", "calibrate", "abinit"], &root, &env(&root));
    assert!(
        crate::has(&findings, "compressed energy failed"),
        "{findings:?}"
    );
    let row = record(&root.join("target/rival-evidence/calibration/abinit"));
    assert_eq!(row["refused_pairs"], json!([]));
    assert_eq!(row["high_reference_certified"], true);
    let pairs = row["pressure_references"].as_array().unwrap();
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0]["cutoff_ha"], 20.0);
}

#[test]
fn passing_after_drift_keeps_only_the_runs_in_the_refused_pair() {
    let shell = r#"p=$(awk '/^tolvrs / {print ($2 > 5e-13 ? 1 : 0)}' run.abi)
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
        pairs[0]["samples"][1]["requested_tolvrs"],
        row["pressure_reference"]["coarse"]["tolvrs"]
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
    for (code, pressure, half_unit) in [("qe", -120.288, 0.0005), ("abinit", -91.908, 0.0005)] {
        let root = fixture(
            "partial-pressure",
            "echo '-Cartesian components of stress tensor (GPa)         [Pressure= -9.1908E+01 GPa]' > run.abo",
            "echo '          total   stress  (Ry/bohr**3)                   (kbar)     P=    -1202.88'",
        );
        let (findings, row) = replay(&root, code);
        assert!(crate::has(&findings, "missing full stress tensor"));
        let sample = &row["refused_pairs"][0]["samples"][0];
        assert!((sample["pressure_gpa"].as_f64().unwrap() - pressure).abs() < 1e-13);
        assert!((sample["pressure_resolution_gpa"].as_f64().unwrap() - half_unit).abs() < 1e-15);
        assert!(sample["stress_gpa"].is_null());
        assert!(sample["resolution_gpa"].is_null());
    }
}

#[test]
fn capped_scfs_report_the_last_iteration_and_the_rivals_termination_message() {
    let qe = "echo '     iteration #  8     ecut=    16.00 Ry     beta= 0.70'\necho '     estimated scf accuracy    <       0.00000039 Ry'\necho '     convergence NOT achieved after   8 iterations: stopping'";
    for (code, message) in [
        (
            "abinit",
            "nstep=    8 was not enough SCF cycles to converge;",
        ),
        (
            "qe",
            "convergence NOT achieved after   8 iterations: stopping",
        ),
    ] {
        let root = capped_fixture("capped-reference", qe);
        let (findings, row) = replay(&root, code);
        assert!(crate::has(&findings, message), "{findings:?}");
        let attempts = row["refused_pairs"].as_array().unwrap();
        assert_eq!(attempts.len(), if code == "abinit" { 2 } else { 1 });
        let sample = &attempts.last().unwrap()["samples"][0];
        assert!(row["pressure_reference"].is_null());
        if code == "abinit" {
            assert_eq!(sample["requested_tolvrs"], 1e-12);
            assert!(sample["residual"].is_null());
            assert!(sample.get("evidence_errors").is_none(), "{sample}");
            assert!(crate::has(&findings, "(8 steps;"));
            assert_eq!(sample["total_moment_mu_b"], 1.999150);
        }
        assert_eq!(sample["last_iteration"], 8);
        assert_eq!(sample["last_iteration"], sample["step_cap"]);
        assert_eq!(sample["stop_message"], message);
    }
}

#[test]
fn a_changed_accuracy_line_names_the_field_and_the_printed_line() {
    let root = fixture(
        "changed-estimate",
        "",
        "echo ' estimated scf accuracy    < 1.20 mystery-units'",
    );
    let (findings, row) = replay(&root, "qe");
    let sample = &row["refused_pairs"][0]["samples"][0];
    assert!(sample["estimated_accuracy_ha"].is_null());
    let reason =
        "estimated_accuracy_ha: cannot parse estimated scf accuracy    < 1.20 mystery-units";
    assert!(
        sample["evidence_errors"]
            .as_array()
            .unwrap()
            .contains(&json!(reason))
    );
    assert!(crate::has(&findings, reason));
}

#[test]
fn incidental_convergence_text_is_not_an_abinit_stop_message() {
    let root = fixture(
        "incidental-stop",
        "echo 'At SCF step 8, still iterating'\necho 'the previous calculation converged'",
        "",
    );
    let (_, row) = replay(&root, "abinit");
    assert!(row["refused_pairs"][0]["samples"][0]["stop_message"].is_null());
}

#[test]
fn missing_cold_stdout_is_reported_with_its_path() {
    let root = fixture("missing-output", "rm -f stdout", "");
    let (findings, row) = replay(&root, "abinit");
    let sample = &row["refused_pairs"][0]["samples"][0];
    let path = root
        .join("target/rival-evidence")
        .join(sample["output_dir"].as_str().unwrap())
        .join("stdout");
    assert!(sample["output_sha256"].is_null());
    let error = sample["evidence_errors"][0].as_str().unwrap();
    assert!(error.contains(path.to_str().unwrap()), "{error}");
    assert!(crate::has(&findings, error));
}

#[test]
fn an_unwritable_archive_preserves_the_reference_decision_and_reports_the_missing_files() {
    for (root, certified) in [
        (fixture("pass", "abinit_stress 0", ""), true),
        (capped_fixture("refused", ""), false),
    ] {
        write(&root, "target/rival-evidence", "regular file");
        let (findings, row) = replay(&root, "abinit");
        assert_eq!(findings.is_empty(), certified);
        assert_eq!(row["pressure_reference"].is_object(), certified);
        if !certified {
            for sample in row["refused_pairs"][0]["samples"].as_array().unwrap() {
                assert!(sample["output_dir"].is_null());
                assert!(sample["pressure_gpa"].is_number());
                assert!(
                    sample["evidence_errors"][0]
                        .as_str()
                        .unwrap()
                        .contains("evidence unavailable")
                );
            }
        }
    }
}

#[test]
fn a_capped_silicon_reference_retries_cold_and_certifies_the_decks_it_used() {
    use sha2::{Digest, Sha256};
    let input = include_str!("../../../../benchmarks/11_speed_scaling/input.toml");
    let tuned = format!("{TUNED}\n[abinit.mixing]\ninput = [\"diemac 10.0\", \"diemix 0.3\"]\n");
    let root = rivals_tree("silicon-pressure-retry", input, &tuned, PW, "");
    for (name, output) in [
        ("capped", include_str!("fixtures/si2-170-capped.abo")),
        ("1e-12", include_str!("fixtures/si2-170-1e-12.abo")),
        ("1e-13", include_str!("fixtures/si2-170-1e-13.abo")),
    ] {
        write(&root, &format!("{name}.abo"), output);
    }
    let replay = format!(
        r#"set -eu
root='{}'
test ! -e previous-scf
touch previous-scf
limit=$(awk '/^tolvrs / {{print $2}}' run.abi)
if grep -q '^tolrde ' run.abi; then
    cp run.abi "$root/$limit.retry"
    cp "$root/$limit.abo" run.abo
else
    cp run.abi "$root/$limit.original"
    cp "$root/capped.abo" run.abo
fi
cat run.abo"#,
        root.display()
    );
    super::super::rival::script(&root.join("rivals/abinit/bin/abinit"), &replay);
    let (findings, row) = replay_at(&root, "abinit", "170");
    assert!(findings.is_empty(), "{findings:?}");
    let pair = &row["pressure_reference"];
    let refusals = row["refused_pairs"].as_array().unwrap();
    assert_eq!(refusals.len(), 2);
    for ((side, stop, steps), refusal) in [("coarse", "1e-12", 94), ("tight", "1e-13", 122)]
        .into_iter()
        .zip(refusals)
    {
        let sample = &refusal["samples"][0];
        assert_eq!(sample["last_iteration"], 500);
        let original = fs::read_to_string(root.join(format!("{stop}.original"))).unwrap();
        let saved = root
            .join("target/rival-evidence")
            .join(sample["output_dir"].as_str().unwrap());
        assert_eq!(fs::read_to_string(saved.join("run.abi")).unwrap(), original);
        assert_eq!(
            fs::read_to_string(saved.join("run.abo")).unwrap(),
            include_str!("fixtures/si2-170-capped.abo")
        );
        let retry = fs::read_to_string(root.join(format!("{stop}.retry"))).unwrap();
        assert_eq!(
            retry,
            format!("{original}tolrde 0.001\nnline 8\nnnsclo 2\n"),
            "When adjusting mixing does not resolve the stall, the ABINIT Ground-state FAQ advises \
             “set tolrde to 0.001”, increase nline to “6 or 8 instead of the default 4”, and increase \
             nnsclo to “2 instead of the default”. \
             https://docs.abinit.org/faq/ground_state/#the-scf-cycle-does-not-converge"
        );
        assert_eq!(pair[side]["steps"], steps);
        assert_eq!(
            pair[side]["deck_sha256"],
            crate::harness::hex(&Sha256::digest(retry.as_bytes()))
        );
    }
    assert!((pair["pressure_change_gpa"].as_f64().unwrap() - 3.53052e-7).abs() < 1e-12);
    assert!((pair["budget_gpa"].as_f64().unwrap() - 0.0025).abs() < f64::EPSILON);
}

#[test]
fn a_failed_tight_retry_keeps_its_coarse_partner_and_the_first_cap() {
    let abinit = r#"if grep -qx 'tolvrs 1e-12' run.abi; then abinit_stress 0
elif grep -q '^tolrde ' run.abi; then echo 'retry failed' >&2; exit 3
else echo ' nstep=   37 was not enough SCF cycles to converge;'
fi"#;
    let root = fixture("tight-retry-failed", abinit, "");
    let (findings, row) = replay(&root, "abinit");
    assert!(crate::has(&findings, "retry failed"), "{findings:?}");
    assert!(row["pressure_reference"].is_null());
    let events = row["refused_pairs"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    let first = events[0]["samples"].as_array().unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0]["requested_tolvrs"], 1e-13);
    let final_pair = events[1]["samples"].as_array().unwrap();
    assert_eq!(final_pair.len(), 2);
    assert_eq!(final_pair[0]["requested_tolvrs"], 1e-12);
    assert_eq!(final_pair[1]["requested_tolvrs"], 1e-13);
    assert_ne!(first[0]["output_dir"], final_pair[1]["output_dir"]);
}
