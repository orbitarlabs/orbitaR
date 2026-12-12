use super::scf::{input, synthetic};
use crate::{synthetic_draft_on, with_core_kinetic};
use orbitar::io::{read_spec, to_json};
use orbitar::ks::{Failure, run};
use orbitar::paw::{Dataset, RadialGrid};
use serde_json::{Value, json};

const TIMINGS: [&str; 2] = ["/profile/seconds", "/profile/steps/*/elapsed_seconds"];

const FIVE_KPOINTS: &str = "list = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [0.25, 0.0, 0.0], [0.0, 0.25, 0.5], [0.1, 0.2, 0.3]]";

const THREE_KPOINTS: &str = "list = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [0.1, 0.2, 0.3]]";

const TWO: [[f64; 3]; 2] = [[0.1, 0.2, 0.3], [0.62, 0.55, 0.83]];

const SPIN: &str = "\n[spin]\nmoments = [1.5, -1.0]\n";

const PARALLEL_SPINS: &str =
    "\n[spin]\nmoments = [1.0, 1.0]\n\n[scf]\nenergy_tolerance_ha = 1e-5\n";

const R2SCAN: &str = "\n[xc]\nfunctional = \"r2scan\"\n";

const FORCES_AND_STRESS: &str = "\n[outputs]\nforces = true\nstress = true\n";

type Datasets = fn(u8) -> Result<Dataset, Failure>;

fn coarse_meta(z: u8) -> Result<Dataset, Failure> {
    assert_eq!(z, 6, "only carbon is asked for");
    let grid = RadialGrid::logarithmic(1e-3, 0.03, 334).unwrap();
    Ok(Dataset::try_from(with_core_kinetic(synthetic_draft_on(grid))).unwrap())
}

fn without(value: &mut Value, path: &[&str]) {
    match path {
        [] => {}
        [last] => {
            value.as_object_mut().map(|fields| fields.remove(*last));
        }
        ["*", rest @ ..] => {
            for item in value.as_array_mut().into_iter().flatten() {
                without(item, rest);
            }
        }
        [key, rest @ ..] => {
            if let Some(inner) = value.get_mut(*key) {
                without(inner, rest);
            }
        }
    }
}

fn without_timings(mut outcome: Value) -> Value {
    for path in TIMINGS {
        let steps: Vec<&str> = path.split('/').skip(1).collect();
        without(&mut outcome, &steps);
    }
    outcome
}

fn outcome_at(threads: usize, kpoints: &str, extra: &str, datasets: Datasets) -> Value {
    let text = input(&TWO, &format!("{extra}\n[parallel]\nthreads = {threads}\n"))
        .replace("list = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0]]", kpoints);
    let outcome = run(&read_spec(&text).unwrap(), datasets, |_, _| {}).unwrap();
    without_timings(serde_json::from_str(&to_json(&outcome)).unwrap())
}

fn the_outcome_is_the_same_at_every_thread_count(kpoints: &str, extra: &str, datasets: Datasets) {
    let every = std::thread::available_parallelism().unwrap().get();
    let one = outcome_at(1, kpoints, extra, datasets);
    let count = kpoints.matches("], [").count() + 1;
    assert_eq!(
        one["kpoints_fractional"].as_array().map(Vec::len),
        Some(count)
    );
    for threads in [3, every] {
        assert!(
            outcome_at(threads, kpoints, extra, datasets) == one,
            "{extra:?}: 1 and {threads} threads give other outcomes"
        );
    }
}

#[test]
fn removing_the_timings_keeps_every_other_field() {
    let outcome = json!({
        "energies": {"free_ha": -1.5},
        "profile": {
            "seconds": {"bands": 0.25},
            "steps": [{"step": 1, "elapsed_seconds": 0.5}, {"step": 2, "elapsed_seconds": 0.75}],
            "h_columns": 40
        }
    });
    let kept = json!({
        "energies": {"free_ha": -1.5},
        "profile": {"steps": [{"step": 1}, {"step": 2}], "h_columns": 40}
    });
    assert_eq!(without_timings(outcome), kept);
}

#[test]
fn a_pbe_spin_cell_has_the_same_outcome_forces_and_stress_at_every_thread_count() {
    the_outcome_is_the_same_at_every_thread_count(
        FIVE_KPOINTS,
        &format!("{SPIN}{FORCES_AND_STRESS}"),
        synthetic,
    );
}

#[test]
fn an_r2scan_cell_has_the_same_outcome_forces_and_stress_at_every_thread_count() {
    the_outcome_is_the_same_at_every_thread_count(
        FIVE_KPOINTS,
        &format!("{R2SCAN}{FORCES_AND_STRESS}"),
        coarse_meta,
    );
}

#[test]
fn an_r2scan_spin_cell_has_the_same_outcome_at_every_thread_count() {
    the_outcome_is_the_same_at_every_thread_count(
        THREE_KPOINTS,
        &format!("{R2SCAN}{PARALLEL_SPINS}"),
        coarse_meta,
    );
}
