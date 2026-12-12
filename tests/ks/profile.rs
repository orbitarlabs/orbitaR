use super::scf::{ONE, input, solve, synthetic};
use orbitar::io::{read_spec, to_json};
use orbitar::ks::run;
use serde_json::Value;
use std::time::{Duration, Instant};

const PLANE_WAVES: [u64; 2] = [57, 60];
const H_COLUMNS_PER_DENSE_STEP: u64 = PLANE_WAVES[0] + PLANE_WAVES[1];

fn json(extra: &str, outputs: &str) -> Value {
    let text = format!("{extra}\n[outputs]\nprofile = true\n{outputs}");
    let outcome = solve(&input(&ONE, &text)).unwrap();
    serde_json::from_str(&to_json(&outcome)).unwrap()
}

fn dense() -> Value {
    json("\n[bands]\nsolver = \"dense\"\n", "")
}

fn steps(outcome: &Value) -> &Vec<Value> {
    outcome["profile"]["steps"].as_array().unwrap()
}

fn count(value: &Value) -> u64 {
    value.as_u64().unwrap()
}

#[test]
fn the_dense_test_cell_holds_57_and_60_plane_waves() {
    let outcome = dense();
    assert_eq!(outcome["basis_sizes"], serde_json::json!(PLANE_WAVES));
}

#[test]
fn a_dense_step_applies_h_once_per_plane_wave_of_each_kpoint() {
    for step in steps(&dense()) {
        assert_eq!(count(&step["h_columns"]), H_COLUMNS_PER_DENSE_STEP);
    }
}

#[test]
fn a_dense_step_applies_s_once_per_plane_wave_of_each_kpoint() {
    for step in steps(&dense()) {
        assert_eq!(count(&step["s_columns"]), H_COLUMNS_PER_DENSE_STEP);
    }
}

#[test]
fn a_dense_step_solves_one_rayleigh_ritz_problem_per_kpoint_at_its_plane_wave_count() {
    let [a, b] = PLANE_WAVES;
    let expected = serde_json::json!({
        "solves": 2,
        "dimension_max": b,
        "dimension_cubed_sum": a * a * a + b * b * b,
    });
    for step in steps(&dense()) {
        assert_eq!(step["rayleigh_ritz"], expected);
        assert_eq!(count(&step["eigensolver_iterations"]), 0);
    }
}

#[test]
fn a_dense_step_transforms_forward_once_per_h_column_and_once_for_the_output_density() {
    for step in steps(&dense()) {
        assert_eq!(
            count(&step["ffts"]["coarse"]["forward"]),
            H_COLUMNS_PER_DENSE_STEP + 1
        );
    }
}

#[test]
fn the_last_dense_step_transforms_inverse_per_h_column_first_order_term_and_occupied_band() {
    let outcome = dense();
    let occupied = (outcome["occupations"].as_array().unwrap().iter())
        .flat_map(|spin| spin.as_array().unwrap())
        .flat_map(|k| k.as_array().unwrap())
        .filter(|f| f.as_f64().unwrap() != 0.0)
        .count() as u64;
    let last = steps(&outcome).last().unwrap();
    assert_eq!(
        count(&last["ffts"]["coarse"]["inverse"]),
        H_COLUMNS_PER_DENSE_STEP + 1 + occupied
    );
}

#[test]
fn only_the_last_step_builds_a_second_potential_and_skips_mixing() {
    let outcome = dense();
    let (last, mixed) = steps(&outcome).split_last().unwrap();
    assert_eq!(count(&last["potential_builds"]), 2);
    assert_eq!(last["preconditioner"], Value::Null);
    for step in mixed {
        assert_eq!(count(&step["potential_builds"]), 1);
        assert_eq!(step["preconditioner"], "kerker");
    }
}

#[test]
fn a_dense_solve_times_its_eigensolve() {
    let outcome = dense();
    let seconds = &outcome["profile"]["seconds"]["band_tasks"]["eigensolve"];
    assert!(seconds.as_f64().unwrap() > 0.0);
}

#[test]
fn a_lobpcg_step_applies_s_to_as_many_columns_as_h() {
    let outcome = json("", "");
    for step in steps(&outcome) {
        assert!(count(&step["eigensolver_iterations"]) > 0);
        assert_eq!(step["s_columns"], step["h_columns"]);
    }
}

