use super::{WHAT, cases, commit, push_records, read, s11};
use crate::{Tree, has, lever, write};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, time::UNIX_EPOCH};
use xtask::harness::{Tier, verify};

pub(super) const RECORD: &str = "target/benchmarks/claim/5_e.json";
const CODES: [&str; 3] = ["orbitar", "qe", "abinit"];
const SKIP: &str = "no dataset converges it";
const QUIET_NODE: &str = r#"{"quiet": {"load_avg": [8.0, 8.0, 8.0], "others_runnable": 0, "psi_some_avg10": 20.0, "psi_some_share": 0.0}}"#;
const ALONE: &str = r#"{"quiet": {"wall_s": 0.2, "busy_cpu_s": 1.6, "child_cpu_s": 1.5, "harness_cpu_s": 0.05, "others_cpu_s": 0.05, "share": 0.03125}}"#;

#[derive(Clone, Copy)]
pub(super) enum Claims {
    Memory,
    Speed,
    SpeedM4,
}

#[derive(Clone)]
pub(super) struct Cell {
    pub(super) input: &'static str,
    pub(super) base: Option<&'static str>,
    pub(super) atoms: usize,
    pub(super) runs: [Option<(f64, u64)>; 3],
    pub(super) long: bool,
}

fn cell(input: &'static str, atoms: usize, runs: [Option<(f64, u64)>; 3], long: bool) -> Cell {
    Cell {
        input,
        base: None,
        atoms,
        runs,
        long,
    }
}

pub(super) fn cells() -> Vec<Cell> {
    vec![
        cell(
            "input",
            2,
            [
                Some((0.2, 100_000_000)),
                Some((0.4, 200_000_000)),
                Some((0.6006, 300_000_000)),
            ],
            false,
        ),
        cell(
            "b",
            8,
            [
                Some((8.0, 400_000_000)),
                Some((32.0, 800_000_000)),
                Some((24.024, 900_000_000)),
            ],
            true,
        ),
        cell(
            "c",
            32,
            [
                Some((64.0, 1_600_000_000)),
                Some((256.32, 3_200_000_000)),
                Some((192.192, 2_700_000_000)),
            ],
            true,
        ),
        cell(
            "d",
            128,
            [
                Some((512.0, 6_400_000_000)),
                Some((4111.1552, 12_864_000_000)),
                Some((1537.536, 10_800_000_000)),
            ],
            true,
        ),
        Cell {
            base: Some("b"),
            ..cell(
                "held-out-b",
                8,
                [
                    Some((8.5, 420_000_000)),
                    Some((37.4, 840_000_000)),
                    Some((25.5255, 1_260_000_000)),
                ],
                true,
            )
        },
    ]
}

fn path(input: &str) -> String {
    match input {
        "input" => "benchmarks/5_e/input.toml".to_owned(),
        name => format!("benchmarks/5_e/inputs/{name}.toml"),
    }
}

pub(super) fn claim_cases(name: &str, cells: &[Cell], claims: Claims) -> Tree {
    let root = cases(name);
    let (claimed, milestone) = match claims {
        Claims::Memory => ("\"speed\", \"memory\", \"correctness\"", ""),
        Claims::Speed => ("\"speed\", \"correctness\"", ""),
        Claims::SpeedM4 => ("\"speed\", \"correctness\"", "milestone = \"m4\"\n"),
    };
    write(
        &root,
        "benchmarks/5_e/case.toml",
        &format!(
            "[case]\ntier = \"claim\"\nstatus = \"active\"\nclaims = [{claimed}]\nreference = \"analytic\"\nrivals = [\"qe\", \"abinit\"]\n{milestone}\n[tolerance]\nf_error_max = 1e-9\n"
        ),
    );
    write(
        &root,
        "benchmarks/results-what.toml",
        &format!(
            "{WHAT}\n[5]\nwhat = \"F vs reference; speed vs rivals\"\nmetric = [\"f_error\"]\nunit = \"Ha/atom\"\n"
        ),
    );
    for c in cells.iter().filter(|c| c.base.is_none()) {
        write(
            &root,
            &path(c.input),
            &format!("[structure]\nspecies = {:?}\n", vec!["Si"; c.atoms]),
        );
    }
    let mut skips = String::new();
    for c in cells.iter().filter(|c| c.runs[1].is_none()) {
        skips.push_str(&format!(
            "{{ cell = \"{}\", reason = \"{SKIP}\" }}, ",
            path(c.input)
        ));
    }
    let rivals = crate::harness::rival::RIVALS.replacen(
        "density_ratio = 8.0\n",
        &format!("density_ratio = 8.0\nskip_cells = [{skips}]\n"),
        1,
    );
    write(&root, "benchmarks/RIVALS.toml", &rivals);
    commit(&root, "claim case");
    root
}

pub(super) const E_REF: f64 = -2.0;
pub(super) const E_V2: f64 = -1.9;
pub(super) const ROW: [f64; 5] = [15.0, 1e-6, 0.0125, 2e-6, 1.03125];
const P_ORBITAR: f64 = 1.0;

fn layout() -> Value {
    json!({ "ranks": 8, "threads": 1, "args": [], "input": [] })
}

fn node() -> Value {
    json!({
        "host": { "cpu": "Stand-in CPU", "cores": 8, "core_cpus": ["0", "1"], "memory_bytes": 16_762_847_232_u64 },
        "orbitar": { "build": "cargo build --release", "profile_release": { "lto": "thin" } },
        "qe": { "qe": "7.5 h19104ac_2 sha256:00", "libgfortran-ng": "14.2 h0 sha256:01", "a b": "1 x sha256:02" },
        "abinit": { "abinit": "10.0.3 h2b8cb88_2 sha256:03" },
    })
}

fn rival(code: &str, from: &str) -> (Value, Value) {
    let rival = json!({
        "cutoff_ha": ROW[0], "datasets": { "Si.xml": "ef".repeat(32) }, "mixing": ["mixing_beta = 0.3"],
        "mpiexec": [], "stop_floor_ha": null, "thread_env": { "OMP_NUM_THREADS": "1" }, "layout": layout(),
    });
    let key = json!({
        "schema": 5, "pilot": false, "repeats": 5, "timeout_s": 86_400,
        "protocol": { "measuring_code_sha256": "12".repeat(32), "containment": null, "memory_guard_bytes": null },
        "decks": {}, "identity": { "calibration": [ROW, path(from)] },
        "frozen": layout(), "fitted": layout(), "layout_policy": null,
        "cutoff_ha": ROW[0], "mixing": rival["mixing"], "thread_env": rival["thread_env"], "mpiexec": [],
        "invocation_sha256": "34".repeat(32), "runtime": {}, "datasets": rival["datasets"], "stop_floor_ha": null,
        "density_ratio": 8.0, "volume_scale": 0.94, "package": node()[code], "node": {}, "declared_host": {},
    });
    (rival, key)
}

pub(super) fn block(code: &str, input: &str, atoms: usize, t: f64, pss: u64, long: bool) -> Value {
    let wall = if long { t + 1.0 } else { t + 0.3 };
    let orbitar = code == "orbitar";
    let quiet: Value = serde_json::from_str(QUIET_NODE).unwrap();
    let alone: Value = serde_json::from_str(ALONE).unwrap();
    let n = atoms as f64;
    let (abinit, abinit_v2) = (E_REF - n / 1024.0, E_V2 - n / 1024.0);
    let e_ref = match code {
        "orbitar" => abinit - n / 131_072.0,
        "qe" => abinit - 0.5,
        _ => abinit,
    };
    let mut block = json!({
        "code": code, "input": input, "threads": 8, "atoms": atoms,
        "e_ref_ha": e_ref, "e_ref_shift_ha": if orbitar { json!(0.0) } else { Value::Null },
        "delta_ha": 1e-4 / 27.211_386_245_988 * n, "warmup": null,
        "t_delta_s": vec![t; 5], "wall_s": vec![wall; 5], "peak_rss_bytes": vec![pss; 5],
        "peak_pss_bytes": vec![pss; 5], "losses": [], "noisy": false, "median_t_delta_s": t,
        "range_t_delta_s": [t, t], "cv_t_delta": 0.0, "median_peak_rss_bytes": pss as f64,
        "median_peak_pss_bytes": pss as f64, "load": vec![quiet; 6], "during": vec![alone; 6],
        "rival": null, "accuracy": null, "step_cap": null, "steps": vec![9; 5], "e_ref_steps": [8, 9],
    });
    if orbitar {
        block["accuracy"] = ours([e_ref, abinit_v2], [abinit, abinit_v2], n, ROW[4]);
        return block;
    }
    let (rival, key) = rival(code, input);
    block["rival"] = rival;
    block["reuse_key"] = key;
    block["accuracy"] = json!({
        "e_ha_per_atom": ROW[1], "e_p_gpa": ROW[2], "e_abs_ha_per_atom": ROW[3], "p_gpa": ROW[4],
        "pressure_unmeasured": null, "basis": "own",
        "target_energy_difference_ha_per_atom": TARGET_E, "target_pressure_gpa": TARGET_P,
    });
    if code == "abinit" {
        block["e_v2_ha"] = json!(abinit_v2);
    }
    block
}

pub(super) const TARGET_E: f64 = 3.674_932_217_565_499e-5;
pub(super) const TARGET_P: f64 = 0.1;

fn ours(e: [f64; 2], abinit: [f64; 2], atoms: f64, p_abinit: f64) -> Value {
    let d = ((e[0] - e[1]) - (abinit[0] - abinit[1])).abs() / atoms;
    let d_p = (P_ORBITAR - p_abinit).abs();
    json!({
        "d_ha_per_atom": d, "d_e1_ha_per_atom": (e[0] - abinit[0]).abs() / atoms,
        "e2_orbitar_ha": e[1], "e2_abinit_ha": abinit[1], "e2_unmeasured": [null, null],
        "e_ha_per_atom": ROW[1], "e_abs_ha_per_atom": ROW[3], "basis": "own", "bound": "2d + e",
        "target_energy_difference_ha_per_atom": TARGET_E,
        "p_orbitar_gpa": P_ORBITAR, "p_abinit_gpa": p_abinit, "p_abinit_from": "its calibration row",
        "e_p_from": "its row", "d_p_gpa": d_p, "e_p_gpa": ROW[2], "bound_p": "2 d_P + e_P",
        "target_pressure_gpa": TARGET_P, "pressure_holds": 2.0 * d_p + ROW[2] <= TARGET_P,
        "pressure_unmeasured": null, "spin": false, "note": null,
    })
}

pub(super) const P_REFERENCE: f64 = 1.015_625;

pub(super) fn measured_record(commit: &str, cells: &[Cell]) -> Value {
    let mut speed = Vec::new();
    for c in cells {
        for (code, runs) in CODES.iter().zip(&c.runs) {
            if let Some((t, pss)) = runs {
                let mut block = block(code, c.input, c.atoms, *t, *pss, c.long);
                if let Some(base) = c.base {
                    borrowed(&mut block, code, base);
                }
                speed.push(block);
            }
        }
    }
    let inputs: Vec<&str> = cells.iter().map(|c| c.input).collect();
    let held: Vec<Value> = (cells.iter())
        .filter_map(|c| {
            Some(json!({ "input": c.input, "base": c.base?, "sha256": "ab".repeat(32) }))
        })
        .collect();
    let runs = 5 * cells.len();
    json!({
        "schema": 5, "case": "5_e", "tier": "claim", "commit": commit, "dirty": false, "pilot": false,
        "engine_sha256": "cd".repeat(32), "outcome": "pass", "failures": [], "filter": null,
        "metrics": { "f_error": 1e-10 }, "tolerance": { "f_error_max": 1e-9 },
        "inputs": inputs, "held_out": held, "runs_s": vec![0.1; runs], "peak_rss_bytes": vec![1; runs],
        "rotation_s": vec![0.1; cells.len() - 1], "rotation_max": 0.0, "rotation_used": 0.0,
        "seed_fixed": false, "speed": speed,
        "node": node(),
    })
}

