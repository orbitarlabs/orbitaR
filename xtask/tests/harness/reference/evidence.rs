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

const ABINIT_OUTPUT: &str = r#"h=$(sed -n 's/^tolvrs //p' run.abi)
if awk -v h="$h" 'BEGIN {exit !(h>5e-13)}'; then
cat <<'OUT'
 ETOT 16  -15.582285883357     2.34E-10 4.58E-13 2.38E-11 1.999
 At SCF step   31       nres2   =  6.14E-13 < tolvrs=  1.00E-12 =>converged.
 Integrated electronic and magnetization densities in atomic spheres:
 ---------------------------------------------------------------------
 Radius=ratsph(iatom), smearing ratsm=  0.0000. Diff(up-dn)=approximate z local magnetic moment.
 Atom    Radius    up_density   dn_density  Total(up+dn)  Diff(up-dn)
    1   1.41465     2.819694     1.402296      4.221990     1.417397
 ---------------------------------------------------------------------
 Total magnetization (exact up - dn):                       1.999162
 Cartesian components of stress tensor (hartree/bohr^3)
  sigma(1 1)=  3.06773121E-03  sigma(3 2)=  5.23574570E-05
  sigma(2 2)=  3.17660644E-03  sigma(3 1)= -9.49328064E-06
  sigma(3 3)=  3.12731994E-03  sigma(2 1)= -3.90071607E-05
OUT
else
cat <<'OUT'
 ETOT 18  -15.568285589064    -7.21E-11 1.04E-14 4.10E-13 1.999
 At SCF step   18, etot is converged :
 Integrated electronic and magnetization densities in atomic spheres:
 ---------------------------------------------------------------------
 Radius=ratsph(iatom), smearing ratsm=  0.0000. Diff(up-dn)=approximate z local magnetic moment.
 Atom    Radius    up_density   dn_density  Total(up+dn)  Diff(up-dn)
    1   1.41465     2.810026     1.402295      4.212321     1.407731
 ---------------------------------------------------------------------
 Total magnetization (exact up - dn):                       1.999133
 Cartesian components of stress tensor (hartree/bohr^3)
  sigma(1 1)=  3.16525008E-03  sigma(3 2)=  5.82064814E-05
  sigma(2 2)=  3.17471573E-03  sigma(3 1)= -8.97269628E-06
  sigma(3 3)=  3.11797202E-03  sigma(2 1)= -2.96874168E-05
OUT
fi
echo native > run.abo
echo diagnostic >&2"#;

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
fn a_refused_decade_keeps_each_rivals_printed_values_and_cold_files_in_its_finding_and_record() {
    for (code, scale, native, deck) in [
        ("abinit", 29421.015697, "run.abo", "run.abi"),
        ("qe", -29421.015697 / 2.0, "pw.out", "pw.in"),
    ] {
        let root = fixture("refusal-evidence", ABINIT_OUTPUT, QE_OUTPUT);
        let (findings, row) = replay(&root, code);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert!(findings[0].contains(&row["refused_pairs"].to_string()));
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
            if code == "abinit" {
                assert_eq!(sample["requested_tolvrs"], [1e-12, 1e-13][i]);
                assert_eq!(sample["residual"], [json!(6.14e-13), Value::Null][i]);
            } else {
                assert_eq!(sample["requested_stop_ha"], [1e-9, 1e-10][i]);
            }
            assert_eq!(sample["step_cap"], 37);
            let (iteration, delta, accuracy, message, total, site, values, rounding) = match (
                code, i,
            ) {
                ("abinit", 0) => (
                    16,
                    json!(2.34e-10),
                    Value::Null,
                    "At SCF step   31       nres2   =  6.14E-13 < tolvrs=  1.00E-12 =>converged.",
                    1.999162,
                    1.417397,
                    [
                        [0.00306773121, -3.90071607e-5, -9.49328064e-6],
                        [-3.90071607e-5, 0.00317660644, 5.2357457e-5],
                        [-9.49328064e-6, 5.2357457e-5, 0.00312731994],
                    ],
                    [
                        [5e-12, 5e-14, 5e-15],
                        [5e-14, 5e-12, 5e-14],
                        [5e-15, 5e-14, 5e-12],
                    ],
                ),
                ("abinit", 1) => (
                    18,
                    json!(-7.21e-11),
                    Value::Null,
                    "At SCF step   18, etot is converged :",
                    1.999133,
                    1.407731,
                    [
                        [0.00316525008, -2.96874168e-5, -8.97269628e-6],
                        [-2.96874168e-5, 0.00317471573, 5.82064814e-5],
                        [-8.97269628e-6, 5.82064814e-5, 0.00311797202],
                    ],
                    [
                        [5e-12, 5e-14, 5e-15],
                        [5e-14, 5e-12, 5e-14],
                        [5e-15, 5e-14, 5e-12],
                    ],
                ),
                ("qe", 0) => (
                    10,
                    Value::Null,
                    json!(3e-09),
                    "convergence has been achieved in  10 iterations",
                    2.0,
                    1.9359,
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
                    1.9405,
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
            assert_eq!(sample["site_moments_mu_b"], json!([site]));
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
                "tolvrs residual steps energy_ha stress_gpa resolution_gpa moments deck_sha256 output_sha256"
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
    let abinit = "echo ' ETOT  8  -15.582285360868    -1.49E-06 4.81E-08 9.36E-06 1.999'\necho '  nstep=    8 was not enough SCF cycles to converge;'";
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
        let root = fixture("capped-reference", abinit, qe);
        write(
            &root,
            CELL,
            &INPUT.replace("[scf]", "[scf]\nmax_iterations = 8"),
        );
        let (findings, row) = replay(&root, code);
        assert!(crate::has(&findings, message), "{findings:?}");
        let sample = &row["refused_pairs"][0]["samples"][0];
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
    for (name, output, certified) in [
        ("pass", "abinit_stress 0", true),
        ("refused", ABINIT_OUTPUT, false),
    ] {
        let root = fixture(name, output, "");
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
