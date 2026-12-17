use super::rivals;
use crate::harness::rival::{ABINIT, INPUT, PW, RIVALS, TUNED, rivals_tree};
use crate::{Tree, has};
use xtask::Env;

const V1_PW: &str = "v1() { grep -qx '  0.0 5.0 5.0' pw.in; }";
const V1_ABINIT: &str = "v1() { grep -qx '  0.0 5.0 5.0' run.abi; }";

#[test]
fn calibrate_freezes_the_lowest_cutoff_from_which_every_higher_rung_meets_the_target() {
    let pw = format!(
        "{V1_PW}\nif v1; then grep -q 'tstress = .true.' pw.in || exit 9; else grep -q 'tstress = .false.' pw.in || exit 8; fi\n\
         c=$(sed -n 's/^  ecutwfc = //p' pw.in)\n\
         p=10; case $c in 20.0) v1 && e=-3.9;; 30.0) p=12;; esac\n{PW}\nqe_stress $p"
    );
    let abinit = format!(
        "{V1_ABINIT}\nif grep -q '^tolvrs ' run.abi; then v1 && grep -q 'optstress 1' run.abi || exit 9; else grep -q '^toldfe ' run.abi && grep -q 'optstress 0' run.abi || exit 8; fi\n\
         case $(sed -n 's/^ecut //p' run.abi) in 6.0) v1 && e=-1.9;; 8.0) exit 1;; esac\n{ABINIT}\n\
         abinit_stress 1"
    );
    let rivals_toml = RIVALS.replace("converged_ha = 30.0", "converged_ha = 25.0");
    let two = INPUT.replace("[\"Si\"]", "[\"Si\", \"Si\"]").replace(
        "[[0.0, 0.0, 0.25]]",
        "[[0.0, 0.0, 0.0], [0.25, 0.25, 0.25]]",
    );
    let root = rivals_tree("tune-calibrate", &two, "", &pw, &abinit);
    std::fs::remove_file(root.join("benchmarks/TUNED.toml")).unwrap();
    crate::write(&root, "benchmarks/RIVALS.toml", &rivals_toml);
    let (findings, tuned) = rivals(&root, "calibrate");
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(
        tuned["qe"]["cutoff_ha"]["Si"].as_float(),
        Some(17.5),
        "{tuned}"
    );
    assert_eq!(
        tuned["abinit"]["cutoff_ha"]["Si"].as_float(),
        Some(10.0),
        "{tuned}"
    );
    let crashed = &tuned["abinit"]["calibration"]["benchmarks/1_a/input.toml"][1];
    let crashed: Vec<f64> = crashed
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_float().unwrap())
        .collect();
    assert!(
        crashed[0] == 8.0 && crashed[1].is_nan() && crashed[2].is_nan(),
        "{tuned}"
    );
    let rows = tuned["qe"]["calibration"]["benchmarks/1_a/input.toml"]
        .as_array()
        .unwrap();
    let row = |i: usize| -> Vec<f64> {
        rows[i]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_float().unwrap())
            .collect()
    };
    assert_eq!(rows.len(), 5);
    assert_eq!(row(0)[0], 10.0, "{tuned}");
    assert!(
        (row(0)[1] - 0.025).abs() < 1e-12 && row(0)[2] == 0.0,
        "{tuned}"
    );
    assert!(
        row(2)[1] == 0.0 && (row(2)[2] - 0.2).abs() < 1e-12,
        "{tuned}"
    );
}

#[test]
fn abinits_pressure_alone_can_hold_its_cutoff_up() {
    let abinit = format!(
        "p=1.0; case $(sed -n 's/^ecut //p' run.abi) in 6.0|8.0) p=1.5;; esac\n{ABINIT}\n\
         abinit_stress $p"
    );
    let root = rivals_tree("tune-abinit-pressure", INPUT, TUNED, PW, &abinit);
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let findings = xtask::run(&["rivals", "calibrate", "abinit"], &root, &env);
    assert!(findings.is_empty(), "{findings:?}");
    let text = std::fs::read_to_string(root.join("benchmarks/TUNED.toml")).unwrap();
    let tuned: toml::Table = text.parse().unwrap();
    assert_eq!(
        tuned["abinit"]["cutoff_ha"]["Si"].as_float(),
        Some(10.0),
        "{tuned}"
    );
}

fn pw_from(rule: &str) -> String {
    format!(
        "{V1_PW}\nc=$(sed -n 's/^  ecutwfc = //p' pw.in); c=${{c%.*}}\n{rule}\n[ \"$c\" -lt \"$low\" ] && v1 && e=-3.9\n{PW}\n\
         qe_stress 1"
    )
}

fn calibrate_qe(root: &Tree) -> (Vec<String>, toml::Table) {
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let findings = xtask::run(&["rivals", "calibrate", "qe"], root, &env);
    let text = std::fs::read_to_string(root.join("benchmarks/TUNED.toml")).unwrap();
    (findings, text.parse().unwrap())
}

#[test]
fn an_element_takes_the_least_frozen_cutoff_of_the_cells_that_hold_it() {
    let pw = pw_from("low=25; grep -q '^  Al ' pw.in && low=35");
    let root = rivals_tree("tune-least", INPUT, TUNED, &pw, ABINIT);
    let alsi = INPUT.replace("[\"Si\"]", "[\"Al\", \"Si\"]").replace(
        "[[0.0, 0.0, 0.25]]",
        "[[0.0, 0.0, 0.0], [0.25, 0.25, 0.25]]",
    );
    crate::write(&root, "benchmarks/1_a/inputs/alsi.toml", &alsi);
    crate::write(
        &root,
        "benchmarks/RIVALS.toml",
        &RIVALS.replace(
            "calibration_cells = [\"benchmarks/1_a/input.toml\"]",
            "calibration_cells = [\"benchmarks/1_a/inputs/alsi.toml\", \"benchmarks/1_a/input.toml\"]",
        ),
    );
    let (findings, tuned) = calibrate_qe(&root);
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(
        tuned["qe"]["cutoff_ha"]["Si"].as_float(),
        Some(12.5),
        "{tuned}"
    );
    assert_eq!(
        tuned["qe"]["cutoff_ha"]["Al"].as_float(),
        Some(17.5),
        "{tuned}"
    );
    let set: Vec<&str> = (tuned["tuning_set"].as_array().unwrap().iter())
        .map(|c| c.as_str().unwrap())
        .collect();
    assert_eq!(
        set,
        [
            "benchmarks/1_a/input.toml",
            "benchmarks/1_a/inputs/alsi.toml"
        ],
        "{tuned}"
    );
}

#[test]
fn a_cell_that_fails_hides_no_cell_after_it_and_the_cells_that_froze_are_written() {
    let pw = pw_from("low=25; grep -q '^  Al ' pw.in && low=60");
    let root = rivals_tree("tune-each-cell", INPUT, TUNED, &pw, ABINIT);
    let alsi = INPUT.replace("[\"Si\"]", "[\"Al\", \"Si\"]").replace(
        "[[0.0, 0.0, 0.25]]",
        "[[0.0, 0.0, 0.0], [0.25, 0.25, 0.25]]",
    );
    crate::write(&root, "benchmarks/1_a/inputs/alsi.toml", &alsi);
    crate::write(
        &root,
        "benchmarks/RIVALS.toml",
        &RIVALS.replace(
            "calibration_cells = [\"benchmarks/1_a/input.toml\"]",
            "calibration_cells = [\"benchmarks/1_a/inputs/alsi.toml\", \"benchmarks/1_a/input.toml\"]",
        ),
    );
    let (findings, tuned) = calibrate_qe(&root);
    assert_eq!(
        findings,
        [
            "rivals: qe: benchmarks/1_a/inputs/alsi.toml: no rung of the ladder meets the target with a rung above it that meets it too"
        ],
        "{tuned}"
    );
    let cutoffs = tuned["qe"]["cutoff_ha"].as_table().unwrap();
    assert_eq!(cutoffs.len(), 1, "{tuned}");
    assert_eq!(cutoffs["Si"].as_float(), Some(12.5), "{tuned}");
    assert_eq!(
        tuned["qe"]["calibration"].as_table().unwrap().len(),
        2,
        "{tuned}"
    );
}

