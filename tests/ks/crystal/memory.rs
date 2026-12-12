use crate::io::checkpoint::{deck, fixture};
use crate::ks::storage::{budget_above_rss, isolated};
use crate::synthetic_draft;
use orbitar::io::read_spec;
use orbitar::ks::Failure;

#[test]
fn an_unusable_memory_budget_or_scratch_directory_fails_before_step_one() {
    let root = fixture("wavefunction-refused");
    let settings = |mib| deck(&format!("[scf]\nmemory_budget_mib = {mib}\n"));
    for mib in ["0", "-1", "1.5"] {
        assert!(read_spec(&settings(mib)).is_err());
    }
    for (mib, reason) in [("1", "geometry"), ("65536", "directory")] {
        let mut spec = read_spec(&settings(mib)).unwrap();
        spec.resolve_directory(&root.join("datasets/C.xml"));
        let mut steps = Vec::new();
        let result = orbitar::ks::run(
            &spec,
            |_| Ok(synthetic_draft().try_into().unwrap()),
            |step, _| steps.push(step),
        );
        assert!(steps.is_empty());
        assert!(
            matches!(result, Err(Failure::Invalid(message)) if message.contains("scf.memory_budget_mib") && message.to_lowercase().contains(reason))
        );
    }
}

#[test]
fn the_budget_requires_a_self_consistent_atomic_calculation() {
    let text = deck("[scf]\nmemory_budget_mib = 64\n[bands]\ncount = 3\n")
        .replace("species = [\"C\"]", "species = []")
        .replace(
            "positions_fractional = [[0.1, 0.2, 0.3]]",
            "positions_fractional = []",
        );
    let error = read_spec(&text).unwrap_err();
    assert!(
        error.contains("memory_budget_mib requires an SCF calculation"),
        "{error}"
    );
}

#[test]
fn accumulating_point_geometry_can_exhaust_a_budget_that_holds_the_grids() {
    if !isolated() {
        return;
    }
    let text = deck(&format!(
        "[scf]\nmemory_budget_mib = {}\n[parallel]\nthreads = 1\n",
        budget_above_rss(40)
    ))
    .replace(
        "list = [[0.0, 0.0, 0.0]]",
        "mesh = [20, 12, 10]\nsymmetry = false",
    );
    let spec = read_spec(&text).unwrap();
    let result = orbitar::ks::run(
        &spec,
        |_| Ok(synthetic_draft().try_into().unwrap()),
        |_, _| panic!("geometry refusal precedes step one"),
    );
    assert!(
        matches!(result,Err(Failure::Invalid(ref message)) if message.contains("k-point geometry")),
        "{result:?}"
    );
}

#[test]
fn the_meta_gga_budget_reserves_radial_and_angular_workspace_per_worker() {
    if !isolated() {
        return;
    }
    for threads in [1, 4] {
        let text = deck(&format!(
            "[scf]\nmemory_budget_mib = {}\nmax_iterations = 1\n[parallel]\nthreads = {threads}\n[xc]\nfunctional = \"r2scan\"\n[outputs]\nstep_energies = true\n",
            budget_above_rss(55)
        ));
        let mut spec = read_spec(&text).unwrap();
        spec.resolve_directory(&fixture("meta-sphere-budget"));
        let mut steps = Vec::new();
        let run = orbitar::ks::run(
            &spec,
            |_| Ok(crate::synthetic_meta_draft().try_into().unwrap()),
            |step, _| steps.push(step),
        );
        if threads == 1 {
            assert_eq!(steps, [1]);
            assert!(matches!(run, Err(Failure::Unconverged(_))));
        } else {
            assert!(steps.is_empty());
            assert!(
                matches!(run, Err(Failure::Invalid(reason)) if reason.contains("solver workspace"))
            );
        }
    }
}