#[test]
fn forces_and_stress_each_rebuild_one_potential_after_the_last_step() {
    let outcome = json("", "forces = true\nstress = true\n");
    let finish = &outcome["profile"]["finish"];
    assert_eq!(count(&finish["potential_builds"]), 2);
    assert!(count(&finish["ffts"]["fine"]["forward"]) > 0);
    let plain = json("", "");
    assert_eq!(count(&plain["profile"]["finish"]["potential_builds"]), 0);
}

#[test]
fn the_total_adds_setup_steps_and_finish() {
    let outcome = json("", "forces = true\n");
    let profile = &outcome["profile"];
    let parts: Vec<&Value> = [&profile["setup"], &profile["finish"]]
        .into_iter()
        .chain(steps(&outcome))
        .collect();
    let at =
        |value: &Value, path: &[&str]| -> u64 { count(path.iter().fold(value, |v, key| &v[*key])) };
    let sum = |path: &[&str]| -> u64 { parts.iter().map(|p| at(p, path)).sum() };
    let total = &profile["total"];
    let paths: [&[&str]; 10] = [
        &["h_columns"],
        &["s_columns"],
        &["eigensolver_iterations"],
        &["density_evaluations"],
        &["potential_builds"],
        &["ffts", "coarse", "forward"],
        &["ffts", "coarse", "inverse"],
        &["ffts", "fine", "forward"],
        &["ffts", "fine", "inverse"],
        &["rayleigh_ritz", "solves"],
    ];
    for path in paths {
        assert_eq!(at(total, path), sum(path), "{path:?}");
    }
    assert!(count(&profile["setup"]["ffts"]["fine"]["inverse"]) > 0);
}

#[test]
fn the_total_names_each_transform_grid_once() {
    let outcome = dense();
    let total = &outcome["profile"]["total"]["ffts"];
    assert_eq!(total["coarse"]["grid"], serde_json::json!([10, 10, 10]));
    assert_eq!(total["fine"]["grid"], serde_json::json!([15, 15, 15]));
    assert_eq!(steps(&outcome)[0]["ffts"]["coarse"].get("grid"), None);
}

fn profiled(threads: usize) -> (Value, Vec<usize>, Duration) {
    let two = [[0.1, 0.2, 0.3], [0.6, 0.7, 0.8]];
    let extra = format!(
        "\n[outputs]\nprofile = true\nstep_energies = true\n\n[parallel]\nthreads = {threads}\n"
    );
    let mut reported = Vec::new();
    let spec = read_spec(&input(&two, &extra)).unwrap();
    let clock = Instant::now();
    let outcome = run(&spec, synthetic, |step, _| reported.push(step)).unwrap();
    let wall = clock.elapsed();
    (
        serde_json::from_str(&to_json(&outcome)).unwrap(),
        reported,
        wall,
    )
}

#[test]
fn profile_counts_do_not_depend_on_the_thread_count() {
    let deterministic = |threads| {
        let (mut outcome, _, _) = profiled(threads);
        let profile = &mut outcome["profile"];
        for step in profile["steps"].as_array_mut().unwrap() {
            step.as_object_mut().unwrap().remove("elapsed_seconds");
        }
        profile.as_object_mut().unwrap().remove("seconds");
        profile.clone()
    };
    assert_eq!(deterministic(1), deterministic(3));
}

#[test]
fn profile_steps_are_the_on_step_indices() {
    let (outcome, reported, _) = profiled(1);
    let steps: Vec<usize> = (steps(&outcome).iter())
        .map(|s| count(&s["step"]) as usize)
        .collect();
    assert_eq!(steps, reported);
}

#[test]
fn elapsed_seconds_from_solver_entry_rise_and_stay_within_the_run() {
    let (outcome, _, wall) = profiled(1);
    let elapsed: Vec<f64> = (steps(&outcome).iter())
        .map(|s| s["elapsed_seconds"].as_f64().unwrap())
        .collect();
    assert!(elapsed.is_sorted());
    assert!(elapsed[elapsed.len() - 1] <= wall.as_secs_f64());
}

#[test]
fn the_last_step_free_energy_is_the_outcome_free_energy() {
    let (outcome, _, _) = profiled(1);
    let last = steps(&outcome).last().unwrap();
    assert_eq!(last["free_energy_ha"], outcome["free_energy_ha"]);
}

#[test]
fn without_the_profile_key_the_outcome_has_no_profile() {
    let outcome = solve(&input(&ONE, "")).unwrap();
    assert!(outcome.profile().is_none());
    assert!(!to_json(&outcome).contains("profile"));
}