fn borrowed(block: &mut Value, code: &str, base: &str) {
    match code {
        "orbitar" => {
            let a = &mut block["accuracy"];
            let d_p = (P_ORBITAR - P_REFERENCE).abs();
            a["p_abinit_gpa"] = json!(P_REFERENCE);
            a["d_p_gpa"] = json!(d_p);
            a["pressure_holds"] = json!(2.0 * d_p + ROW[2] <= TARGET_P);
            a["p_abinit_from"] = json!("its reference run at c");
        }
        _ => {
            block["reuse_key"]["identity"]["calibration"][1] = json!(path(base));
            block["accuracy"]["basis"] = json!(format!("borrowed from {}", path(base)));
            if code == "abinit" {
                block["p_ref_gpa"] = json!(P_REFERENCE);
            }
        }
    }
}

pub(super) fn unmeasured(record: &mut Value, input: &str) {
    let a = &mut speed_block(record, "orbitar", input)["accuracy"];
    a["d_ha_per_atom"] = Value::Null;
    a["d_e1_ha_per_atom"] = Value::Null;
    record["outcome"] = json!("fail");
    record["failures"] = json!([format!(
        "{input}: at ABINIT's frozen cutoff, the accuracy is unmeasured"
    )]);
}

pub(super) fn summed(root: &Path, mut record: Value) -> Value {
    let mut made = xtask::harness::claim_summaries(root, &record).unwrap();
    if record["schema"].as_u64() < Some(6) {
        for v in made.versus.as_array_mut().unwrap() {
            let v = v.as_object_mut().unwrap();
            v.remove("g_wall");
            v.remove("wall_stop");
            for p in v["pairs"].as_array_mut().unwrap() {
                let p = p.as_object_mut().unwrap();
                p.remove("medians_wall_s");
                p.remove("wall_ratio");
            }
        }
    }
    record["versus"] = made.versus;
    if !made.series.is_null() {
        record["series"] = made.series;
    }
    record["skipped"] = made.skipped;
    record
}

pub(super) fn claim_record(root: &Path, commit: &str, cells: &[Cell]) -> Value {
    summed(root, measured_record(commit, cells))
}

pub(super) fn collected(root: &Tree, record: &Value) -> Vec<String> {
    write(root, RECORD, &record.to_string());
    lever(&["results", "collect"], root)
}

pub(super) fn speed_block<'a>(record: &'a mut Value, code: &str, input: &str) -> &'a mut Value {
    (record["speed"].as_array_mut().unwrap().iter_mut())
        .find(|b| b["code"] == code && b["input"] == input)
        .unwrap()
}

pub(super) fn skipping() -> Vec<Cell> {
    let mut skipping = cells();
    skipping[2].runs[1] = None;
    skipping
}

fn steady(ratio: [f64; 5], held: f64) -> Vec<Cell> {
    let mut steady: Vec<Cell> = ["input", "b", "c", "d", "e"]
        .iter()
        .zip(ratio)
        .map(|(&input, ratio)| {
            cell(
                input,
                2,
                [
                    Some((8.0, 100_000_000)),
                    Some((8.0 * ratio, 200_000_000)),
                    Some((16.0, 200_000_000)),
                ],
                true,
            )
        })
        .collect();
    steady.push(Cell {
        base: Some("b"),
        ..cell(
            "held-out-b",
            2,
            [
                Some((8.0, 100_000_000)),
                Some((8.0 * held, 200_000_000)),
                Some((16.0, 200_000_000)),
            ],
            true,
        )
    });
    steady
}

#[test]
fn a_passing_claim_record_keeps_the_comparisons_series_and_skips_that_its_samples_give() {
    let root = claim_cases("claim-table", &cells(), Claims::Memory);
    let head = commit(&root, "head");
    let record = claim_record(&root, &head, &cells());
    assert_eq!(record["series"][0]["coverage"], "full", "{record}");
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    let results = read(&root, "benchmarks/RESULTS.toml");
    for text in [
        "[[case.claim.versus]]\nrival = \"qe\"\n",
        "[[case.claim.versus.pair]]\ninput = \"input\"\nthreads = 8\nt_delta_s_rival = 6.006e-1\nt_delta_s_orbitar = 2e-1\npeak_pss_bytes_rival = 3e8\npeak_pss_bytes_orbitar = 1e8\nin_r = false\nlosses = 0\n",
        "input = \"held-out-b\"\nthreads = 8\n",
        "[[case.claim.series]]\ncode = \"qe\"\ncoverage = \"full\"\n",
        "[[case.claim.series.point]]\ninput = \"d\"\natoms = 128\nstatus = \"measured\"\nt_delta_s = 1.537536e3\npeak_pss_bytes = 1.08e10\n",
        "[case.claim.node.host]\ncore_cpus = [\"0\", \"1\"]\ncores = 8\ncpu = \"Stand-in CPU\"\nmemory_bytes = 16762847232\n",
        "[case.claim.node.qe]\n\"a b\" = \"1 x sha256:02\"\nlibgfortran-ng = \"14.2 h0 sha256:01\"\n",
    ] {
        assert!(results.contains(text), "{text}: {results}");
    }
    assert!(
        !results.contains("input = \"held-out-b\"\natoms"),
        "a held-out cell is no series point: {results}"
    );
    let pinned = read(&root, "benchmarks/RECORDS.jsonl");
    assert_eq!(pinned, format!("{}\n", read(&root, RECORD)));
    assert!(lever(&["results", "render"], &root).is_empty());
    assert_eq!(s11(&root), Vec::<String>::new());
    assert!(lever(&["results", "collect"], &root).is_empty());
    assert_eq!(read(&root, "benchmarks/RESULTS.toml"), results);
}

#[test]
fn a_skip_that_rivals_toml_configures_is_kept_with_its_reason() {
    let root = claim_cases("claim-skips", &skipping(), Claims::Speed);
    let head = commit(&root, "head");
    assert!(collected(&root, &claim_record(&root, &head, &skipping())).is_empty());
    let results = read(&root, "benchmarks/RESULTS.toml");
    assert!(
        results.contains("[[case.claim.skip]]\ncode = \"qe\"\ninput = \"c\"\natoms = 32\nkind = \"skipped\"\nreason = \"no dataset converges it\"\n")
            && !results.contains("[[case.claim.series]]"),
        "{results}"
    );
}

#[test]
fn five_pairs_of_ten_seconds_against_eight_meet_the_m4_bar_exactly() {
    let ratios = steady([1.25; 5], 1.25);
    let root = claim_cases("claim-m4", &ratios, Claims::SpeedM4);
    let head = commit(&root, "head");
    let record = claim_record(&root, &head, &ratios);
    let qe = &record["versus"][0];
    assert_eq!(
        (&qe["code"], &qe["g"], &qe["g_ci"]),
        (&json!("qe"), &json!(1.25), &json!([1.25, 1.25])),
        "{qe}"
    );
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    assert!(lever(&["results", "render"], &root).is_empty());
    let speed = read(&root, "assets/benchmarks/card-speed-light.svg");
    assert!(speed.contains(">≥ 1.25×</text>"), "{speed}");
}

#[test]
fn a_point_estimate_just_below_one_fails_m3_whatever_summary_is_submitted() {
    let good = steady([1.5; 5], 1.5);
    let root = claim_cases("claim-m3", &good, Claims::Speed);
    let head = commit(&root, "head");
    let submitted = claim_record(&root, &head, &good);
    let below = steady(
        [0.057, 17.543_859_649_122_8, 1.0, 1.0, 1.0],
        0.999_999_999_999_999,
    );
    let mut record = measured_record(&head, &below);
    for key in ["versus", "skipped"] {
        record[key] = submitted[key].clone();
    }
    record["versus"][0]["g"] = json!(1.0);
    record["versus"][0]["g_ci"] = json!([1.0, 1.0]);
    let found = collected(&root, &record);
    assert!(
        has(&found, "G against qe = 0.99999999")
            && has(&found, "whose lower bound is not at least 1"),
        "{found:?}"
    );
    assert!(!root.join("benchmarks/RESULTS.toml").exists());
}

#[test]
fn a_submitted_summary_must_equal_bit_for_bit_what_the_samples_give() {
    let root = claim_cases("claim-exact", &cells(), Claims::Memory);
    let head = commit(&root, "head");
    let good = claim_record(&root, &head, &cells());
    let edit = |f: &dyn Fn(&mut Value)| {
        let mut record = good.clone();
        f(&mut record);
        record
    };
    let cases: Vec<(Value, &str)> = vec![
        (
            edit(&|r| {
                let g = r["versus"][0]["g"].as_f64().unwrap();
                r["versus"][0]["g"] = json!(f64::from_bits(g.to_bits() + 1));
            }),
            "the record's versus for qe is not what its speed blocks give: g is",
        ),
        (
            edit(&|r| r["versus"][0]["pairs"][0]["in_r"] = json!(true)),
            "the record's versus for qe is not what its speed blocks give: pairs is",
        ),
        (
            edit(&|r| r["series"][1]["points"][1]["median_t_delta_s"] = json!(30.0)),
            "the record's series for qe is not what its speed blocks give: points is",
        ),
        (
            edit(&|r| r["series"][0]["t_delta_exponent"] = json!(1.9)),
            "the record's series for orbitar is not what its speed blocks give: t_delta_exponent is 1.9",
        ),
        (
            edit(&|r| r["failures"] = json!(["a block failed"])),
            "5_e says pass, but names failures",
        ),
        (
            edit(&|r| r["pilot"] = json!("true")),
            "5_e names no pilot flag false",
        ),
        (
            edit(&|r| r["speed"] = json!([])),
            "the harness's claim proof refuses it",
        ),
        (
            edit(&|r| r["versus"][0]["g_ci"][0] = json!(0.8)),
            "the harness's claim proof refuses it",
        ),
        (
            edit(&|r| {
                r["node"]["qe"]["qe"] = json!("7.5");
                for b in r["speed"].as_array_mut().unwrap() {
                    if b["code"] == "qe" {
                        b["reuse_key"]["package"]["qe"] = json!("7.5");
                    }
                }
            }),
            "the node block names no version and build of qe",
        ),
        (
            edit(&|r| {
                r["node"]["host"].as_object_mut().unwrap().remove("cpu");
            }),
            "the node block names no CPU: [host].cpu",
        ),
    ];
    for (record, why) in cases {
        let found = collected(&root, &record);
        assert!(has(&found, why), "{why}: {found:?}");
        assert!(!root.join("benchmarks/RESULTS.toml").exists());
    }
    let root = claim_cases("claim-exact-skips", &skipping(), Claims::Speed);
    let head = commit(&root, "head");
    let mut record = claim_record(&root, &head, &skipping());
    record["skipped"] = json!([]);
    let found = collected(&root, &record);
    assert!(
        has(
            &found,
            "the record's skipped holds 0 entries, but its speed blocks give 1"
        ),
        "{found:?}"
    );
}

#[test]
fn the_pairs_follow_the_case_manifest_of_declared_inputs_and_held_out_names() {
    let root = claim_cases("claim-manifest", &cells(), Claims::Speed);
    let head = commit(&root, "head");
    let good = claim_record(&root, &head, &cells());
    let renamed = {
        let mut r = good.clone();
        r["inputs"][4] = json!("held-out-c");
        r["held_out"][0]["input"] = json!("held-out-c");
        r
    };
    let dropped = {
        let mut r = good.clone();
        r["inputs"].as_array_mut().unwrap().remove(2);
        r["rotation_s"].as_array_mut().unwrap().pop();
        r["speed"]
            .as_array_mut()
            .unwrap()
            .retain(|b| b["input"] != "c");
        r["runs_s"] = json!(vec![0.1; 20]);
        r["peak_rss_bytes"] = json!(vec![1; 20]);
        r
    };
    let doubled = {
        let mut r = good.clone();
        let copy = speed_block(&mut r, "abinit", "b").clone();
        r["speed"].as_array_mut().unwrap().push(copy);
        r
    };
    for (record, why) in [
        (
            renamed,
            "the speed block of orbitar held-out-b at 8 threads is not in the case's manifest",
        ),
        (
            dropped,
            "the record's inputs [\"input\",\"b\",\"d\",\"held-out-b\"] are not the case's inputs and held-out names",
        ),
        (doubled, "the harness's claim proof refuses it"),
    ] {
        let found = collected(&root, &record);
        assert!(has(&found, why), "{why}: {found:?}");
    }
}