#[test]
fn a_cell_that_its_elements_cannot_give_its_own_cutoff_back_fails_the_calibration() {
    let pw = pw_from("low=25; grep -q '^  nat = 2' pw.in && low=35");
    let root = rivals_tree("tune-least-fails", INPUT, TUNED, &pw, ABINIT);
    let two = INPUT.replace("[\"Si\"]", "[\"Si\", \"Si\"]").replace(
        "[[0.0, 0.0, 0.25]]",
        "[[0.0, 0.0, 0.0], [0.25, 0.25, 0.25]]",
    );
    crate::write(&root, "benchmarks/1_a/inputs/si2.toml", &two);
    crate::write(
        &root,
        "benchmarks/RIVALS.toml",
        &RIVALS.replace(
            "calibration_cells = [\"benchmarks/1_a/input.toml\"]",
            "calibration_cells = [\"benchmarks/1_a/input.toml\", \"benchmarks/1_a/inputs/si2.toml\"]",
        ),
    );
    let (findings, tuned) = calibrate_qe(&root);
    assert!(
        has(
            &findings,
            "rivals: qe: benchmarks/1_a/inputs/si2.toml froze at 17.5 Ha, but its elements give it back 12.5 Ha"
        ),
        "{findings:?}"
    );
    assert_eq!(
        tuned,
        toml::from_str::<toml::Table>(&crate::harness::rival::with_layout_policies(&root, TUNED))
            .unwrap(),
        "TUNED.toml stays as it was"
    );
}