#[test]
fn a_block_must_hold_its_declared_cell_and_sum_up_its_own_samples() {
    let root = claim_cases("claim-blocks", &cells(), Claims::Memory);
    let head = commit(&root, "head");
    let good = claim_record(&root, &head, &cells());
    let summary = {
        let mut r = good.clone();
        let b = speed_block(&mut r, "qe", "d");
        b["median_t_delta_s"] = json!(256.0);
        b["range_t_delta_s"] = json!([256.0, 256.0]);
        r
    };
    let larger = {
        let mut r = good.clone();
        *speed_block(&mut r, "qe", "d") = block("qe", "d", 256, 4111.1552, 12_864_000_000, true);
        r
    };
    for (record, why) in [
        (
            summary,
            "the speed block of qe d at 8 threads sums up other numbers than its samples give",
        ),
        (
            larger,
            "the speed block of qe d at 8 threads holds 256 atoms, but its cell holds 128",
        ),
    ] {
        let found = collected(&root, &record);
        assert!(has(&found, why), "{why}: {found:?}");
    }
}

#[test]
fn science_s11_derives_each_claim_row_again_from_its_pinned_record() {
    let root = claim_cases("claim-s11", &skipping(), Claims::Speed);
    let head = commit(&root, "head");
    assert!(collected(&root, &claim_record(&root, &head, &skipping())).is_empty());
    assert!(lever(&["results", "render"], &root).is_empty());
    let results = read(&root, "benchmarks/RESULTS.toml");
    let changed = "differs from what its record in benchmarks/RECORDS.jsonl gives";
    let g = (results.lines())
        .find(|l| l.starts_with("g = "))
        .unwrap()
        .to_owned();
    for (from, to) in [
        (g.as_str(), "g = 5e0"),
        ("in_r = false\nlosses = 0\n", "in_r = true\nlosses = 0\n"),
        (
            "reason = \"no dataset converges it\"",
            "reason = \"another reason\"",
        ),
    ] {
        assert!(results.contains(from), "{from}");
        write(
            &root,
            "benchmarks/RESULTS.toml",
            &results.replacen(from, to, 1),
        );
        let found = s11(&root);
        assert!(
            has(
                &found,
                &format!("5_e: its row in benchmarks/RESULTS.toml {changed}")
            ),
            "{from}: {found:?}"
        );
    }
}

#[test]
fn a_record_with_a_reused_rival_block_backs_no_row_whatever_its_outcome() {
    let root = claim_cases("claim-reused", &cells(), Claims::Speed);
    let head = commit(&root, "head");
    let reused = json!({ "commit": head, "record_sha256": "ab".repeat(32), "started_unix_ms": 1 });
    for outcome in ["pass", "fail"] {
        let mut record = claim_record(&root, &head, &cells());
        record["outcome"] = json!(outcome);
        speed_block(&mut record, "qe", "b")["reused"] = reused.clone();
        let found = collected(&root, &record);
        assert!(
            has(
                &found,
                "only a pilot reuses, and a claim times every rival fresh"
            ),
            "{outcome}: {found:?}"
        );
    }
}

#[test]
fn a_pass_with_a_cell_that_both_rivals_skip_is_refused_for_its_unmeasured_accuracy() {
    let mut both = skipping();
    both[2].runs[2] = None;
    let root = claim_cases("claim-both-skip", &both, Claims::Speed);
    let rivals = read(&root, "benchmarks/RIVALS.toml");
    let abinit = rivals.replacen(
        "density_ratio = 2.0\n",
        "density_ratio = 2.0\nskip_cells = [{ cell = \"benchmarks/5_e/inputs/c.toml\", reason = \"no dataset converges it\" }]\n",
        1,
    );
    assert_ne!(abinit, rivals);
    write(&root, "benchmarks/RIVALS.toml", &abinit);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, &both);
    unmeasured(&mut record, "c");
    record["outcome"] = json!("pass");
    record["failures"] = json!([]);
    let found = collected(&root, &summed(&root, record));
    assert!(
        has(
            &found,
            "passes, but orbitar c at 8 threads misses its accuracy target: 2d + e holds false"
        ),
        "{found:?}"
    );
}

#[test]
fn a_carried_forward_row_whose_pinned_record_reuses_a_rival_block_stops_collect_and_render() {
    for outcome in ["pass", "fail"] {
        let root = claim_cases(&format!("claim-carried-{outcome}"), &cells(), Claims::Speed);
        let head = commit(&root, "head");
        let mut record = claim_record(&root, &head, &cells());
        record["outcome"] = json!(outcome);
        assert!(collected(&root, &record).is_empty(), "{outcome}");
        let pinned = read(&root, "benchmarks/RECORDS.jsonl");
        let line = pinned.lines().find(|l| l.contains("\"5_e\"")).unwrap();
        let mut old: Value = serde_json::from_str(line).unwrap();
        speed_block(&mut old, "qe", "b")["reused"] =
            json!({ "commit": head, "record_sha256": "ab".repeat(32), "started_unix_ms": 1 });
        let sha = |text: &str| crate::harness::hex(&<sha2::Sha256 as sha2::Digest>::digest(text));
        let edited = old.to_string();
        write(
            &root,
            "benchmarks/RECORDS.jsonl",
            &pinned.replace(line, &edited),
        );
        let results = read(&root, "benchmarks/RESULTS.toml");
        write(
            &root,
            "benchmarks/RESULTS.toml",
            &results.replace(&sha(line), &sha(&edited)),
        );
        std::fs::remove_file(root.join(RECORD)).unwrap();
        push_records(&root, &head);
        let found = lever(&["results", "collect", "--tier", "push"], &root);
        assert!(
            has(
                &found,
                "its kept record in benchmarks/RECORDS.jsonl is refused: 5_e holds rival blocks reused"
            ),
            "collect {outcome}: {found:?}"
        );
        let found = lever(&["results", "render"], &root);
        assert!(
            has(
                &found,
                "pins a record that no row may keep: 5_e holds rival blocks reused"
            ),
            "render {outcome}: {found:?}"
        );
    }
}

fn without_pss_at_b() -> Vec<Cell> {
    let mut zero = cells();
    zero[1].runs = [
        Some((0.2, 400_000_000)),
        Some((0.4, 0)),
        Some((0.3, 900_000_000)),
    ];
    zero[1].long = false;
    zero
}

#[test]
fn a_series_point_whose_runs_hold_no_positive_pss_is_unmeasured() {
    let zero = without_pss_at_b();
    let root = claim_cases("claim-zero-pss", &zero, Claims::Memory);
    let head = commit(&root, "head");
    let made = xtask::harness::claim_summaries(&root, &measured_record(&head, &zero)).unwrap();
    let qe = (made.series.as_array().unwrap().iter())
        .find(|s| s["code"] == "qe")
        .unwrap();
    let b = (qe["points"].as_array().unwrap().iter())
        .find(|p| p["input"] == "b")
        .unwrap();
    assert_eq!(b["status"], "pss unmeasured: no Pss poll landed", "{qe}");
    assert_eq!(b["pss_polled_runs"], json!([0, 5]), "{qe}");
}

#[test]
fn the_claim_proof_names_each_code_whose_blocks_at_an_input_hold_no_positive_pss() {
    let zero = without_pss_at_b();
    let root = claim_cases("claim-proof-pss", &zero, Claims::Memory);
    let head = commit(&root, "head");
    let found = collected(&root, &claim_record(&root, &head, &zero));
    assert!(
        has(
            &found,
            "no qe block at b holds a timed run with a positive Pss"
        ),
        "{found:?}"
    );
    assert!(!has(&found, "no orbitar block at b"), "{found:?}");
}

#[test]
fn a_refused_orbitar_block_pairs_with_no_rival_block() {
    let root = claim_cases("claim-refused-pair", &cells(), Claims::Speed);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, &cells());
    let d = speed_block(&mut record, "orbitar", "d");
    for key in [
        "t_delta_s",
        "wall_s",
        "peak_rss_bytes",
        "peak_pss_bytes",
        "steps",
    ] {
        d[key] = json!([]);
    }
    d["refused"] = json!("d at 8 threads: refused before it runs");
    let block = d.as_object_mut().unwrap();
    for key in [
        "median_t_delta_s",
        "range_t_delta_s",
        "cv_t_delta",
        "median_peak_rss_bytes",
        "median_peak_pss_bytes",
    ] {
        block.remove(key);
    }
    let made = xtask::harness::claim_summaries(&root, &record).unwrap();
    for v in made.versus.as_array().unwrap() {
        let inputs: Vec<&str> = (v["pairs"].as_array().unwrap().iter())
            .map(|p| p["input"].as_str().unwrap())
            .collect();
        assert!(!inputs.contains(&"d") && inputs.len() == 4, "{v}");
    }
}

#[test]
fn the_claim_proof_names_a_held_out_variant_whose_base_is_no_input_of_the_record() {
    let root = claim_cases("claim-held-base", &cells(), Claims::Speed);
    let head = commit(&root, "head");
    let mut record = claim_record(&root, &head, &cells());
    record["held_out"][0]["base"] = json!("zzz");
    let found = collected(&root, &record);
    assert!(
        has(
            &found,
            "record's held-out held-out-b varies zzz, which is no input of the record"
        ),
        "{found:?}"
    );
}

#[test]
fn a_claim_whose_rivals_are_timed_at_no_thread_count_calls_for_no_rival_block() {
    let root = claim_cases("claim-untimed-rivals", &cells(), Claims::Speed);
    let rivals = read(&root, "benchmarks/RIVALS.toml");
    let untimed = rivals.replacen("threads = [8]", "threads = []", 1);
    assert_ne!(untimed, rivals);
    write(&root, "benchmarks/RIVALS.toml", &untimed);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, &cells());
    record["speed"]
        .as_array_mut()
        .unwrap()
        .retain(|b| b["code"] == "orbitar");
    let made = xtask::harness::claim_summaries(&root, &record);
    assert!(made.is_ok(), "{:?}", made.err());
}

const FROZEN_SUMMARIES: &str = r#"{"series":[{"code":"orbitar","coverage":"full","points":[{"atoms":2,"input":"input","median_peak_pss_bytes":100000000.0,"median_t_delta_s":0.2,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":8,"input":"b","median_peak_pss_bytes":400000000.0,"median_t_delta_s":8.0,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":32,"input":"c","median_peak_pss_bytes":1600000000.0,"median_t_delta_s":64.0,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":128,"input":"d","median_peak_pss_bytes":6400000000.0,"median_t_delta_s":512.0,"pss_polled_runs":[5,5],"status":"measured"}],"pss_exponent":0.9999999999999994,"t_delta_exponent":1.8482892142331044},{"code":"qe","coverage":"full","points":[{"atoms":2,"input":"input","median_peak_pss_bytes":200000000.0,"median_t_delta_s":0.4,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":8,"input":"b","median_peak_pss_bytes":800000000.0,"median_t_delta_s":32.0,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":32,"input":"c","median_peak_pss_bytes":3200000000.0,"median_t_delta_s":256.32,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":128,"input":"d","median_peak_pss_bytes":12864000000.0,"median_t_delta_s":4111.1552,"pss_polled_runs":[5,5],"status":"measured"}],"pss_exponent":1.001079325210631,"t_delta_exponent":2.1491785444690965},{"code":"abinit","coverage":"full","points":[{"atoms":2,"input":"input","median_peak_pss_bytes":300000000.0,"median_t_delta_s":0.6006,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":8,"input":"b","median_peak_pss_bytes":900000000.0,"median_t_delta_s":24.024,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":32,"input":"c","median_peak_pss_bytes":2700000000.0,"median_t_delta_s":192.192,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":128,"input":"d","median_peak_pss_bytes":10800000000.0,"median_t_delta_s":1537.536,"pss_polled_runs":[5,5],"status":"measured"}],"pss_exponent":0.8547368752524047,"t_delta_exponent":1.8482892142331044}],"skipped":[],"versus":[{"code":"qe","g":4.081011503966281,"g_ci":[4.081011503966281,4.081011503966281],"g_judged":true,"g_min":1.0,"g_point_min":null,"g_resamples":10000,"g_seed":2316557831640514561,"milestone":"m3","pairs":[{"in_r":false,"input":"input","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[0.4,0.2],"pss_ratio":2.0,"shortest_run_s":0.5,"t_ratio":2.0,"threads":8},{"in_r":true,"input":"b","losses":0,"medians_peak_pss_bytes":[800000000.0,400000000.0],"medians_t_delta_s":[32.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":4.0,"threads":8},{"in_r":true,"input":"c","losses":0,"medians_peak_pss_bytes":[3200000000.0,1600000000.0],"medians_t_delta_s":[256.32,64.0],"pss_ratio":2.0,"shortest_run_s":65.0,"t_ratio":4.005,"threads":8},{"in_r":true,"input":"d","losses":0,"medians_peak_pss_bytes":[12864000000.0,6400000000.0],"medians_t_delta_s":[4111.1552,512.0],"pss_ratio":2.01,"shortest_run_s":513.0,"t_ratio":8.0296,"threads":8},{"in_r":true,"input":"held-out-b","losses":0,"medians_peak_pss_bytes":[840000000.0,420000000.0],"medians_t_delta_s":[37.4,8.5],"pss_ratio":2.0,"shortest_run_s":9.5,"t_ratio":4.3999999999999995,"threads":8}],"r":2.0024953261250533,"r_min":1.0},{"code":"abinit","g":3.0029999999999997,"g_ci":[3.0029999999999997,3.0029999999999997],"g_judged":true,"g_min":1.0,"g_point_min":null,"g_resamples":10000,"g_seed":2316557831640514561,"milestone":"m3","pairs":[{"in_r":false,"input":"input","losses":0,"medians_peak_pss_bytes":[300000000.0,100000000.0],"medians_t_delta_s":[0.6006,0.2],"pss_ratio":3.0,"shortest_run_s":0.5,"t_ratio":3.003,"threads":8},{"in_r":true,"input":"b","losses":0,"medians_peak_pss_bytes":[900000000.0,400000000.0],"medians_t_delta_s":[24.024,8.0],"pss_ratio":2.25,"shortest_run_s":9.0,"t_ratio":3.003,"threads":8},{"in_r":true,"input":"c","losses":0,"medians_peak_pss_bytes":[2700000000.0,1600000000.0],"medians_t_delta_s":[192.192,64.0],"pss_ratio":1.6875,"shortest_run_s":65.0,"t_ratio":3.003,"threads":8},{"in_r":true,"input":"d","losses":0,"medians_peak_pss_bytes":[10800000000.0,6400000000.0],"medians_t_delta_s":[1537.536,512.0],"pss_ratio":1.6875,"shortest_run_s":513.0,"t_ratio":3.003,"threads":8},{"in_r":true,"input":"held-out-b","losses":0,"medians_peak_pss_bytes":[1260000000.0,420000000.0],"medians_t_delta_s":[25.5255,8.5],"pss_ratio":3.0,"shortest_run_s":9.5,"t_ratio":3.003,"threads":8}],"r":2.093860932979724,"r_min":1.0}]}"#;

const FROZEN_CASE_12_SIZES: &str = r#"{"series":[{"code":"orbitar","coverage":"full","points":[{"atoms":2,"input":"input","median_peak_pss_bytes":100000000.0,"median_t_delta_s":0.2,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":16,"input":"b","median_peak_pss_bytes":400000000.0,"median_t_delta_s":8.0,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":54,"input":"c","median_peak_pss_bytes":1600000000.0,"median_t_delta_s":64.0,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":128,"input":"d","median_peak_pss_bytes":6400000000.0,"median_t_delta_s":512.0,"pss_polled_runs":[5,5],"status":"measured"}],"pss_exponent":0.9726813055275533,"t_delta_exponent":1.8521570634359281},{"code":"qe","coverage":"full","points":[{"atoms":2,"input":"input","median_peak_pss_bytes":200000000.0,"median_t_delta_s":0.4,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":16,"input":"b","median_peak_pss_bytes":800000000.0,"median_t_delta_s":32.0,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":54,"input":"c","median_peak_pss_bytes":3200000000.0,"median_t_delta_s":256.32,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":128,"input":"d","median_peak_pss_bytes":12864000000.0,"median_t_delta_s":4111.1552,"pss_polled_runs":[5,5],"status":"measured"}],"pss_exponent":0.9735887369433327,"t_delta_exponent":2.1483708012907066},{"code":"abinit","coverage":"full","points":[{"atoms":2,"input":"input","median_peak_pss_bytes":300000000.0,"median_t_delta_s":0.6006,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":16,"input":"b","median_peak_pss_bytes":900000000.0,"median_t_delta_s":24.024,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":54,"input":"c","median_peak_pss_bytes":2700000000.0,"median_t_delta_s":192.192,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":128,"input":"d","median_peak_pss_bytes":10800000000.0,"median_t_delta_s":1537.536,"pss_polled_runs":[5,5],"status":"measured"}],"pss_exponent":0.8231724646413129,"t_delta_exponent":1.8521570634359281}],"skipped":[],"versus":[{"code":"qe","g":4.081011503966281,"g_ci":[4.081011503966281,4.081011503966281],"g_judged":true,"g_min":1.0,"g_point_min":null,"g_resamples":10000,"g_seed":2316557831640514561,"milestone":"m3","pairs":[{"in_r":false,"input":"input","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[0.4,0.2],"pss_ratio":2.0,"shortest_run_s":0.5,"t_ratio":2.0,"threads":8},{"in_r":true,"input":"b","losses":0,"medians_peak_pss_bytes":[800000000.0,400000000.0],"medians_t_delta_s":[32.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":4.0,"threads":8},{"in_r":true,"input":"c","losses":0,"medians_peak_pss_bytes":[3200000000.0,1600000000.0],"medians_t_delta_s":[256.32,64.0],"pss_ratio":2.0,"shortest_run_s":65.0,"t_ratio":4.005,"threads":8},{"in_r":true,"input":"d","losses":0,"medians_peak_pss_bytes":[12864000000.0,6400000000.0],"medians_t_delta_s":[4111.1552,512.0],"pss_ratio":2.01,"shortest_run_s":513.0,"t_ratio":8.0296,"threads":8},{"in_r":true,"input":"held-out-b","losses":0,"medians_peak_pss_bytes":[840000000.0,420000000.0],"medians_t_delta_s":[37.4,8.5],"pss_ratio":2.0,"shortest_run_s":9.5,"t_ratio":4.3999999999999995,"threads":8}],"r":2.0024953261250533,"r_min":1.0},{"code":"abinit","g":3.0029999999999997,"g_ci":[3.0029999999999997,3.0029999999999997],"g_judged":true,"g_min":1.0,"g_point_min":null,"g_resamples":10000,"g_seed":2316557831640514561,"milestone":"m3","pairs":[{"in_r":false,"input":"input","losses":0,"medians_peak_pss_bytes":[300000000.0,100000000.0],"medians_t_delta_s":[0.6006,0.2],"pss_ratio":3.0,"shortest_run_s":0.5,"t_ratio":3.003,"threads":8},{"in_r":true,"input":"b","losses":0,"medians_peak_pss_bytes":[900000000.0,400000000.0],"medians_t_delta_s":[24.024,8.0],"pss_ratio":2.25,"shortest_run_s":9.0,"t_ratio":3.003,"threads":8},{"in_r":true,"input":"c","losses":0,"medians_peak_pss_bytes":[2700000000.0,1600000000.0],"medians_t_delta_s":[192.192,64.0],"pss_ratio":1.6875,"shortest_run_s":65.0,"t_ratio":3.003,"threads":8},{"in_r":true,"input":"d","losses":0,"medians_peak_pss_bytes":[10800000000.0,6400000000.0],"medians_t_delta_s":[1537.536,512.0],"pss_ratio":1.6875,"shortest_run_s":513.0,"t_ratio":3.003,"threads":8},{"in_r":true,"input":"held-out-b","losses":0,"medians_peak_pss_bytes":[1260000000.0,420000000.0],"medians_t_delta_s":[25.5255,8.5],"pss_ratio":3.0,"shortest_run_s":9.5,"t_ratio":3.003,"threads":8}],"r":2.093860932979724,"r_min":1.0}]}"#;

fn frozen_record_collects(name: &str, sized: &[Cell], frozen: &str) {
    let root = claim_cases(name, sized, Claims::Memory);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, sized);
    let frozen: Value = serde_json::from_str(frozen).unwrap();
    for key in ["versus", "series", "skipped"] {
        record[key] = frozen[key].clone();
    }
    assert_eq!(collected(&root, &record), Vec::<String>::new());
}

#[test]
fn a_claim_record_whose_summaries_the_reviewed_producer_wrote_still_collects_bit_for_bit() {
    frozen_record_collects("claim-frozen", &cells(), FROZEN_SUMMARIES);
    let mut sized = cells();
    for (cell, atoms) in sized.iter_mut().zip([2, 16, 54, 128, 16]) {
        cell.atoms = atoms;
    }
    frozen_record_collects("claim-frozen-12", &sized, FROZEN_CASE_12_SIZES);
}