#[test]
fn calibration_runs_take_every_core_one_thread_per_rank() {
    let log = std::env::temp_dir().join(format!("xtask-tune-cores-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&log);
    std::fs::create_dir_all(&log).unwrap();
    let pw = format!("{PW}\nqe_stress 1");
    let abinit = format!("{ABINIT}\nabinit_stress 1");
    let root = rivals_tree("tune-cores", INPUT, TUNED, &pw, &abinit);
    for code in ["qe", "abinit"] {
        crate::harness::rival::script(
            &root.join(format!("rivals/{code}/bin/mpiexec")),
            &format!(
                "echo \"$OMP_NUM_THREADS $*\" >> '{}/{code}'\nwhile [ \"$1\" != -n ]; do shift; done\nshift 2\nexec \"$@\"",
                log.display()
            ),
        );
    }
    let (findings, _) = rivals(&root, "calibrate");
    let seen = |code: &str| std::fs::read_to_string(log.join(code)).unwrap_or_default();
    let (qe, abinit) = (seen("qe"), seen("abinit"));
    let _ = std::fs::remove_dir_all(&log);
    assert!(findings.is_empty(), "{findings:?}");
    let cores = std::thread::available_parallelism().unwrap().get();
    let pools = (1..=cores)
        .filter(|&n| cores.is_multiple_of(n) && 8_usize.is_multiple_of(n))
        .max()
        .unwrap();
    let nk = format!(" -nk {pools}");
    let qe_ok = |l: &str| {
        l.starts_with(&format!("1 --bind-to none -n {cores} "))
            && l.ends_with(&format!("/pw.x{nk} -in pw.in"))
    };
    assert!(
        !qe.is_empty() && qe.lines().all(qe_ok),
        "{cores} cores: {qe}"
    );
    let abinit_ok =
        |l: &str| l.starts_with(&format!("1 -n {} ", cores.min(8))) && l.contains("/abinit");
    assert!(
        !abinit.is_empty() && abinit.lines().all(abinit_ok),
        "{cores} cores: {abinit}"
    );
}

#[test]
fn a_spin_cell_spreads_each_k_point_and_spin_over_its_own_rank() {
    let log = std::env::temp_dir().join(format!("xtask-tune-spin-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let abinit = format!("m=1.0\n{ABINIT}\nabinit_stress 1\n{ABINIT_MOMENT}");
    let spin =
        INPUT.replace("mesh = [2, 2, 2]", "mesh = [1, 1, 1]") + "\n[spin]\nmoments = [1.0]\n";
    let pw = format!("{PW}\nqe_stress 1");
    let root = rivals_tree("tune-spin", &spin, TUNED, &pw, &abinit);
    for code in ["qe", "abinit"] {
        crate::harness::rival::script(
            &root.join(format!("rivals/{code}/bin/mpiexec")),
            &format!(
                "echo \"$*\" >> '{}'\nwhile [ \"$1\" != -n ]; do shift; done\nshift 2\nexec \"$@\"",
                log.display()
            ),
        );
    }
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let findings = xtask::run(&["rivals", "calibrate", "abinit"], &root, &env);
    let seen = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    assert!(findings.is_empty(), "{findings:?}");
    assert!(
        !seen.is_empty() && seen.lines().all(|l| l.starts_with("-n 2 ")),
        "{seen}"
    );
}

#[test]
fn a_qe_pool_count_divides_the_k_points_as_well_as_the_cores() {
    let log = std::env::temp_dir().join(format!("xtask-tune-odd-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let odd = INPUT
        .replace("mesh = [2, 2, 2]", "mesh = [3, 1, 1]")
        .replace("shift = [0.5, 0.5, 0.5]\n", "");
    let pw = format!("{PW}\nqe_stress 1");
    let abinit = format!("{ABINIT}\nabinit_stress 1");
    let root = rivals_tree("tune-odd", &odd, TUNED, &pw, &abinit);
    for code in ["qe", "abinit"] {
        crate::harness::rival::script(
            &root.join(format!("rivals/{code}/bin/mpiexec")),
            &format!(
                "echo \"$*\" >> '{}'\nwhile [ \"$1\" != -n ]; do shift; done\nshift 2\nexec \"$@\"",
                log.display()
            ),
        );
    }
    let (findings, _) = rivals(&root, "calibrate");
    let seen = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_file(&log);
    assert!(findings.is_empty(), "{findings:?}");
    let cores = std::thread::available_parallelism().unwrap().get();
    let pools = if cores.is_multiple_of(3) { 3 } else { 1 };
    let (qe, abinit): (Vec<&str>, Vec<&str>) = seen.lines().partition(|l| l.contains("/pw.x"));
    let nk = format!("/pw.x -nk {pools} -in pw.in");
    assert!(
        !qe.is_empty() && qe.iter().all(|l| l.ends_with(&nk)),
        "{cores} cores: {seen}"
    );
    let ranks = format!("-n {} ", cores.min(3));
    assert!(
        !abinit.is_empty() && abinit.iter().all(|l| l.starts_with(&ranks)),
        "{cores} cores: {seen}"
    );
}

#[test]
fn a_calibration_run_whose_lines_disagree_with_its_clock_still_calibrates() {
    let burst = "sleep 0.25\necho ' ABINIT 10.0.3'\necho ' ETOT  1  -2.0    -2.000E+00 1.0E-04 1.0E+00'\n\
        echo ' Proc.   0 individual time (sec): cpu=          0.25  wall=          0.25'\nabinit_stress 1";
    let root = rivals_tree("tune-burst", INPUT, TUNED, PW, burst);
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let findings = xtask::run(&["rivals", "calibrate", "abinit"], &root, &env);
    assert!(findings.is_empty(), "{findings:?}");
    let tuned: toml::Table = std::fs::read_to_string(root.join("benchmarks/TUNED.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        tuned["abinit"]["cutoff_ha"]["Si"].as_float(),
        Some(6.0),
        "{tuned}"
    );
}

#[test]
fn calibrate_names_a_cell_that_no_rung_brings_to_the_target() {
    let pw = format!(
        "{V1_PW}\nc=$(sed -n 's/^  ecutwfc = //p' pw.in)\ncase $c in 50.0|40.0) ;; *) v1 && e=-3.9;; esac\n{PW}\nqe_stress 1"
    );
    let crash = "echo 'Error in pawpsp_17in' >&2\nexit 1";
    let root = rivals_tree("tune-never", INPUT, "", &pw, crash);
    crate::write(
        &root,
        "benchmarks/RIVALS.toml",
        &RIVALS.replace("converged_ha = 30.0", "converged_ha = 25.0"),
    );
    let (findings, tuned) = rivals(&root, "calibrate");
    assert!(tuned.is_empty(), "{tuned}");
    assert!(
        has(
            &findings,
            "rivals: qe: benchmarks/1_a/input.toml: no rung of the ladder meets the target with a rung above it that meets it too"
        ),
        "{findings:?}"
    );
    assert!(
        has(
            &findings,
            "rivals: abinit: engine exited with exit status: 1: Error in pawpsp_17in"
        ),
        "{findings:?}"
    );
}

fn qe_rows(tuned: &toml::Table) -> Vec<Vec<f64>> {
    (tuned["qe"]["calibration"]["benchmarks/1_a/input.toml"]
        .as_array()
        .unwrap()
        .iter())
    .map(|r| {
        (r.as_array().unwrap().iter())
            .map(|x| x.as_float().unwrap())
            .collect()
    })
    .collect()
}

fn qe_only(name: &str, body: &str) -> (Vec<String>, toml::Table) {
    let pw = format!(
        "{V1_PW}\nc=$(sed -n 's/^  ecutwfc = //p' pw.in); c=${{c%.*}}\np=10\n{body}\n{PW}\n\
         qe_stress $p"
    );
    let root = rivals_tree(name, INPUT, TUNED, &pw, ABINIT);
    calibrate_qe(&root)
}

#[test]
fn an_absolute_error_that_cancels_in_the_energy_difference_freezes_lower_than_the_absolute_rule() {
    let (findings, tuned) = qe_only("tune-difference-meets", "[ \"$c\" -lt 35 ] && e=-3.9");
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(
        tuned["qe"]["cutoff_ha"]["Si"].as_float(),
        Some(10.0),
        "{tuned}"
    );
    let first = &qe_rows(&tuned)[0];
    assert!(
        first[1] == 0.0 && (first[3] - 0.05).abs() < 1e-12,
        "{tuned}"
    );
}

#[test]
fn an_energy_difference_error_holds_the_cutoff_up_though_the_absolute_energy_meets() {
    let (findings, tuned) = qe_only(
        "tune-difference-fails",
        "[ \"$c\" -lt 35 ] && ! v1 && e=-3.9",
    );
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(
        tuned["qe"]["cutoff_ha"]["Si"].as_float(),
        Some(17.5),
        "{tuned}"
    );
    let first = &qe_rows(&tuned)[0];
    assert!(
        (first[1] - 0.05).abs() < 1e-12 && first[3] == 0.0,
        "{tuned}"
    );
}

#[test]
fn a_failed_compressed_run_fails_its_rung_with_nan_in_the_energy_difference_alone() {
    let (findings, tuned) = qe_only("tune-v2-crash", "[ \"$c\" = 30 ] && ! v1 && exit 1");
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(
        tuned["qe"]["cutoff_ha"]["Si"].as_float(),
        Some(17.5),
        "{tuned}"
    );
    let row = &qe_rows(&tuned)[2];
    assert!(
        row[0] == 15.0 && row[1].is_nan() && row[2] == 0.0 && row[3] == 0.0,
        "{tuned}"
    );
}

#[test]
fn a_row_holds_the_cutoff_the_three_errors_and_the_pressure_itself() {
    let pw = format!(
        "{V1_PW}\nc=$(sed -n 's/^  ecutwfc = //p' pw.in); c=${{c%.*}}\np=10\n\
         if v1; then e=-4.0; [ \"$c\" = 20 ] && {{ e=-3.9; p=12; }}; else e=-4.02; [ \"$c\" = 20 ] && e=-3.95; fi\n\
         {PW}\nqe_stress $p"
    );
    let two = INPUT.replace("[\"Si\"]", "[\"Si\", \"Si\"]").replace(
        "[[0.0, 0.0, 0.25]]",
        "[[0.0, 0.0, 0.0], [0.25, 0.25, 0.25]]",
    );
    let root = rivals_tree("tune-row", &two, TUNED, &pw, ABINIT);
    let (findings, tuned) = calibrate_qe(&root);
    assert!(findings.is_empty(), "{findings:?}");
    let row = &qe_rows(&tuned)[0];
    let want = [10.0, 0.0075, 0.2, 0.025, 1.2];
    assert_eq!(row.len(), want.len(), "{row:?}");
    for (got, want) in row.iter().zip(want) {
        assert!((got - want).abs() < 1e-12, "{row:?}");
    }
    assert_eq!(
        tuned["qe"]["volume_scale"].as_float(),
        Some(0.94),
        "{tuned}"
    );
}

#[test]
fn the_compressed_cell_holds_the_volume_scale_and_the_same_fractional_positions() {
    let log = std::env::temp_dir().join(format!("xtask-tune-v2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&log);
    std::fs::create_dir_all(&log).unwrap();
    let pw = format!(
        "{V1_PW}\nif v1; then cp pw.in '{0}/v1.in'; else cp pw.in '{0}/v2.in'; fi\n{PW}\nqe_stress 1",
        log.display()
    );
    let root = rivals_tree("tune-v2-cell", INPUT, TUNED, &pw, ABINIT);
    let (findings, _) = calibrate_qe(&root);
    assert!(findings.is_empty(), "{findings:?}");
    let read = |name: &str| std::fs::read_to_string(log.join(name)).unwrap();
    let (v1, v2) = (read("v1.in"), read("v2.in"));
    let _ = std::fs::remove_dir_all(&log);
    let block = |text: &str, head: &str| -> Vec<String> {
        (text.lines().skip_while(|l| !l.starts_with(head)).skip(1))
            .take_while(|l| l.starts_with("  "))
            .map(str::to_owned)
            .collect()
    };
    let det = |text: &str| {
        let m: Vec<Vec<f64>> = (block(text, "CELL_PARAMETERS").iter())
            .map(|l| l.split_whitespace().map(|x| x.parse().unwrap()).collect())
            .collect();
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    assert!((det(&v2) / det(&v1) - 0.94).abs() < 1e-15, "{v1}\n{v2}");
    assert_eq!(
        block(&v1, "ATOMIC_POSITIONS"),
        block(&v2, "ATOMIC_POSITIONS")
    );
    assert_eq!(block(&v1, "K_POINTS"), block(&v2, "K_POINTS"));
}

#[test]
fn a_tuned_file_of_another_rule_or_volume_scale_is_refused_by_name() {
    let three = TUNED.replace(
        "[[10.0, 1e-6, 0.0, 2e-6, 0.0], [13.0, 1e-6, 0.0, 2e-6, 0.0]]",
        "[[10.0, 1e-6, 0.0], [13.0, 1e-6, 0.0]]",
    );
    let root = rivals_tree("tune-three-columns", INPUT, &three, PW, ABINIT);
    let (findings, _) = rivals(&root, "calibrate");
    assert!(
        has(&findings, "a calibration row of 3 columns, not 5") && has(&findings, "recalibrate"),
        "{findings:?}"
    );
    for (scale, said) in [("volume_scale = 0.9\n", "Some(0.9)"), ("", "None")] {
        let other = TUNED.replace("volume_scale = 0.94\n", scale);
        let root = rivals_tree("tune-other-scale", INPUT, &other, PW, ABINIT);
        let (findings, _) = rivals(&root, "calibrate");
        assert!(
            has(
                &findings,
                &format!(
                    "the abinit calibration ran at volume_scale {said}, but benchmarks/RIVALS.toml asks for 0.94; recalibrate"
                )
            ),
            "{findings:?}"
        );
    }
    let root = rivals_tree("tune-old-key", INPUT, TUNED, PW, ABINIT);
    crate::write(
        &root,
        "benchmarks/RIVALS.toml",
        &RIVALS.replace("energy_difference_ha_per_atom", "energy_ha_per_atom"),
    );
    let (findings, _) = rivals(&root, "calibrate");
    assert!(
        has(&findings, "unknown field `energy_ha_per_atom`"),
        "{findings:?}"
    );
}

fn alsi_tree(name: &str, tuned: &str, abinit: &str) -> Tree {
    let root = rivals_tree(name, INPUT, tuned, PW, abinit);
    let alsi = INPUT.replace("[\"Si\"]", "[\"Al\", \"Si\"]").replace(
        "[[0.0, 0.0, 0.25]]",
        "[[0.0, 0.0, 0.0], [0.25, 0.25, 0.25]]",
    );
    crate::write(&root, "benchmarks/1_a/inputs/alsi.toml", &alsi);
    crate::write(
        &root,
        "benchmarks/RIVALS.toml",
        &RIVALS.replace(
            "calibration_cells = [\"benchmarks/1_a/input.toml\"]",
            "calibration_cells = [\"benchmarks/1_a/input.toml\", \"benchmarks/1_a/inputs/alsi.toml\"]",
        ),
    );
    root
}

fn calibrate_abinit(root: &Tree, cells: &[&str]) -> (Vec<String>, toml::Table) {
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let mut args = vec!["rivals", "calibrate", "abinit"];
    for cell in cells {
        args.extend(["--cell", cell]);
    }
    let findings = xtask::run(&args, root, &env);
    let text = std::fs::read_to_string(root.join("benchmarks/TUNED.toml")).unwrap();
    (findings, text.parse().unwrap())
}

const PRESSURE: &str = "abinit_stress 1";

#[test]
fn calibrate_with_cell_runs_that_cell_alone_and_keeps_the_rows_of_the_others() {
    let abinit = format!(
        "{V1_ABINIT}\ngrep -q '^natom 2' run.abi || exit 5\n\
         case $(sed -n 's/^ecut //p' run.abi) in 6.0|8.0) v1 && e=-2.1;; esac\n{ABINIT}\n{PRESSURE}"
    );
    let kept = "[[6.0, 1.0, 0.0, 1.0, 1.0], [8.0, 0.0, 0.0, 0.0, 1.0], [10.0, 0.0, 0.0, 0.0, 1.0], [12.0, 0.0, 0.0, 0.0, 1.0]]";
    let tuned = TUNED.replace(
        "[[10.0, 1e-6, 0.0, 2e-6, 0.0], [13.0, 1e-6, 0.0, 2e-6, 0.0]]",
        kept,
    );
    let root = alsi_tree("tune-one-cell", &tuned, &abinit);
    let (findings, tuned) = calibrate_abinit(&root, &["benchmarks/1_a/inputs/alsi.toml"]);
    assert!(findings.is_empty(), "{findings:?}");
    let cutoff = |e: &str| tuned["abinit"]["cutoff_ha"][e].as_float();
    assert_eq!(
        (cutoff("Si"), cutoff("Al")),
        (Some(8.0), Some(10.0)),
        "{tuned}"
    );
    let calibration = &tuned["abinit"]["calibration"];
    assert_eq!(
        calibration["benchmarks/1_a/input.toml"],
        toml::from_str::<toml::Table>(&format!("r = {kept}")).unwrap()["r"],
        "{tuned}"
    );
    assert_eq!(
        calibration["benchmarks/1_a/inputs/alsi.toml"]
            .as_array()
            .unwrap()
            .len(),
        4,
        "{tuned}"
    );
}

#[test]
fn calibrate_with_cell_keeps_no_rows_of_another_ladder_or_of_a_cell_never_calibrated() {
    let abinit = format!("{ABINIT}\n{PRESSURE}");
    for (only, finding) in [
        (
            "benchmarks/1_a/inputs/alsi.toml",
            "rivals: abinit: benchmarks/1_a/input.toml: its benchmarks/TUNED.toml rows hold rungs [10.0, 13.0], not today's ladder; calibrate it",
        ),
        (
            "benchmarks/1_a/input.toml",
            "rivals: abinit: benchmarks/1_a/inputs/alsi.toml: benchmarks/TUNED.toml holds no rows of it; calibrate it",
        ),
    ] {
        let root = alsi_tree("tune-one-cell-stale", TUNED, &abinit);
        let (findings, _) = calibrate_abinit(&root, &[only]);
        assert_eq!(findings, [finding], "{only}");
        let after = std::fs::read_to_string(root.join("benchmarks/TUNED.toml")).unwrap();
        assert_eq!(
            after,
            crate::harness::rival::with_layout_policies(&root, TUNED),
            "{only}"
        );
    }
}

#[test]
fn cell_scopes_calibrate_alone_and_names_only_calibration_cells() {
    let root = rivals_tree("tune-cell-refused", INPUT, TUNED, PW, ABINIT);
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let cell = "benchmarks/1_a/input.toml";
    for job in ["mixing", "layout", "stop"] {
        let f = xtask::run(&["rivals", job, "--cell", cell], &root, &env);
        assert!(
            has(&f, "rivals: --cell scopes calibrate or reference"),
            "{job}: {f:?}"
        );
    }
    let f = xtask::run(
        &["rivals", "calibrate", "--cell", "benchmarks/1_a/none.toml"],
        &root,
        &env,
    );
    assert!(
        has(
            &f,
            "rivals: --cell benchmarks/1_a/none.toml: not one of benchmarks/RIVALS.toml's calibration_cells"
        ),
        "{f:?}"
    );
}

const ABINIT_MOMENT: &str = "echo ' Integrated electronic and magnetization densities in atomic spheres:'\n\
     echo ' ---------------------------------------------------------------------'\n\
     echo ' Radius=ratsph(iatom), smearing ratsm=  0.0000. Diff(up-dn)=approximate z local magnetic moment.'\n\
     echo ' Atom    Radius    up_density   dn_density  Total(up+dn)  Diff(up-dn)'\n\
     echo \"    1   2.11532     2.500000     1.500000      4.000000     $m\"\n\
     echo ' ---------------------------------------------------------------------'";
const PW_MOMENT: &str = "echo '     Magnetic moment per site  (integrated on atomic sphere of radius R)'\n\
     echo \"     atom   1 (R=0.413)  charge=  4.0000  magn=  $m\"\n\
     echo ''";

fn spin_si() -> String {
    format!("{INPUT}\n[spin]\nmoments = [1.0]\n")
}

#[test]
fn a_rung_in_another_magnetic_state_runs_once_more_on_the_other_mixing() {
    let pw = format!(
        "{V1_PW}\nm=2.0\nif ! v1 && grep -q '^  ecutwfc = 25.0' pw.in && ! grep -qx '  mixing_beta = 0.3' pw.in; \
         then m=1.0; e=-2.0; fi\n{PW}\nqe_stress 1\n{PW_MOMENT}"
    );
    let abinit = format!(
        "{V1_ABINIT}\nm=2.0\nif ! v1 && grep -qx 'ecut 8.0' run.abi && ! grep -qx 'diemac 10.0' run.abi; \
         then m=1.0; e=-1.0; fi\n{ABINIT}\n{PRESSURE}\n{ABINIT_MOMENT}"
    );
    let root = rivals_tree("tune-state-again", &spin_si(), TUNED, &pw, &abinit);
    let (findings, tuned) = calibrate_qe(&root);
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(
        tuned["qe"]["cutoff_ha"]["Si"].as_float(),
        Some(10.0),
        "{tuned}"
    );
    let (findings, tuned) = calibrate_abinit(&root, &[]);
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(
        tuned["abinit"]["cutoff_ha"]["Si"].as_float(),
        Some(6.0),
        "{tuned}"
    );
}

#[test]
fn a_rung_in_another_magnetic_state_on_both_mixings_fails() {
    let abinit = format!(
        "{V1_ABINIT}\nm=1.0\nif ! v1 && grep -qx 'ecut 8.0' run.abi; then m=-1.0; fi\n{ABINIT}\n{PRESSURE}\n\
         {ABINIT_MOMENT}"
    );
    let root = rivals_tree("tune-state-lost", &spin_si(), TUNED, PW, &abinit);
    let (findings, tuned) = calibrate_abinit(&root, &[]);
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(
        tuned["abinit"]["cutoff_ha"]["Si"].as_float(),
        Some(10.0),
        "{tuned}"
    );
    let lost = &tuned["abinit"]["calibration"]["benchmarks/1_a/input.toml"][1];
    assert!(
        lost[0].as_float() == Some(8.0)
            && lost[1].as_float().unwrap().is_nan()
            && lost[2].as_float() == Some(0.0),
        "{tuned}"
    );
}

#[test]
fn a_spin_cell_whose_converged_run_prints_no_moment_fails_by_name() {
    let abinit = format!("{ABINIT}\n{PRESSURE}");
    let root = rivals_tree("tune-state-none", &spin_si(), TUNED, PW, &abinit);
    let (findings, _) = calibrate_abinit(&root, &[]);
    let [finding] = findings.as_slice() else {
        panic!("{findings:?}")
    };
    assert!(finding.starts_with("rivals: abinit: benchmarks/1_a/input.toml at 20 Ha: moments None μB, no moment on an atom that the cell starts magnetic"));
    assert!(finding.contains(r#""site_moments_mu_b":null"#));
}

#[test]
fn pressure_references_require_a_passing_decade_above_the_floor() {
    let abinit = format!(
        "t=0.01\n{ABINIT}\nh=$(sed -n 's/^tolvrs //p' run.abi)\np=$(awk -v h=$h 'BEGIN {{print (h>5e-13 ? 1.0 : 1.01)}}')\nabinit_stress $p"
    );
    for passes in [false, true] {
        let printed = if passes {
            abinit.clone()
        } else {
            abinit.replace("(h>5e-13 ? 1.0 : 1.01)", "log(h)")
        };
        let root = rivals_tree("pressure-decade", INPUT, TUNED, PW, &printed);
        crate::write(&root, "benchmarks/RIVALS.toml", RIVALS);
        let env = Env {
            rivals: Some(root.join("rivals")),
            ..crate::env(false)
        };
        let findings = xtask::run(&["rivals", "calibrate", "abinit"], &root, &env);
        if !passes {
            assert!(
                has(
                    &findings,
                    "pressure unmeasured: no passing decade before the stop floor"
                ),
                "{findings:?}"
            );
            continue;
        }
        assert!(findings.is_empty(), "{findings:?}");
        let tuned: toml::Table = std::fs::read_to_string(root.join("benchmarks/TUNED.toml"))
            .unwrap()
            .parse()
            .unwrap();
        let proofs = tuned["abinit"]["pressure_references"]["benchmarks/1_a/input.toml"]
            .as_array()
            .unwrap();
        assert_eq!(proofs.len(), 5);
        for rung in proofs {
            let pair = &rung["pair"];
            assert_eq!(pair["coarse"]["tolvrs"].as_float(), Some(1e-13));
            assert_eq!(pair["tight"]["tolvrs"].as_float(), Some(1e-13 / 10.0));
            let allowance = pair["budget_gpa"].as_float().unwrap();
            assert_eq!(
                2.0 * allowance + allowance + allowance,
                0.1 * 0.1,
                "Reserve nine tenths of the case bound for the solver and cutoff differences. The three rival inputs can together move the score by at most one tenth."
            );
        }
    }
}

#[test]
fn a_rung_that_exhausts_its_pressure_pairs_keeps_its_converged_energy() {
    let abinit = format!(
        "{ABINIT}\np=$(awk '/^ecut / {{c=$2}} /^tolvrs / {{h=$2}} END {{print (c==6 && h>0 ? log(h) : 0)}}' run.abi)\nabinit_stress $p"
    );
    let root = rivals_tree("pressure-rung-floor", INPUT, TUNED, PW, &abinit);
    crate::write(
        &root,
        "benchmarks/RIVALS.toml",
        &RIVALS.replace("[abinit]", "[abinit]\nstop_floor_ha = 1e-10"),
    );
    let (findings, table) = calibrate_abinit(&root, &[]);
    assert!(findings.is_empty(), "{findings:?}");
    let row = &table["abinit"]["calibration"]["benchmarks/1_a/input.toml"]
        .as_array()
        .unwrap()[0];
    let fields = row.as_array().unwrap();
    assert_eq!(fields[1].as_float(), Some(0.0));
    assert!(fields[2].as_float().unwrap().is_nan());
    assert_eq!(fields[3].as_float(), Some(0.0));
    assert!(fields[4].as_float().unwrap().is_nan());
}

#[test]
fn a_failed_first_residual_run_preserves_the_rungs_toldfe_energy() {
    let abinit = format!(
        "if grep -q '^tolvrs ' run.abi && grep -qx 'ecut 6.0' run.abi; then exit 4; fi\n{V1_ABINIT}\nif v1 && grep -qx 'ecut 6.0' run.abi; then e=-1.875; fi\n{ABINIT}\nabinit_stress 0"
    );
    let root = rivals_tree("independent-rung-energy", INPUT, TUNED, PW, &abinit);
    let (findings, table) = calibrate_abinit(&root, &[]);
    assert!(findings.is_empty(), "{findings:?}");
    let row = &table["abinit"]["calibration"]["benchmarks/1_a/input.toml"][0];
    assert_eq!(row[3].as_float(), Some(0.125));
    assert!(row[4].as_float().unwrap().is_nan());
}

#[test]
fn a_failed_initial_qe_stress_run_leaves_the_rungs_energy_and_pressure_unmeasured() {
    let pw = format!(
        "if grep -Fq 'tstress = .true.' pw.in && grep -qx '  ecutwfc = 20.0' pw.in; then exit 4; fi\nt=0.01\n{PW}\nqe_stress 0"
    );
    let root = rivals_tree("qe-failed-rung", INPUT, TUNED, &pw, ABINIT);
    let (findings, table) = calibrate_qe(&root);
    assert!(findings.is_empty(), "{findings:?}");
    let row = &table["qe"]["calibration"]["benchmarks/1_a/input.toml"][0];
    assert_eq!(row[0].as_float(), Some(10.0));
    assert!(row[3].as_float().unwrap().is_nan(), "{row}");
    assert!(row[4].as_float().unwrap().is_nan(), "{row}");
}

#[test]
fn a_reference_refuses_a_magnetic_moment_that_only_matches_in_one_direction() {
    let abinit = format!(
        "t=0.01\n{ABINIT}\nabinit_stress 0\nm=$(awk '/^tolvrs / {{print ($2>5e-13 ? 1 : 3)}}' run.abi)\n{ABINIT_MOMENT}"
    );
    let root = rivals_tree("reference-changed-moment", &spin_si(), TUNED, PW, &abinit);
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
        ],
        &root,
        &env,
    );
    assert!(
        has(
            &findings,
            "pressure unmeasured: the checked SCFs differ in magnetic state"
        ),
        "{findings:?}"
    );
}

const BUMP: &str = "p=$(awk -v s=\"$s\" 'BEGIN {print 1 + ((s > 5e-5 && s < 5e-4) ? 0.1 : 0)}')";
const AFM_PW: &str = "s=$(awk '/conv_thr/ {print $3 / 2}' pw.in)";
const AFM_ABINIT: &str = "s=$(awk '/^tolvrs/ {print $2 * 1000}' run.abi)";
const AFM_ENGINE: &str = "s=$(sed -n 's/^energy_tolerance_ha = //p' input.toml)";
const ENGINE_OUTPUT: &str = "printf '{\"eigenvalues_ha\": [[[0.5]]], \"basis_sizes\": [1], \"free_energy_ha\": -1.0, \"scf_steps\": 3, \"stress_ha_bohr3\": [[%s, 0, 0], [0, %s, 0], [0, 0, %s]]}' $sig $sig $sig";

fn stop(root: &Tree, codes: &[&str]) -> (Vec<String>, toml::Table) {
    stop_gated(root, codes, "")
}

fn stop_gated(root: &Tree, codes: &[&str], gate: &str) -> (Vec<String>, toml::Table) {
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let body = format!(
        "{gate}\n{AFM_ENGINE}\n{BUMP}\nsig=$(awk -v p=\"$p\" 'BEGIN {{print -p / 29421.015697}}')\n{ENGINE_OUTPUT}"
    );
    let bin = crate::harness::engine(root, &body);
    let mut args = vec!["rivals", "stop", "--engine", bin.to_str().unwrap()];
    args.extend(codes);
    let findings = xtask::run(&args, root, &env);
    let text = std::fs::read_to_string(root.join("benchmarks/TUNED.toml")).unwrap();
    (findings, text.parse().unwrap())
}

fn afm_tree(name: &str, qe_energy: &str, qe_deepest: &str, tuned: &str) -> Tree {
    let deepest = format!(
        "p=$(awk -v s=\"$s\" -v p=\"$p\" 'BEGIN {{print p + (s < 5e-11 ? {qe_deepest} : 0)}}')"
    );
    let pw = format!("{AFM_PW}\n{BUMP}\n{deepest}\ne={qe_energy}\n{PW}\nqe_stress $p");
    let abinit = format!("{AFM_ABINIT}\n{BUMP}\ne=-2.000000000000\n{ABINIT}\nabinit_stress $p");
    rivals_tree(name, INPUT, tuned, &pw, &abinit)
}

const OLD_QE_STOP: &str = "\n[qe.timed_stop]\ncriterion = \"conv_thr\"\nstop = 1e-6\nrule = \"r\"\nreference_stop = 1e-11\ncells = []\nrows = []\n";

fn frozen<'a>(tuned: &'a toml::Table, code: &str) -> Option<&'a toml::Value> {
    tuned.get(code)?.get("timed_stop")
}

const CELL_B: &str = "benchmarks/1_a/inputs/b.toml";
const OFFSETS: &str = "p=$(awk -v s=\"$s\" -v b=\"$b\" 'BEGIN {print 1 + (!b && s > 5e-4 ? 0.00375 : 0) + (b && s > 5e-8 && s < 5e-7 ? 0.01 : 0)}')\n\
     de=$(awk -v s=\"$s\" -v b=\"$b\" 'BEGIN {print (b && s > 5e-5 && s < 5e-4) ? 1e-7 : 0}')";

fn two_cell_tree(name: &str) -> Tree {
    let on_b = |file: &str| format!("b=0; grep -q '0.0 0.0 0.3' {file} && b=1");
    let pw = format!(
        "{AFM_PW}\n{}\n{OFFSETS}\ne=$(awk -v de=$de 'BEGIN {{printf \"%.8f\", -4 - 2 * de}}')\n{PW}\nqe_stress $(awk -v p=$p 'BEGIN {{print 10 * p}}')",
        on_b("pw.in")
    );
    let abinit = format!(
        "{AFM_ABINIT}\n{}\n{OFFSETS}\ne=$(awk -v de=$de 'BEGIN {{printf \"%.12f\", -2 - de}}')\n{ABINIT}\nabinit_stress $p",
        on_b("run.abi")
    );
    let root = rivals_tree(name, INPUT, TUNED, &pw, &abinit);
    crate::write(
        &root,
        CELL_B,
        &INPUT.replace("[0.0, 0.0, 0.25]", "[0.0, 0.0, 0.3]"),
    );
    let settings = RIVALS
        .replace("density_ratio = 8.0\n", "density_ratio = 8.0\nstop_floor_ha = 1e-10\n")
        .replace(
            "layout_cells = [\"benchmarks/1_a/input.toml\"]",
            &format!("layout_cells = [\"benchmarks/1_a/input.toml\", \"{CELL_B}\"]"),
        )
        .replace(
            "density_ratio = 2.0\n",
            &format!("density_ratio = 2.0\nstop_floor_ha = 1e-10\nskip_cells = [{{ cell = \"{CELL_B}\", reason = \"no dataset\" }}]\n"),
        );
    crate::write(&root, "benchmarks/RIVALS.toml", &settings);
    root
}

fn stop_two_cells(root: &Tree) -> (Vec<String>, toml::Table) {
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    let body = format!(
        "{AFM_ENGINE}\nb=0; grep -q 'positions_fractional = \\[\\[0.0, 0.0, 0.3\\]\\]' input.toml && b=1\n{OFFSETS}\n\
         f=$(awk -v de=$de 'BEGIN {{printf \"%.12f\", -1 - de}}')\nsig=$(awk -v p=\"$p\" 'BEGIN {{print -p / 29421.015697}}')\n\
         printf '{{\"eigenvalues_ha\": [[[0.5]]], \"basis_sizes\": [1], \"free_energy_ha\": %s, \"scf_steps\": 3, \"stress_ha_bohr3\": [[%s, 0, 0], [0, %s, 0], [0, 0, %s]]}}' $f $sig $sig $sig"
    );
    let bin = crate::harness::engine(root, &body);
    let findings = xtask::run(
        &["rivals", "stop", "--engine", bin.to_str().unwrap()],
        root,
        &env,
    );
    let text = std::fs::read_to_string(root.join("benchmarks/TUNED.toml")).unwrap();
    (findings, text.parse().unwrap())
}

#[test]
fn every_tighter_decade_on_every_calibrated_cell_decides_the_stop_and_a_skipped_cell_does_not() {
    let root = two_cell_tree("tune-stop-two-cells");
    let (findings, tuned) = stop_two_cells(&root);
    assert!(findings.is_empty(), "{findings:?}");
    let a = "benchmarks/1_a/input.toml";
    for (code, criterion, stop, reference, cells, rungs) in [
        (
            "orbitar",
            "energy_tolerance_ha",
            1e-8,
            1e-11,
            vec![a, CELL_B],
            9,
        ),
        ("qe", "conv_thr", 1e-8, 1e-10, vec![a, CELL_B], 8),
        ("abinit", "tolvrs", 1e-7, 1e-14, vec![a], 7),
    ] {
        let frozen = frozen(&tuned, code).unwrap_or_else(|| panic!("{code}: {tuned}"));
        assert_eq!(
            frozen["criterion"].as_str(),
            Some(criterion),
            "{code}: {frozen}"
        );
        assert_eq!(frozen["stop"].as_float(), Some(stop), "{code}: {frozen}");
        assert_eq!(
            frozen["reference_stop"].as_float(),
            Some(reference),
            "{code}: {frozen}"
        );
        assert_eq!(
            frozen["cells"],
            toml::Value::try_from(&cells).unwrap(),
            "{code}: {frozen}"
        );
        let rows = frozen["rows"].as_array().unwrap();
        assert_eq!(rows.len(), rungs * cells.len(), "{code}: {frozen}");
        assert!(
            rows.iter()
                .all(|r| r["stop"].as_float().unwrap() >= reference
                    && r["deck_sha256"].as_str().unwrap().len() == 64
                    && r["output_sha256"].as_str().unwrap().len() == 64),
            "{code}: {frozen}"
        );
        let passes = |cell: &str| -> Vec<bool> {
            (rows.iter())
                .filter(|r| r["cell"].as_str() == Some(cell))
                .map(|r| r["passes"].as_bool().unwrap())
                .collect()
        };
        assert_eq!(passes(a)[..2], [false, true], "{code}: {frozen}");
        if cells.len() == 2 {
            assert_eq!(
                passes(CELL_B)[..6],
                [true, false, true, true, false, true],
                "{code}: {frozen}"
            );
            let energy_only = rows
                .iter()
                .find(|r| r["cell"].as_str() == Some(CELL_B) && r["stop"].as_float() == Some(1e-4));
            assert!(
                energy_only.is_some_and(|r| r["pressure_change_gpa"].as_float().unwrap() < 1e-4),
                "{code}: {frozen}"
            );
        }
    }
    let abinit = frozen(&tuned, "abinit").unwrap();
    assert_eq!(
        abinit["skipped"],
        toml::Value::try_from([format!("{CELL_B}: no dataset")]).unwrap(),
        "{abinit}"
    );
    let engine = frozen(&tuned, "orbitar").unwrap()["engine_sha256"].as_str();
    assert_eq!(engine.map(str::len), Some(64), "{tuned}");
    assert!(frozen(&tuned, "qe").unwrap()["version"].is_str(), "{tuned}");
}

#[test]
fn a_code_whose_two_deepest_runs_scatter_past_the_budget_loses_its_stop_and_keeps_its_rows() {
    let tuned = format!("{TUNED}{OLD_QE_STOP}");
    let root = afm_tree("tune-stop-scatter", "-4.00000000", "0.03", &tuned);
    let (findings, tuned) = stop(&root, &["qe"]);
    assert!(
        has(
            &findings,
            "rivals stop: qe: no decade passes on every tuning cell"
        ),
        "{findings:?}"
    );
    let qe = frozen(&tuned, "qe").unwrap();
    assert!(qe.get("stop").is_none(), "{qe}");
    assert!(
        qe["refused"].as_str().unwrap().contains("no decade passes"),
        "{qe}"
    );
    let rows = qe["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 9, "{qe}");
    let scatter = rows[0]["pressure_scatter_gpa"].as_float().unwrap();
    assert!((scatter - 0.003).abs() < 1e-9, "{qe}");
    assert!(
        rows.iter().all(|r| r["passes"].as_bool() == Some(false)),
        "{qe}"
    );
}

#[test]
fn a_code_whose_printed_energy_is_coarser_than_the_bound_gets_no_stop_but_its_rows() {
    let root = afm_tree("tune-stop-floor", "-4.0", "0", TUNED);
    let (findings, tuned) = stop(&root, &["qe"]);
    let floor = "benchmarks/1_a/input.toml at 1e-3: the printed digits alone";
    assert!(
        has(&findings, &format!("rivals stop: qe: {floor}")),
        "{findings:?}"
    );
    let qe = frozen(&tuned, "qe").unwrap();
    assert!(qe.get("stop").is_none(), "{qe}");
    assert!(qe["refused"].as_str().unwrap().contains(floor), "{qe}");
    assert_eq!(qe["rows"].as_array().unwrap().len(), 9, "{qe}");
    assert!(
        frozen(&tuned, "orbitar").unwrap()["stop"].is_float(),
        "{tuned}"
    );
}

const FOUR_SI: &str = "species = [\"Si\", \"Si\", \"Si\", \"Si\"]\npositions_fractional = [[0.0, 0.0, 0.0], [0.25, 0.25, 0.25], [0.5, 0.5, 0.0], [0.75, 0.75, 0.25]]";

fn qe_tree(name: &str, input: &str, pw: &str) -> Tree {
    rivals_tree(name, input, TUNED, &format!("{AFM_PW}\n{pw}"), ABINIT)
}

fn qe_row(qe: &toml::Value, stop: f64) -> &toml::Value {
    (qe["rows"].as_array().unwrap().iter())
        .find(|r| r["stop"].as_float() == Some(stop))
        .unwrap_or_else(|| panic!("{stop:e}: {qe}"))
}

#[test]
fn energy_change_resolution_and_scatter_each_count_per_atom_and_each_can_fail_a_row() {
    let input = INPUT.replace(
        "species = [\"Si\"]\npositions_fractional = [[0.0, 0.0, 0.25]]",
        FOUR_SI,
    );
    let pw = format!(
        "e=$(awk -v s=\"$s\" 'BEGIN {{printf \"%.8f\", -4 - (s > 5e-4 ? 19e-8 : 0) - (s > 5e-11 && s < 5e-10 ? 10e-8 : 0)}}')\n{PW}\nqe_stress 1"
    );
    let root = qe_tree("tune-stop-per-atom", &input, &pw);
    let (findings, tuned) = stop(&root, &["qe"]);
    assert!(findings.is_empty(), "{findings:?}");
    let qe = frozen(&tuned, "qe").unwrap();
    assert_eq!(qe["stop"].as_float(), Some(1e-4), "{qe}");
    let loosest = qe_row(qe, 1e-3);
    for (key, per_atom) in [
        ("energy_change_ha_per_atom", 19.0 * 0.5e-8 / 4.0),
        ("energy_resolution_ha_per_atom", 2.0 * 0.25e-8 / 4.0),
        ("energy_scatter_ha_per_atom", 10.0 * 0.5e-8 / 4.0),
    ] {
        let got = loosest[key].as_float().unwrap();
        assert!((got - per_atom).abs() < 1e-14, "{key}: {loosest}");
    }
    assert_eq!(loosest["passes"].as_bool(), Some(false), "{loosest}");
}

fn coarse_stress(token: &str) -> String {
    format!(
        "qe_coarse() {{ awk -v v=\"$1\" -v z=\"{zero}\" 'BEGIN {{print \"total   stress  (Ry/bohr**3)                   (kbar)     P= 0\"; for(i=1;i<=3;i++) {{for(k=1;k<=3;k++) printf \" %s\", (i==k ? v : z); print \"  0 0 0\"}}}}'; }}\n\
         loose=$(awk -v s=\"$s\" 'BEGIN {{print (s > 5e-4)}}')\ne=-4.00000000\n{PW}\nif [ \"$loose\" = 1 ]; then qe_coarse {bumped}; else qe_coarse {token}; fi",
        zero = token.replace(|c: char| c.is_ascii_digit() && c != '0', "0"),
        bumped = bump_last_digit(token),
    )
}

fn bump_last_digit(token: &str) -> String {
    let (head, last) = token.split_at(token.len() - 1);
    format!("{head}{}", last.parse::<u8>().unwrap() + 1)
}

#[test]
fn the_printed_pressure_digits_of_both_runs_count_against_the_pressure_budget() {
    let root = qe_tree(
        "tune-stop-pressure-digits",
        INPUT,
        &coarse_stress("0.0000680"),
    );
    let (findings, tuned) = stop(&root, &["qe"]);
    assert!(findings.is_empty(), "{findings:?}");
    let qe = frozen(&tuned, "qe").unwrap();
    assert_eq!(qe["stop"].as_float(), Some(1e-4), "{qe}");
    let loosest = qe_row(qe, 1e-3);
    let half_digit_gpa = 0.5e-7 * 29_421.015_697 / 2.0;
    let got = loosest["pressure_resolution_gpa"].as_float().unwrap();
    assert!((got - 2.0 * half_digit_gpa).abs() < 1e-12, "{loosest}");
}

#[test]
fn a_code_whose_printed_stress_is_coarser_than_the_budget_gets_no_stop_but_its_rows() {
    let root = qe_tree(
        "tune-stop-pressure-floor",
        INPUT,
        &coarse_stress("0.000068"),
    );
    let (findings, tuned) = stop(&root, &["qe"]);
    let floor = "benchmarks/1_a/input.toml at 1e-3: the printed digits alone";
    assert!(
        has(&findings, &format!("rivals stop: qe: {floor}")),
        "{findings:?}"
    );
    let qe = frozen(&tuned, "qe").unwrap();
    assert!(qe.get("stop").is_none(), "{qe}");
    assert_eq!(qe["rows"].as_array().unwrap().len(), 9, "{qe}");
}

#[test]
fn orbitars_stop_runs_at_the_claim_cutoff_not_its_inputs_cutoff() {
    let root = afm_tree("tune-stop-claim-cutoff", "-4.00000000", "0", TUNED);
    let gate =
        "grep -qx 'cutoff_ha = 10.0' input.toml || { echo 'not at the claim cutoff' >&2; exit 3; }";
    let (findings, tuned) = stop_gated(&root, &["qe"], gate);
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(
        frozen(&tuned, "orbitar").unwrap()["stop"].as_float(),
        Some(1e-5),
        "{tuned}"
    );
}

#[test]
fn a_rivals_stop_names_the_packages_that_its_install_pins() {
    let root = afm_tree("tune-stop-version", "-4.00000000", "0", TUNED);
    crate::write(
        &root,
        "rivals/qe/conda-meta/qe-7.5-h0.json",
        "{\"name\": \"qe\", \"version\": \"7.5\", \"build\": \"h0\", \"sha256\": \"ab\"}",
    );
    let (findings, tuned) = stop(&root, &["qe"]);
    assert!(findings.is_empty(), "{findings:?}");
    assert_eq!(
        frozen(&tuned, "qe").unwrap()["version"].as_str(),
        Some("qe 7.5 h0 sha256:ab"),
        "{tuned}"
    );
}

#[test]
fn a_tuned_file_without_an_orbitar_stop_writes_no_orbitar_table() {
    let root = rivals_tree(
        "tune-no-orbitar-table",
        INPUT,
        TUNED,
        &pw_from("low=10"),
        ABINIT,
    );
    let (findings, _) = calibrate_qe(&root);
    assert!(findings.is_empty(), "{findings:?}");
    let text = std::fs::read_to_string(root.join("benchmarks/TUNED.toml")).unwrap();
    assert!(!text.contains("[orbitar"), "{text}");
}

#[test]
fn a_code_whose_loosest_decade_already_passes_everywhere_gets_no_stop() {
    let pw = format!("e=-4.00000000\n{PW}\nqe_stress 1");
    let root = qe_tree("tune-stop-loosest-passes", INPUT, &pw);
    let (findings, tuned) = stop(&root, &["qe"]);
    let why = "the loosest decade run, 1e-3, passes on every tuning cell";
    assert!(
        has(&findings, &format!("rivals stop: qe: {why}")),
        "{findings:?}"
    );
    let qe = frozen(&tuned, "qe").unwrap();
    assert!(qe.get("stop").is_none(), "{qe}");
    assert!(qe["refused"].as_str().unwrap().contains(why), "{qe}");
    assert_eq!(qe["rows"].as_array().unwrap().len(), 9, "{qe}");
}

#[test]
fn a_tuned_stop_on_another_codes_criterion_is_refused() {
    let foreign = OLD_QE_STOP.replace("conv_thr", "tolvrs");
    let root = qe_tree(
        "tune-stop-foreign-criterion",
        INPUT,
        &format!("e=-4.00000000\n{PW}\nqe_stress 1"),
    );
    let tuned = std::fs::read_to_string(root.join("benchmarks/TUNED.toml")).unwrap();
    crate::write(&root, "benchmarks/TUNED.toml", &format!("{tuned}{foreign}"));
    let (findings, _) = stop(&root, &["qe"]);
    assert!(
        has(
            &findings,
            "benchmarks/TUNED.toml: [qe.timed_stop] holds a tolvrs stop, but its timed criterion is conv_thr"
        ),
        "{findings:?}"
    );
}

const CAPS_BELOW_1E_12: &str = "awk '/^tolvrs / {exit !($2 < 5e-13)}' run.abi && ! grep -q '^tolrde ' run.abi && \
     echo ' nstep=500 was not enough SCF cycles to converge'";

fn capping_abinit_tree(name: &str, floor: &str) -> Tree {
    let abinit = format!(
        "{AFM_ABINIT}\n{BUMP}\ne=-2.000000000000\n{CAPS_BELOW_1E_12}\n{ABINIT}\nabinit_stress $p"
    );
    let pw = format!("e=-4.00000000\n{PW}\nqe_stress 1");
    let root = rivals_tree(name, INPUT, TUNED, &pw, &abinit);
    let settings = RIVALS.replace(
        "timed_stop_floor = 1e-12",
        &format!("timed_stop_floor = {floor}"),
    );
    crate::write(&root, "benchmarks/RIVALS.toml", &settings);
    root
}

#[test]
fn abinit_times_its_plain_deck_to_its_floor_against_a_reference_that_may_retry() {
    let root = capping_abinit_tree("tune-stop-abinit-floor", "1e-12");
    let kept = keep_abinit_decks(&root);
    let (findings, tuned) = stop(&root, &["abinit"]);
    assert!(findings.is_empty(), "{findings:?}");
    let abinit = frozen(&tuned, "abinit").unwrap();
    assert_eq!(abinit["stop"].as_float(), Some(1e-8), "{abinit}");
    let stops: Vec<f64> = (abinit["rows"].as_array().unwrap().iter())
        .map(|r| r["stop"].as_float().unwrap())
        .collect();
    assert_eq!(
        stops,
        [1e-6, 1e-7, 1e-8, 1e-9, 1e-10, 1e-11, 1e-12],
        "{abinit}"
    );
    let references: Vec<f64> = (abinit["references"].as_array().unwrap().iter())
        .map(|r| r["stop"].as_float().unwrap())
        .collect();
    assert_eq!(references, [1e-13, 1e-14], "{abinit}");
    let field = |runs: &toml::Value, key: &str| -> Vec<toml::Value> {
        (runs.as_array().unwrap().iter())
            .map(|r| r[key].clone())
            .collect()
    };
    let retried = field(&abinit["references"], "retried");
    assert_eq!(retried, [true.into(), true.into()], "{abinit}");
    assert!(
        field(&abinit["rows"], "retried")
            .iter()
            .all(|r| r.as_bool() == Some(false)),
        "{abinit}"
    );
    let ran = ran_decks(&kept);
    for (runs, retried) in [(&abinit["rows"], false), (&abinit["references"], true)] {
        for run in runs.as_array().unwrap() {
            let stop = run["stop"].as_float().unwrap();
            let deck = ran
                .iter()
                .find(|(s, r, _)| (s / stop - 1.0).abs() < 1e-9 && *r == retried)
                .map(|(_, _, hash)| hash.as_str());
            assert_eq!(run["deck_sha256"].as_str(), deck, "{run}");
        }
    }
}

fn keep_abinit_decks(root: &Tree) -> std::path::PathBuf {
    let kept = root.join("kept-decks");
    std::fs::create_dir_all(&kept).unwrap();
    let bin = root.join("rivals/abinit/bin/abinit");
    let body = std::fs::read_to_string(&bin).unwrap();
    crate::harness::rival::script(
        &bin,
        &format!(
            "cp run.abi \"$(mktemp '{}/deck.XXXXXX')\"\n{}",
            kept.display(),
            body.trim_start_matches("#!/bin/sh\n")
        ),
    );
    kept
}

fn ran_decks(kept: &std::path::Path) -> Vec<(f64, bool, String)> {
    (std::fs::read_dir(kept).unwrap())
        .map(|entry| {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            let tolvrs = (text.lines())
                .find_map(|l| l.strip_prefix("tolvrs "))
                .map_or(f64::NAN, |v| v.trim().parse().unwrap());
            let retried = text.lines().any(|l| l.starts_with("tolrde "));
            let hash = crate::harness::hex(&<sha2::Sha256 as sha2::Digest>::digest(&text));
            (tolvrs, retried, hash)
        })
        .collect()
}

#[test]
fn a_timed_decade_that_runs_unconverged_fails_the_code_by_name() {
    let root = capping_abinit_tree("tune-stop-abinit-capped", "1e-13");
    let (findings, tuned) = stop(&root, &["abinit"]);
    assert!(
        findings.iter().any(|f| f
            .starts_with("rivals stop: abinit: benchmarks/1_a/input.toml at tolvrs 1e-13: ")
            && f.contains("nstep=500 was not enough SCF cycles to converge")),
        "{findings:?}"
    );
    let abinit = frozen(&tuned, "abinit").unwrap();
    assert!(abinit.get("stop").is_none(), "{abinit}");
}

#[test]
fn a_residual_criterion_without_a_timed_floor_is_refused_by_name() {
    let root = capping_abinit_tree("tune-stop-abinit-no-floor", "1e-12");
    let settings = std::fs::read_to_string(root.join("benchmarks/RIVALS.toml")).unwrap();
    crate::write(
        &root,
        "benchmarks/RIVALS.toml",
        &settings.replace("timed_stop_floor = 1e-12\n", ""),
    );
    let (findings, _) = stop(&root, &["abinit"]);
    assert!(
        has(
            &findings,
            "rivals stop: abinit: benchmarks/RIVALS.toml names no timed_stop_floor"
        ),
        "{findings:?}"
    );
}

#[test]
fn abinits_rows_are_judged_against_its_retried_reference_runs_not_its_deepest_rung() {
    let abinit = format!(
        "{CAPS_BELOW_1E_12}\nr=0; grep -q '^tolrde ' run.abi && r=1\n\
         p=$(awk -v r=$r '/^tolvrs / {{print 1 + (r ? 0.01 + ($2 < 5e-14 ? 0.001 : 0) : 0)}}' run.abi)\n\
         e=-2.000000000000\n{ABINIT}\nabinit_stress $p"
    );
    let pw = format!("e=-4.00000000\n{PW}\nqe_stress 1");
    let root = rivals_tree("tune-stop-abinit-reference", INPUT, TUNED, &pw, &abinit);
    let (findings, tuned) = stop(&root, &["abinit"]);
    assert!(
        has(
            &findings,
            "rivals stop: abinit: no decade passes on every tuning cell"
        ),
        "{findings:?}"
    );
    let abinit = frozen(&tuned, "abinit").unwrap();
    let rows = abinit["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 7, "{abinit}");
    for row in rows {
        let near = |key: &str, want: f64| (row[key].as_float().unwrap() - want).abs() < 1e-9;
        assert!(
            near("pressure_change_gpa", 0.011) && near("pressure_scatter_gpa", 0.001),
            "{row}"
        );
    }
}