const FROZEN_ZERO_ATOMS: &str = r#"{"series":[{"code":"orbitar","coverage":"full","points":[{"atoms":0,"input":"input","median_peak_pss_bytes":100000000.0,"median_t_delta_s":0.2,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":8,"input":"b","median_peak_pss_bytes":400000000.0,"median_t_delta_s":8.0,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":32,"input":"c","median_peak_pss_bytes":1600000000.0,"median_t_delta_s":64.0,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":128,"input":"d","median_peak_pss_bytes":6400000000.0,"median_t_delta_s":512.0,"pss_polled_runs":[5,5],"status":"measured"}],"pss_exponent":"NaN","t_delta_exponent":"NaN"},{"code":"qe","coverage":"full","points":[{"atoms":0,"input":"input","median_peak_pss_bytes":200000000.0,"median_t_delta_s":0.4,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":8,"input":"b","median_peak_pss_bytes":800000000.0,"median_t_delta_s":32.0,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":32,"input":"c","median_peak_pss_bytes":3200000000.0,"median_t_delta_s":256.32,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":128,"input":"d","median_peak_pss_bytes":12864000000.0,"median_t_delta_s":4111.1552,"pss_polled_runs":[5,5],"status":"measured"}],"pss_exponent":"NaN","t_delta_exponent":"NaN"},{"code":"abinit","coverage":"full","points":[{"atoms":0,"input":"input","median_peak_pss_bytes":300000000.0,"median_t_delta_s":0.6006,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":8,"input":"b","median_peak_pss_bytes":900000000.0,"median_t_delta_s":24.024,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":32,"input":"c","median_peak_pss_bytes":2700000000.0,"median_t_delta_s":192.192,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":128,"input":"d","median_peak_pss_bytes":10800000000.0,"median_t_delta_s":1537.536,"pss_polled_runs":[5,5],"status":"measured"}],"pss_exponent":"NaN","t_delta_exponent":"NaN"}],"skipped":[],"versus":[{"code":"qe","g":4.081011503966281,"g_ci":[4.081011503966281,4.081011503966281],"g_judged":true,"g_min":1.0,"g_point_min":null,"g_resamples":10000,"g_seed":2316557831640514561,"milestone":"m3","pairs":[{"in_r":false,"input":"input","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[0.4,0.2],"pss_ratio":2.0,"shortest_run_s":0.5,"t_ratio":2.0,"threads":8},{"in_r":true,"input":"b","losses":0,"medians_peak_pss_bytes":[800000000.0,400000000.0],"medians_t_delta_s":[32.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":4.0,"threads":8},{"in_r":true,"input":"c","losses":0,"medians_peak_pss_bytes":[3200000000.0,1600000000.0],"medians_t_delta_s":[256.32,64.0],"pss_ratio":2.0,"shortest_run_s":65.0,"t_ratio":4.005,"threads":8},{"in_r":true,"input":"d","losses":0,"medians_peak_pss_bytes":[12864000000.0,6400000000.0],"medians_t_delta_s":[4111.1552,512.0],"pss_ratio":2.01,"shortest_run_s":513.0,"t_ratio":8.0296,"threads":8},{"in_r":true,"input":"held-out-b","losses":0,"medians_peak_pss_bytes":[840000000.0,420000000.0],"medians_t_delta_s":[37.4,8.5],"pss_ratio":2.0,"shortest_run_s":9.5,"t_ratio":4.3999999999999995,"threads":8}],"r":2.0024953261250533,"r_min":1.0},{"code":"abinit","g":3.0029999999999997,"g_ci":[3.0029999999999997,3.0029999999999997],"g_judged":true,"g_min":1.0,"g_point_min":null,"g_resamples":10000,"g_seed":2316557831640514561,"milestone":"m3","pairs":[{"in_r":false,"input":"input","losses":0,"medians_peak_pss_bytes":[300000000.0,100000000.0],"medians_t_delta_s":[0.6006,0.2],"pss_ratio":3.0,"shortest_run_s":0.5,"t_ratio":3.003,"threads":8},{"in_r":true,"input":"b","losses":0,"medians_peak_pss_bytes":[900000000.0,400000000.0],"medians_t_delta_s":[24.024,8.0],"pss_ratio":2.25,"shortest_run_s":9.0,"t_ratio":3.003,"threads":8},{"in_r":true,"input":"c","losses":0,"medians_peak_pss_bytes":[2700000000.0,1600000000.0],"medians_t_delta_s":[192.192,64.0],"pss_ratio":1.6875,"shortest_run_s":65.0,"t_ratio":3.003,"threads":8},{"in_r":true,"input":"d","losses":0,"medians_peak_pss_bytes":[10800000000.0,6400000000.0],"medians_t_delta_s":[1537.536,512.0],"pss_ratio":1.6875,"shortest_run_s":513.0,"t_ratio":3.003,"threads":8},{"in_r":true,"input":"held-out-b","losses":0,"medians_peak_pss_bytes":[1260000000.0,420000000.0],"medians_t_delta_s":[25.5255,8.5],"pss_ratio":3.0,"shortest_run_s":9.5,"t_ratio":3.003,"threads":8}],"r":2.093860932979724,"r_min":1.0}]}"#;

#[test]
fn a_record_with_a_measured_cell_of_no_atoms_keeps_its_undefined_exponents() {
    let mut zero = cells();
    zero[0].atoms = 0;
    let root = claim_cases("claim-frozen-zero", &zero, Claims::Memory);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, &zero);
    let first = speed_block(&mut record, "orbitar", "input");
    first["e_ref_shift_ha"] = Value::Null;
    first["rival"] = json!({});
    record["outcome"] = json!("fail");
    let frozen: Value = serde_json::from_str(FROZEN_ZERO_ATOMS).unwrap();
    for key in ["versus", "series", "skipped"] {
        record[key] = frozen[key].clone();
    }
    assert_eq!(record["series"][0]["t_delta_exponent"], "NaN");
    assert_eq!(collected(&root, &record), Vec::<String>::new());
}

pub(super) fn lost(record: &mut Value, code: &str) {
    for b in (record["speed"].as_array_mut().unwrap().iter_mut()).filter(|b| b["code"] == code) {
        for key in [
            "t_delta_s",
            "wall_s",
            "peak_rss_bytes",
            "peak_pss_bytes",
            "steps",
        ] {
            b[key] = json!([]);
        }
        b["losses"] = json!(vec![format!("{code}: lost"); 5]);
        let block = b.as_object_mut().unwrap();
        for key in [
            "median_t_delta_s",
            "range_t_delta_s",
            "cv_t_delta",
            "median_peak_rss_bytes",
            "median_peak_pss_bytes",
        ] {
            block.remove(key);
        }
    }
}

pub(super) fn solo_memory_case(root: &Tree, head: &str) {
    if read(root, "benchmarks/RIVALS.toml").is_empty() {
        write(
            root,
            "benchmarks/RIVALS.toml",
            crate::harness::rival::RIVALS,
        );
    }
    write(
        root,
        "benchmarks/4_d/case.toml",
        "[case]\ntier = \"claim\"\nstatus = \"active\"\nclaims = [\"speed\", \"memory\", \"correctness\"]\nreference = \"analytic\"\n\n[tolerance]\nf_error_max = 1e-9\nrss_exponent_max = 2.0\n",
    );
    let solo: Vec<Cell> = (cells().into_iter())
        .filter(|c| c.base.is_none())
        .map(|c| Cell {
            runs: [c.runs[0], None, None],
            ..c
        })
        .collect();
    for c in &solo {
        let path = match c.input {
            "input" => "benchmarks/4_d/input.toml".to_owned(),
            name => format!("benchmarks/4_d/inputs/{name}.toml"),
        };
        write(
            root,
            &path,
            &format!("[structure]\nspecies = {:?}\n", vec!["Si"; c.atoms]),
        );
    }
    let what = read(root, "benchmarks/results-what.toml");
    let (before, after) = what.split_once("[4]\n").unwrap();
    let rest = after
        .split_once("\n[")
        .map_or(String::new(), |(_, r)| format!("\n[{r}"));
    write(
        root,
        "benchmarks/results-what.toml",
        &format!(
            "{before}[4]\nwhat = \"F vs reference; peak memory alone\"\nmetric = [\"f_error\"]\nunit = \"Ha/atom\"\n{rest}"
        ),
    );
    let mut record = measured_record(head, &solo);
    for block in record["speed"].as_array_mut().unwrap() {
        block["accuracy"] = Value::Null;
    }
    record["case"] = json!("4_d");
    record["metrics"] = json!({ "f_error": 1e-10, "rss_exponent": 1.0 });
    record["tolerance"] = json!({ "f_error_max": 1e-9, "rss_exponent_max": 2.0 });
    record["held_out"] = json!([]);
    record["rotation_s"] = json!(vec![0.1; solo.len()]);
    write(
        root,
        "target/benchmarks/claim/4_d.json",
        &summed(root, record).to_string(),
    );
}

const FROZEN_PINNED: &str = r#"{"series":[{"code":"orbitar","coverage":"full","points":[{"atoms":2,"input":"input","median_peak_pss_bytes":100000000.0,"median_t_delta_s":69.983,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":8,"input":"b","median_peak_pss_bytes":400000000.0,"median_t_delta_s":35.712,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":32,"input":"c","median_peak_pss_bytes":1600000000.0,"median_t_delta_s":7.74,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":128,"input":"d","median_peak_pss_bytes":6400000000.0,"median_t_delta_s":37.195,"pss_polled_runs":[5,5],"status":"measured"}],"pss_exponent":0.9999999999999994,"t_delta_exponent":-0.24708454499490368},{"code":"qe","coverage":"full","points":[{"atoms":2,"input":"input","median_peak_pss_bytes":200000000.0,"median_t_delta_s":279.932,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":8,"input":"b","median_peak_pss_bytes":800000000.0,"median_t_delta_s":142.848,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":32,"input":"c","median_peak_pss_bytes":3200000000.0,"median_t_delta_s":30.96,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":128,"input":"d","median_peak_pss_bytes":12864000000.0,"median_t_delta_s":148.78,"pss_polled_runs":[5,5],"status":"measured"}],"pss_exponent":1.001079325210631,"t_delta_exponent":-0.2470845449949035},{"code":"abinit","coverage":"full","points":[{"atoms":2,"input":"input","median_peak_pss_bytes":300000000.0,"median_t_delta_s":209.949,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":8,"input":"b","median_peak_pss_bytes":900000000.0,"median_t_delta_s":107.13600000000001,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":32,"input":"c","median_peak_pss_bytes":2700000000.0,"median_t_delta_s":23.22,"pss_polled_runs":[5,5],"status":"measured"},{"atoms":128,"input":"d","median_peak_pss_bytes":10800000000.0,"median_t_delta_s":111.58500000000001,"pss_polled_runs":[5,5],"status":"measured"}],"pss_exponent":0.8547368752524047,"t_delta_exponent":-0.24708454499490368}],"skipped":[],"versus":[{"code":"qe","g":4.0,"g_ci":[4.0,4.0],"g_judged":true,"g_min":1.0,"g_point_min":null,"g_resamples":10000,"g_seed":2316557831640514561,"milestone":"m3","pairs":[{"in_r":true,"input":"input","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[279.932,69.983],"pss_ratio":2.0,"shortest_run_s":70.283,"t_ratio":4.0,"threads":8},{"in_r":true,"input":"b","losses":0,"medians_peak_pss_bytes":[800000000.0,400000000.0],"medians_t_delta_s":[142.848,35.712],"pss_ratio":2.0,"shortest_run_s":36.712,"t_ratio":4.0,"threads":8},{"in_r":true,"input":"c","losses":0,"medians_peak_pss_bytes":[3200000000.0,1600000000.0],"medians_t_delta_s":[30.96,7.74],"pss_ratio":2.0,"shortest_run_s":8.74,"t_ratio":4.0,"threads":8},{"in_r":true,"input":"d","losses":0,"medians_peak_pss_bytes":[12864000000.0,6400000000.0],"medians_t_delta_s":[148.78,37.195],"pss_ratio":2.01,"shortest_run_s":38.195,"t_ratio":4.0,"threads":8},{"in_r":true,"input":"held-out-b","losses":0,"medians_peak_pss_bytes":[840000000.0,420000000.0],"medians_t_delta_s":[144.0,36.0],"pss_ratio":2.0,"shortest_run_s":37.0,"t_ratio":4.0,"threads":8}],"r":2.001996011958159,"r_min":1.0},{"code":"abinit","g":2.9999999999999996,"g_ci":[2.9999999999999996,2.9999999999999996],"g_judged":true,"g_min":1.0,"g_point_min":null,"g_resamples":10000,"g_seed":2316557831640514561,"milestone":"m3","pairs":[{"in_r":true,"input":"input","losses":0,"medians_peak_pss_bytes":[300000000.0,100000000.0],"medians_t_delta_s":[209.949,69.983],"pss_ratio":3.0,"shortest_run_s":70.283,"t_ratio":3.0,"threads":8},{"in_r":true,"input":"b","losses":0,"medians_peak_pss_bytes":[900000000.0,400000000.0],"medians_t_delta_s":[107.13600000000001,35.712],"pss_ratio":2.25,"shortest_run_s":36.712,"t_ratio":3.0,"threads":8},{"in_r":true,"input":"c","losses":0,"medians_peak_pss_bytes":[2700000000.0,1600000000.0],"medians_t_delta_s":[23.22,7.74],"pss_ratio":1.6875,"shortest_run_s":8.74,"t_ratio":2.9999999999999996,"threads":8},{"in_r":true,"input":"d","losses":0,"medians_peak_pss_bytes":[10800000000.0,6400000000.0],"medians_t_delta_s":[111.58500000000001,37.195],"pss_ratio":1.6875,"shortest_run_s":38.195,"t_ratio":3.0,"threads":8},{"in_r":true,"input":"held-out-b","losses":0,"medians_peak_pss_bytes":[1260000000.0,420000000.0],"medians_t_delta_s":[108.0,36.0],"pss_ratio":3.0,"shortest_run_s":37.0,"t_ratio":3.0,"threads":8}],"r":2.2500000000000004,"r_min":1.0}]}"#;

fn uneven() -> Vec<Cell> {
    let mut uneven = cells();
    for (cell, t) in uneven.iter_mut().zip([69.983, 35.712, 7.740, 37.195, 36.0]) {
        let pss = cell.runs.map(|r| r.unwrap().1);
        cell.runs = [
            Some((t, pss[0])),
            Some((4.0 * t, pss[1])),
            Some((3.0 * t, pss[2])),
        ];
    }
    uneven
}

#[test]
fn a_schema_5_claim_summary_made_on_one_platform_collects_bit_for_bit_on_another() {
    let root = claim_cases("claim-pinned", &uneven(), Claims::Memory);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, &uneven());
    record["schema"] = json!(5);
    let frozen: Value = serde_json::from_str(FROZEN_PINNED).unwrap();
    for key in ["versus", "series", "skipped"] {
        record[key] = frozen[key].clone();
    }
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    record["schema"] = json!(7);
    let refused = xtask::harness::claim_summaries(&root, &record).err();
    assert_eq!(
        refused.as_deref(),
        Some("the record's schema 7 has no summary arithmetic")
    );
}

const FROZEN_PLATFORM_G: &str = r#"{"skipped":[],"versus":[{"code":"qe","g":1.0,"g_ci":[1.0,1.0],"g_judged":true,"g_min":1.0,"g_point_min":null,"g_resamples":10000,"g_seed":2316557831640514561,"milestone":"m3","pairs":[{"in_r":true,"input":"input","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[214.3448275862069,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":26.79310344827586,"threads":8},{"in_r":true,"input":"b","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[0.2985842985842986,8.0],"pss_ratio":2.0,"shortest_run_s":1.2985842985842986,"t_ratio":0.03732303732303732,"threads":8},{"in_r":true,"input":"c","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[8.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":1.0,"threads":8},{"in_r":true,"input":"d","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[8.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":1.0,"threads":8},{"in_r":true,"input":"e","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[8.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":1.0,"threads":8},{"in_r":true,"input":"held-out-b","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[8.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":1.0,"threads":8}],"r":2.0,"r_min":1.0},{"code":"abinit","g":2.0,"g_ci":[2.0,2.0],"g_judged":true,"g_min":1.0,"g_point_min":null,"g_resamples":10000,"g_seed":2316557831640514561,"milestone":"m3","pairs":[{"in_r":true,"input":"input","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[16.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":2.0,"threads":8},{"in_r":true,"input":"b","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[16.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":2.0,"threads":8},{"in_r":true,"input":"c","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[16.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":2.0,"threads":8},{"in_r":true,"input":"d","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[16.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":2.0,"threads":8},{"in_r":true,"input":"e","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[16.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":2.0,"threads":8},{"in_r":true,"input":"held-out-b","losses":0,"medians_peak_pss_bytes":[200000000.0,100000000.0],"medians_t_delta_s":[16.0,8.0],"pss_ratio":2.0,"shortest_run_s":9.0,"t_ratio":2.0,"threads":8}],"r":2.0,"r_min":1.0}]}"#;

#[test]
fn a_schema_5_claim_whose_platform_g_rounds_up_to_one_fails_the_proof_and_the_collector() {
    let ratios = steady(
        [
            26.793_103_448_275_86,
            0.037_323_037_323_037_32,
            1.0,
            1.0,
            1.0,
        ],
        1.0,
    );
    let root = claim_cases("claim-pinned-g", &ratios, Claims::Speed);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, &ratios);
    let frozen: Value = serde_json::from_str(FROZEN_PLATFORM_G).unwrap();
    for key in ["versus", "skipped"] {
        record[key] = frozen[key].clone();
    }
    assert_eq!(
        (&record["versus"][0]["g"], &record["versus"][0]["g_ci"]),
        (&json!(1.0), &json!([1.0, 1.0]))
    );
    record["schema"] = json!(5);
    write(&root, RECORD, &record.to_string());
    let refused = "claim: 5_e: G against qe = 0.9999999999999999 over 6 pairs has a 95% CI [0.9999999999999999, 0.9999999999999999] whose lower bound is not at least 1";
    let proof = verify(
        &root,
        Tier::Claim,
        &root.join("target/benchmarks/claim"),
        UNIX_EPOCH,
        Some("5_e"),
    );
    assert!(has(&proof, refused), "{proof:?}");
    assert!(!has(&proof, "the 95% CI lower bound of its G"), "{proof:?}");
    let found = collected(&root, &record);
    assert!(has(&found, refused), "{found:?}");
    assert!(!root.join("benchmarks/RESULTS.toml").exists());
}

#[test]
fn a_claim_tier_proof_refuses_a_shard_and_a_filter() {
    let ratios = steady(
        [
            26.793_103_448_275_86,
            0.037_323_037_323_037_32,
            1.0,
            1.0,
            1.0,
        ],
        1.0,
    );
    let root = claim_cases("claim-shard", &ratios, Claims::Speed);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, &ratios);
    let frozen: Value = serde_json::from_str(FROZEN_PLATFORM_G).unwrap();
    for key in ["versus", "skipped"] {
        record[key] = frozen[key].clone();
    }
    record["schema"] = json!(5);
    for (outcome, filter) in [
        ("shard", json!(["input"])),
        ("shard", Value::Null),
        ("pass", json!(["input"])),
        ("pass", json!([])),
        ("pass", json!("input")),
        ("pass", json!({ "input": true })),
    ] {
        record["outcome"] = json!(outcome);
        record["filter"] = filter.clone();
        write(&root, RECORD, &record.to_string());
        let proof = verify(
            &root,
            Tier::Claim,
            &root.join("target/benchmarks/claim"),
            UNIX_EPOCH,
            Some("5_e"),
        );
        let refused = format!(
            "claim: 5_e record says {outcome} with the filter {filter}; only the node tier runs a filtered or candidate-table shard"
        );
        assert!(has(&proof, &refused), "{proof:?}");
        assert!(!collected(&root, &record).is_empty());
    }
}

const SOLO: &str = "target/benchmarks/claim/4_d.json";
const PINNED_RSS_EXPONENT: f64 = 1.006_068_782_982_418_4;
const PLATFORM_RSS_EXPONENT: f64 = 1.006_068_782_982_418_2;

fn sha256(text: &str) -> String {
    crate::harness::hex(&Sha256::digest(text.as_bytes()))
}

fn solo(name: &str, schema: u64, rss: &[(&str, u64)], exponent: f64) -> (Tree, Value) {
    let root = cases(name);
    let head = commit(&root, "head");
    solo_memory_case(&root, &head);
    commit(&root, "solo case");
    let mut record: Value = serde_json::from_str(&read(&root, SOLO)).unwrap();
    for &(input, bytes) in rss {
        let block = speed_block(&mut record, "orbitar", input);
        block["peak_rss_bytes"] = json!(vec![bytes; 5]);
        block["median_peak_rss_bytes"] = json!(bytes as f64);
    }
    record["schema"] = json!(schema);
    record["metrics"]["rss_exponent"] = json!(exponent);
    let record = summed(&root, record);
    write(&root, SOLO, &record.to_string());
    (root, record)
}

fn solo_proof(root: &Tree) -> Vec<String> {
    let dir = root.join("target/benchmarks/claim");
    verify(root, Tier::Claim, &dir, UNIX_EPOCH, Some("4_d"))
}

fn bound(root: &Tree, record: &mut Value, key: &str, limit: f64) {
    let case = read(root, "benchmarks/4_d/case.toml");
    let line = format!("{key} = {limit:?}\n");
    let case = match case.find(&format!("{key} = ")) {
        Some(at) => {
            let end = at + case[at..].find('\n').unwrap() + 1;
            format!("{}{line}{}", &case[..at], &case[end..])
        }
        None => format!("{case}{line}"),
    };
    write(root, "benchmarks/4_d/case.toml", &case);
    commit(root, key);
    record["tolerance"][key] = json!(limit);
}

fn pin_kept_row(root: &Tree, was: &Value, is: &Value, run: &str) {
    let (was, is) = (was.to_string(), is.to_string());
    let pinned = read(root, "benchmarks/RECORDS.jsonl");
    write(root, "benchmarks/RECORDS.jsonl", &pinned.replace(&was, &is));
    let mut results = (read(root, "benchmarks/RESULTS.toml"))
        .replace(&sha256(&was), &sha256(&is))
        .replace("run = \"claim\"", &format!("run = \"{run}\""));
    if run != "claim" {
        let table = ["\n[case.claim", "\n[[case.claim"].map(|header| results.find(header));
        results.truncate(table.into_iter().flatten().min().unwrap() + 1);
    }
    write(root, "benchmarks/RESULTS.toml", &results);
}

fn kept_row_refused(root: &Tree, was: &Value, is: &Value, run: &str) -> Vec<String> {
    pin_kept_row(root, was, is, run);
    let found = s11(root);
    assert!(
        has(
            &found,
            "4_d: its record in benchmarks/RECORDS.jsonl is refused: "
        ),
        "{found:?}"
    );
    found
}

fn node_collect(root: &Tree) -> Vec<String> {
    let head = commit(root, "a node run");
    let node = super::record("2_b", "node", &head, false, "pass", r#"{"e_error":0.5}"#);
    write(root, "target/benchmarks/node/2_b.json", &node);
    let results = read(root, "benchmarks/RESULTS.toml");
    let found = lever(&["results", "collect", "--tier", "node"], root);
    assert_eq!(read(root, "benchmarks/RESULTS.toml"), results);
    found
}

fn boundary(name: &str) -> (Tree, Value, Value) {
    let (root, honest) = solo(name, 5, &[("d", 6_454_071_100)], PINNED_RSS_EXPONENT);
    assert_eq!(lever(&["results", "collect"], &root), Vec::<String>::new());
    assert!(lever(&["results", "render"], &root).is_empty());
    assert_eq!(s11(&root), Vec::<String>::new());
    let mut forged = honest.clone();
    bound(
        &root,
        &mut forged,
        "rss_exponent_max",
        PLATFORM_RSS_EXPONENT,
    );
    forged["metrics"]["rss_exponent"] = json!(PLATFORM_RSS_EXPONENT);
    (root, honest, forged)
}

#[test]
fn a_schema_5_memory_claim_publishes_only_the_rss_exponent_its_blocks_give_to_the_last_bit() {
    let (root, honest, forged) = boundary("claim-rss-ulp");
    let mut tight = forged.clone();
    tight["metrics"]["rss_exponent"] = json!(PINNED_RSS_EXPONENT);
    let refused = "the record's metrics.rss_exponent is 1.0060687829824182, but its speed blocks give 1.0060687829824184";
    let results = read(&root, "benchmarks/RESULTS.toml");
    for (record, why) in [
        (
            &tight,
            "its speed blocks fail the case's reserved bounds: rss_exponent = 1.0060687829824184e0 > 1.0060687829824182e0",
        ),
        (&forged, refused),
    ] {
        write(&root, SOLO, &record.to_string());
        let found = lever(&["results", "collect"], &root);
        assert!(has(&found, why), "{why}: {found:?}");
        assert!(has(&solo_proof(&root), why), "{why}");
        assert_eq!(read(&root, "benchmarks/RESULTS.toml"), results);
    }
    assert!(has(
        &kept_row_refused(&root, &honest, &forged, "claim"),
        refused
    ));
}

#[test]
fn a_claim_case_record_under_a_lower_run_tier_is_refused_before_any_replay() {
    let (root, honest, mut forged) = boundary("claim-under-push");
    forged["tier"] = json!("push");
    std::fs::remove_file(root.join(SOLO)).unwrap();
    write(
        &root,
        "target/benchmarks/push/4_d.json",
        &forged.to_string(),
    );
    let refused = "4_d is a claim case, which a push run does not cover";
    let found = lever(&["results", "collect"], &root);
    assert!(has(&found, refused), "{found:?}");
    assert!(has(
        &kept_row_refused(&root, &honest, &forged, "push"),
        refused
    ));
}

#[test]
fn a_schema_5_pass_with_a_reserved_bound_its_blocks_cannot_give_is_refused() {
    let (root, honest) = solo("claim-no-series", 5, &[], 1.0);
    assert_eq!(lever(&["results", "collect"], &root), Vec::<String>::new());
    let mut forged = honest.clone();
    bound(&root, &mut forged, "pss_exponent_qe_max", 0.5);
    forged["metrics"]["pss_exponent_qe"] = json!(0.25);
    write(&root, SOLO, &forged.to_string());
    let refused = "metric pss_exponent_qe missing for [tolerance].pss_exponent_qe_max";
    assert!(has(&lever(&["results", "collect"], &root), refused));
    assert!(has(&solo_proof(&root), refused));
    assert!(has(
        &kept_row_refused(&root, &honest, &forged, "claim"),
        refused
    ));
}

#[test]
fn a_schema_5_replay_tells_a_negative_zero_from_a_positive_one() {
    let rss = [("c", 6_400_000_000), ("d", 6_400_000_000)];
    let (root, honest) = solo("claim-signed-zero", 5, &rss, 0.0);
    assert_eq!(lever(&["results", "collect"], &root), Vec::<String>::new());
    let mut forged = honest.clone();
    forged["metrics"]["rss_exponent"] = json!(-0.0);
    write(&root, SOLO, &forged.to_string());
    let refused = "the record's metrics.rss_exponent is -0.0, but its speed blocks give 0.0";
    assert!(has(&lever(&["results", "collect"], &root), refused));
    assert!(has(&solo_proof(&root), refused));
    assert!(has(
        &kept_row_refused(&root, &honest, &forged, "claim"),
        refused
    ));
}

const KEPT_PUSH_REFUSED: &str = "results: benchmarks/RESULTS.toml: 4_d: its kept record in benchmarks/RECORDS.jsonl is refused: 4_d is a claim case, which a push run does not cover";

#[test]
fn a_later_collection_refuses_a_kept_push_row_of_a_claim_case() {
    let (root, honest, mut forged) = boundary("claim-kept-push");
    forged["tier"] = json!("push");
    pin_kept_row(&root, &honest, &forged, "push");
    let found = node_collect(&root);
    assert!(has(&found, KEPT_PUSH_REFUSED), "{found:?}");
}

#[test]
fn a_later_collection_refuses_a_kept_push_row_whose_case_moved_to_claim() {
    let root = cases("claim-moved");
    let head = commit(&root, "head");
    super::push_records(&root, &head);
    assert!(lever(&["results", "collect"], &root).is_empty());
    solo_memory_case(&root, &head);
    std::fs::remove_file(root.join(SOLO)).unwrap();
    let found = node_collect(&root);
    assert!(has(&found, KEPT_PUSH_REFUSED), "{found:?}");
    assert!(!has(&found, "1_a"), "{found:?}");
}

fn ran_on(record: &mut Value, input: &str, text: &str) {
    let sha = crate::harness::hex(&Sha256::digest(text.as_bytes()));
    for code in ["qe", "abinit"] {
        speed_block(record, code, input)["reuse_key"]["identity"]["input_sha256"] = json!(sha);
    }
}

fn wall_label(name: &str, after_run: Option<&str>, held_out_stop: bool) -> String {
    let cells = &steady([1.25; 5], 1.25);
    let root = claim_cases(name, cells, Claims::SpeedM4);
    let stop = |ha: &str| format!("\n[scf]\nenergy_tolerance_ha = {ha}\n");
    let declared: Vec<(&str, String)> = (cells.iter())
        .filter(|c| c.base.is_none())
        .enumerate()
        .map(|(i, c)| {
            let text = read(&root, &path(c.input));
            (c.input, format!("{text}{}{}", "\n".repeat(i), stop("1e-9")))
        })
        .collect();
    for (input, text) in &declared {
        write(&root, &path(input), text);
    }
    let head = commit(&root, "head");
    let mut record = measured_record(&head, cells);
    for (input, text) in &declared {
        ran_on(&mut record, input, text);
    }
    for b in (record["speed"].as_array_mut().unwrap().iter_mut())
        .filter(|b| held_out_stop && b["input"] == "held-out-b")
    {
        b["timed_stop_ha"] = json!(1e-9);
        b["timed_stop_source"] = json!("the input's scf.energy_tolerance_ha");
    }
    let record = summed(&root, record);
    if let Some(ha) = after_run {
        for (input, text) in &declared {
            write(&root, &path(input), &text.replace(&stop("1e-9"), &stop(ha)));
        }
        commit(&root, "relocked inputs");
    }
    assert!(record["versus"][0].get("g_wall").is_none(), "{record}");
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    let results = read(&root, "benchmarks/RESULTS.toml");
    for line in [
        "\ng_wall = ",
        "\nwall_s_rival = ",
        "\nwall_s_orbitar = ",
        "\nwall_ratio = ",
    ] {
        assert!(results.contains(line), "{line}: {results}");
    }
    let label = results.split_once("\ng_wall_stop = ").expect(&results).1;
    label.lines().next().unwrap().to_owned()
}

#[test]
fn an_old_record_labels_its_wall_to_exit_ratios_with_the_stop_that_its_own_input_hashes_prove() {
    let label = wall_label("claim-wall", None, true);
    assert_eq!(label, "\"nominal 1e-9 Ha stop for every code\"");
}

#[test]
fn an_input_relocked_after_an_old_record_ran_leaves_its_wall_label_without_a_number() {
    let label = wall_label("claim-wall-relocked", Some("1e-8"), true);
    assert_eq!(label, "\"nominal stop for every code\"");
}

#[test]
fn a_held_out_block_of_an_old_record_leaves_its_wall_label_without_a_number() {
    let label = wall_label("claim-wall-held", None, false);
    assert_eq!(label, "\"nominal stop for every code\"");
}

#[test]
fn a_current_record_must_carry_the_wall_fields_that_its_samples_give() {
    let ratios = steady([1.25; 5], 1.25);
    let root = claim_cases("claim-wall-current", &ratios, Claims::SpeedM4);
    let head = commit(&root, "head");
    let mut measured = measured_record(&head, &ratios);
    measured["schema"] = json!(6);
    let record = summed(&root, measured);
    assert!(record["versus"][0]["g_wall"].is_number(), "{record}");
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    let mut stripped = record.clone();
    stripped["versus"][0]
        .as_object_mut()
        .unwrap()
        .remove("g_wall");
    assert!(!collected(&root, &stripped).is_empty());
}

#[test]
fn a_record_whose_codes_ran_at_different_stops_names_each_stop_in_its_wall_label() {
    let ratios = steady([1.25; 5], 1.25);
    let root = claim_cases("claim-wall-stops", &ratios, Claims::SpeedM4);
    let head = commit(&root, "head");
    let mut measured = measured_record(&head, &ratios);
    measured["schema"] = json!(6);
    for b in measured["speed"].as_array_mut().unwrap() {
        let ha = if b["code"] == "qe" { 1e-8 } else { 1e-9 };
        b["timed_stop_ha"] = json!(ha);
        b["timed_stop_source"] = json!("the input's scf.energy_tolerance_ha");
    }
    let record = summed(&root, measured);
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    let results = read(&root, "benchmarks/RESULTS.toml");
    let each = "g_wall_stop = \"1e-9 Ha from the input's scf.energy_tolerance_ha; \
                1e-8 Ha from the input's scf.energy_tolerance_ha\"";
    let one = "g_wall_stop = \"nominal 1e-9 Ha stop for every code\"";
    assert!(results.contains(each) && results.contains(one), "{results}");
}

fn frozen_stop_record(name: &str, criterion: fn(&str) -> &'static str) -> (Tree, Value) {
    let ratios = steady([1.25; 5], 1.25);
    let root = claim_cases(name, &ratios, Claims::SpeedM4);
    let head = commit(&root, "head");
    let mut measured = measured_record(&head, &ratios);
    measured["schema"] = json!(6);
    for b in measured["speed"].as_array_mut().unwrap() {
        let code = b["code"].as_str().unwrap().to_owned();
        b["timed_stop"] = json!(if code == "qe" { 2e-8 } else { 1e-8 });
        b["timed_criterion"] = json!(criterion(&code));
        b["timed_stop_source"] = json!("TUNED.toml timed_stop");
        let warm = usize::from(b["warmup"]["t_delta_s"].is_f64());
        let runs = b["t_delta_s"].as_array().unwrap().len() + warm;
        let atoms = b["atoms"].as_f64().unwrap();
        b["e_ref_shift_ha"] = json!(-E_REF_SHIFT_HA);
        let mut row = passing_exit();
        row["energy_scatter_ha_per_atom"] = json!(E_REF_SHIFT_HA / atoms);
        match code.as_str() {
            "orbitar" => b["reference_stop"] = json!(1e-10),
            _ => b["pressure_reference"] = pressure_pair(&code),
        }
        b["exit_checks"] = json!(vec![row; runs]);
    }
    let record = summed(&root, measured);
    (root, record)
}

const E_REF_SHIFT_HA: f64 = 2e-8;
const PAIR_CHANGE_GPA: f64 = 1e-3;

fn pressure_pair(code: &str) -> Value {
    let resolution = [[1e-15_f64; 3]; 3];
    let sample = |stop: f64, p: f64| {
        let mut sample = json!({
            "steps": 4, "energy_ha": -2.0,
            "stress_gpa": [[-p, 0.0, 0.0], [0.0, -p, 0.0], [0.0, 0.0, -p]],
            "resolution_gpa": resolution, "moments": [],
            "deck_sha256": "a".repeat(64), "output_sha256": "b".repeat(64),
        });
        match code {
            "abinit" => {
                sample["tolvrs"] = json!(stop);
                sample["residual"] = json!(stop / 2.0);
            }
            _ => sample["stop_ha"] = json!(stop),
        }
        sample
    };
    json!({
        "policy": 1, "budget_gpa": 0.0025,
        "coarse": sample(1e-12, 0.101), "tight": sample(1e-13, 0.1),
        "pressure_change_gpa": PAIR_CHANGE_GPA, "max_component_change_gpa": PAIR_CHANGE_GPA,
    })
}

fn passing_exit() -> Value {
    json!({
        "energy_change_ha_per_atom": 1e-8,
        "energy_resolution_ha_per_atom": 0.0,
        "energy_scatter_ha_per_atom": 1e-8,
        "energy_bound_ha_per_atom": 1e-2 * (1e-4 / 27.211_386_245_988),
        "pressure_change_gpa": 1e-3,
        "pressure_resolution_gpa": 1e-4,
        "pressure_scatter_gpa": PAIR_CHANGE_GPA,
        "pressure_bound_gpa": 0.002_500_000_000_000_000_5,
        "passes": true,
    })
}

fn frozen_stop_findings(name: &str, damage: impl Fn(&mut Value)) -> Vec<String> {
    let (root, mut record) = frozen_stop_record(name, own_criterion);
    for b in (record["speed"].as_array_mut().unwrap().iter_mut()).filter(|b| b["code"] == "qe") {
        damage(b);
    }
    collected(&root, &record)
}

fn own_criterion(code: &str) -> &'static str {
    match code {
        "orbitar" => "energy_tolerance_ha",
        "qe" => "conv_thr",
        _ => "tolvrs",
    }
}

#[test]
fn a_record_of_frozen_stops_names_each_stops_criterion_in_its_wall_label() {
    let (root, record) = frozen_stop_record("claim-wall-frozen", own_criterion);
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    let results = read(&root, "benchmarks/RESULTS.toml");
    assert!(
        results.contains("g_wall_stop = \"1e-8 Ha energy_tolerance_ha from TUNED.toml timed_stop; 1e-8 tolvrs from TUNED.toml timed_stop\""),
        "{results}"
    );
    let label = results.split_once("\ng_wall_stop = ").expect(&results).1;
    let label = label.lines().next().unwrap();
    assert_eq!(
        label,
        "\"1e-8 Ha energy_tolerance_ha from TUNED.toml timed_stop; 2e-8 Ry conv_thr from TUNED.toml timed_stop\"",
        "{results}"
    );
}

#[test]
fn a_frozen_stop_on_another_codes_criterion_is_refused() {
    let (root, mut record) = frozen_stop_record("claim-wall-foreign", own_criterion);
    for b in (record["speed"].as_array_mut().unwrap().iter_mut()).filter(|b| b["code"] == "qe") {
        b["timed_criterion"] = json!("tolvrs");
    }
    let findings = collected(&root, &record);
    assert!(
        findings.iter().any(|f| f.contains(
            "a TUNED.toml timed stop on tolvrs, but its code's timed criterion is conv_thr"
        )),
        "{findings:?}"
    );
}

#[test]
fn a_frozen_stop_without_its_criterion_is_refused() {
    let (root, mut record) = frozen_stop_record("claim-wall-bare", own_criterion);
    for b in record["speed"].as_array_mut().unwrap() {
        b.as_object_mut().unwrap().remove("timed_criterion");
    }
    let findings = collected(&root, &record);
    assert!(
        findings.iter().any(|f| f.contains(
            "a TUNED.toml timed stop on no criterion, but its code's timed criterion is"
        )),
        "{findings:?}"
    );
}

#[test]
fn a_frozen_stop_record_with_an_exit_check_short_of_its_runs_is_refused() {
    for (name, dropped) in [("claim-exit-none", usize::MAX), ("claim-exit-short", 1)] {
        let findings = frozen_stop_findings(name, |b| {
            let rows = b["exit_checks"].as_array_mut().unwrap();
            rows.truncate(rows.len().saturating_sub(dropped));
        });
        assert!(
            findings.iter().any(|f| f.contains("exit checks for")
                && f.contains("runs to accuracy at a TUNED.toml stop")),
            "{name}: {findings:?}"
        );
    }
}

fn refused_for_its_numbers(name: &str, damage: impl Fn(&mut Value)) {
    let findings = frozen_stop_findings(name, |b| damage(&mut b["exit_checks"][0]));
    assert!(
        findings
            .iter()
            .any(|f| f.contains("an exit check that its own numbers do not pass")),
        "{name}: {findings:?}"
    );
}

fn pair_start_findings(name: &str, code: &str, start: impl Fn(&mut Value)) -> Vec<String> {
    let (root, mut record) = frozen_stop_record(name, own_criterion);
    for b in (record["speed"].as_array_mut().unwrap().iter_mut()).filter(|b| b["code"] == code) {
        start(b);
    }
    collected(&root, &record)
}

#[test]
fn a_frozen_stop_record_whose_qe_pair_starts_at_its_frozen_stop_collects() {
    let findings = pair_start_findings("claim-pair-at-stop", "qe", |b| {
        b["pressure_reference"]["coarse"]["stop_ha"] = json!(1e-8);
        b["pressure_reference"]["tight"]["stop_ha"] = json!(1e-9);
    });
    assert_eq!(findings, Vec::<String>::new());
}

type PairStart = fn(&mut Value);

#[test]
fn a_frozen_stop_record_whose_pressure_pair_starts_looser_than_its_stop_is_refused() {
    let looser: [(&str, PairStart); 4] = [
        ("qe", |b| {
            b["pressure_reference"]["coarse"]["stop_ha"] = json!(1.5e-8);
            b["pressure_reference"]["tight"]["stop_ha"] = json!(1.5e-9);
        }),
        ("abinit", |b| {
            b["pressure_reference"]["coarse"]["tolvrs"] = json!(1e-7);
            b["pressure_reference"]["tight"]["tolvrs"] = json!(1e-8);
        }),
        ("orbitar", |b| b["reference_stop"] = json!(1e-7)),
        ("orbitar", |b| {
            b.as_object_mut().unwrap().remove("reference_stop");
        }),
    ];
    for (i, (code, start)) in looser.into_iter().enumerate() {
        let findings = pair_start_findings(&format!("claim-pair-looser-{i}"), code, start);
        assert!(
            findings.iter().any(|f| f
                .contains("exit checks against a pressure pair that starts at")
                && f.contains("not at or below its frozen stop")),
            "{code}: {findings:?}"
        );
    }
}

#[test]
fn a_failed_claim_record_keeps_its_missed_exit_row_and_collects_as_fail() {
    let (root, mut record) = frozen_stop_record("claim-exit-failed", own_criterion);
    record["outcome"] = json!("fail");
    record["failures"] =
        json!(["timing: harness: frozen stop for qe misses on input at 8 threads"]);
    for b in (record["speed"].as_array_mut().unwrap().iter_mut()).filter(|b| b["code"] == "qe") {
        let mut missed = b["exit_checks"][0].clone();
        missed["energy_change_ha_per_atom"] = json!(1.0);
        missed["passes"] = json!(false);
        b["exit_checks"].as_array_mut().unwrap().push(missed);
    }
    assert_eq!(collected(&root, &record), Vec::<String>::new());
    let results = read(&root, "benchmarks/RESULTS.toml");
    assert!(results.contains("outcome = \"fail\""), "{results}");
}

#[test]
fn a_frozen_stop_record_whose_exit_check_misses_is_refused() {
    refused_for_its_numbers("claim-exit-missed", |row| {
        row["energy_change_ha_per_atom"] = json!(1.0);
        row["passes"] = json!(false);
    });
}

#[test]
fn a_frozen_stop_record_whose_exit_check_passes_against_its_numbers_is_refused() {
    refused_for_its_numbers("claim-exit-contradicted", |row| {
        row["pressure_change_gpa"] = json!(5.0)
    });
}

#[test]
fn a_frozen_stop_record_whose_exit_check_fails_against_its_numbers_is_refused() {
    refused_for_its_numbers("claim-exit-false", |row| row["passes"] = json!(false));
}

#[test]
fn a_frozen_stop_record_whose_exit_check_loosens_the_energy_bound_is_refused() {
    for outcome in ["pass", "fail"] {
        let (root, mut record) = frozen_stop_record("claim-exit-loose-bound", own_criterion);
        if outcome == "fail" {
            record["outcome"] = json!("fail");
            record["failures"] = json!(["timing: harness: frozen stop for qe misses"]);
        }
        for b in (record["speed"].as_array_mut().unwrap().iter_mut()).filter(|b| b["code"] == "qe")
        {
            b["exit_checks"][0]["energy_bound_ha_per_atom"] = json!(1.0);
        }
        let findings = collected(&root, &record);
        assert!(
            findings
                .iter()
                .any(|f| f
                    .contains("an exit check on a 1e0 Ha per atom energy bound, but SHARE · δ is")),
            "{outcome}: {findings:?}"
        );
    }
}

#[test]
fn a_frozen_stop_record_whose_exit_check_holds_a_negative_term_is_refused() {
    refused_for_its_numbers("claim-exit-negative", |row| {
        row["energy_change_ha_per_atom"] = json!(1.0);
        row["energy_resolution_ha_per_atom"] = json!(-1.0);
    });
}

#[test]
fn a_frozen_stop_record_whose_exit_check_drops_its_blocks_e_ref_shift_is_refused() {
    let findings = frozen_stop_findings("claim-exit-shift", |b| {
        b["exit_checks"][0]["energy_scatter_ha_per_atom"] = json!(0.0)
    });
    assert!(
        findings.iter().any(|f| f.contains(
            "an exit check whose E_ref scatter 0e0 Ha per atom is not its block's E_ref shift per atom"
        )),
        "{findings:?}"
    );
}

#[test]
fn a_frozen_stop_record_whose_rival_exit_check_drops_its_pair_change_is_refused() {
    let findings = frozen_stop_findings("claim-exit-pair", |b| {
        b["exit_checks"][0]["pressure_scatter_gpa"] = json!(0.0)
    });
    assert!(
        findings.iter().any(|f| f.contains(
            "an exit check whose pressure scatter 0e0 GPa is not its block's pressure pair change"
        )),
        "{findings:?}"
    );
}

#[test]
fn a_measured_warm_up_at_a_frozen_stop_needs_its_own_exit_check() {
    let warm = |b: &mut Value| {
        let (t, wall) = (b["t_delta_s"][0].clone(), b["wall_s"][0].clone());
        b["warmup"] = json!({ "t_delta_s": t, "wall_s": wall, "steps": 9 });
    };
    let with_row = frozen_stop_findings("claim-exit-warm", |b| {
        warm(b);
        let row = b["exit_checks"][0].clone();
        b["exit_checks"].as_array_mut().unwrap().push(row);
    });
    assert_eq!(with_row, Vec::<String>::new());
    let without = frozen_stop_findings("claim-exit-warm-missing", warm);
    assert!(
        without
            .iter()
            .any(|f| f.contains("5 exit checks for 6 runs to accuracy")),
        "{without:?}"
    );
}

#[test]
fn a_tuned_stop_record_without_its_stop_value_is_refused() {
    let findings = frozen_stop_findings("claim-exit-no-value", |b| {
        b.as_object_mut().unwrap().remove("timed_stop");
    });
    assert!(
        findings
            .iter()
            .any(|f| f.contains("a TUNED.toml timed stop on conv_thr without its value")),
        "{findings:?}"
    );
}

#[test]
fn a_record_that_freezes_some_codes_stops_and_not_others_is_refused() {
    let findings = frozen_stop_findings("claim-exit-mixed", |b| {
        b["timed_stop"] = json!(1e-3);
        b["timed_stop_source"] = json!("the input's scf.energy_tolerance_ha");
        let fields = b.as_object_mut().unwrap();
        for key in ["timed_criterion", "exit_checks"] {
            fields.remove(key);
        }
    });
    assert!(
        findings
            .iter()
            .any(|f| f.contains("but not for qe")
                && f.contains("every block holds one, or none does")),
        "{findings:?}"
    );
}

#[test]
fn a_frozen_stop_record_whose_exit_check_loosens_the_pressure_budget_is_refused() {
    let findings = frozen_stop_findings("claim-exit-pressure-bound", |b| {
        for row in b["exit_checks"].as_array_mut().unwrap() {
            row["pressure_bound_gpa"] = json!(0.25);
        }
    });
    assert!(
        findings.iter().any(|f| f.contains(
            "an exit check on a 2.5e-1 GPa pressure bound, but benchmarks/RIVALS.toml's pressure budget is"
        )),
        "{findings:?}"
    );
}

#[test]
fn an_input_stop_record_that_holds_exit_checks_is_refused() {
    let findings = frozen_stop_findings("claim-exit-input-stop", |b| {
        b["timed_stop_source"] = json!("the input's scf.energy_tolerance_ha");
        b.as_object_mut().unwrap().remove("timed_criterion");
    });
    assert!(
        findings
            .iter()
            .any(|f| f.contains("exit checks without a TUNED.toml timed stop")),
        "{findings:?}"
    );
}

#[test]
fn a_timed_criterion_without_a_tuned_stop_is_refused() {
    let findings = frozen_stop_findings("claim-criterion-input-stop", |b| {
        b["timed_stop_source"] = json!("the input's scf.energy_tolerance_ha");
        b.as_object_mut().unwrap().remove("exit_checks");
    });
    assert!(
        findings
            .iter()
            .any(|f| f.contains("a timed criterion conv_thr without a TUNED.toml timed stop")),
        "{findings:?}"
    );
}
