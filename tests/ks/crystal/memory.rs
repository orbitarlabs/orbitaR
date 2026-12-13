use crate::io::checkpoint::{deck, fixture};
use crate::ks::storage::{budget_above_rss, isolated};
use crate::synthetic_draft;
use orbitar::io::read_spec;
use orbitar::ks::Failure;

#[test]
fn an_unusable_memory_budget_or_scratch_directory_fails_before_step_one() {
    let root = fixture("wavefunction-refused");
    let settings = |mib| {
        deck(&format!(
            "[bands]\ncount = 4\n[scf]\nmemory_budget_mib = {mib}\n"
        ))
    };
    for mib in ["0", "-1", "1.5"] {
        assert!(read_spec(&settings(mib)).is_err());
    }
    for (mib, reason) in [
        ("1", "geometry and workspace require"),
        ("65536", "directory"),
    ] {
        let mut spec = read_spec(&settings(mib)).unwrap();
        spec.set_run_directory(&root.join("datasets/C.xml"));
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
fn a_geometry_beyond_the_budget_is_refused_before_step_one_with_its_whole_need() {
    if !isolated() {
        return;
    }
    let budget = budget_above_rss(4);
    let text = deck(&format!(
        "[bands]\ncount = 9\n[scf]\nmemory_budget_mib = {budget}\n[parallel]\nthreads = 1\n"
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
    let Err(Failure::Invalid(message)) = result else {
        panic!("{result:?}");
    };
    let (_, need) = message
        .split_once("geometry and workspace require at least ")
        .unwrap_or_else(|| panic!("{message}"));
    let need: usize = need.split_once(" MiB").unwrap().0.parse().unwrap();
    assert!(need > budget, "{message}");
}

#[test]
fn the_plan_bounds_the_heap_that_a_budgeted_run_allocates() {
    if !isolated() {
        return;
    }
    let mesh = "mesh = [4, 4, 4]\nsymmetry = false";
    for (name, meta, settings) in [
        (
            "serial",
            false,
            "[bands]\ncount = 9\n[parallel]\nthreads = 1\n",
        ),
        (
            "pooled",
            false,
            "[bands]\ncount = 9\n[parallel]\nthreads = 4\n",
        ),
        (
            "spin",
            false,
            "[bands]\ncount = 9\n[parallel]\nthreads = 4\n[spin]\nmoments = [1.0]\n",
        ),
        (
            "r2scan",
            true,
            "[bands]\ncount = 9\n[parallel]\nthreads = 4\n[xc]\nfunctional = \"r2scan\"\n",
        ),
    ] {
        let root = fixture(&format!("heap-{name}"));
        let dataset = |_: u8| {
            let draft = if meta {
                crate::synthetic_meta_draft()
            } else {
                synthetic_draft()
            };
            Ok(draft.try_into().unwrap())
        };
        let spec = |mib: usize| {
            let text = deck(&format!(
                "{settings}[scf]\nmax_iterations = 2\nmemory_budget_mib = {mib}\n"
            ))
            .replace("list = [[0.0, 0.0, 0.0]]", mesh);
            let mut spec = read_spec(&text).unwrap();
            spec.set_run_directory(&root);
            spec
        };
        let mut mib = 1;
        let (grown, planned) = loop {
            let rss = memory_stats::memory_stats().unwrap().physical_mem as u128;
            let before = crate::HEAP.current_usage();
            crate::HEAP.reset_peak_usage();
            let run = orbitar::ks::run(&spec(mib), dataset, |_, _| {});
            let grown = (crate::HEAP.peak_usage() - before) as u128;
            match run {
                Err(Failure::Invalid(message)) => {
                    let (_, need) = (message.split_once("require at least "))
                        .unwrap_or_else(|| panic!("{name}: {message}"));
                    let need: usize = need.split_once(" MiB").unwrap().0.parse().unwrap();
                    assert!(mib < need + 16, "{name}: {message}");
                    mib = need.max(mib + 1);
                }
                Err(Failure::Unconverged(_)) => break (grown, ((mib as u128) << 20) - rss),
                other => panic!("{name}: {other:?}"),
            }
        };
        println!("heap {name}: grown {grown} planned {planned}");
        assert!(
            grown <= planned,
            "{name}: grew {grown} bytes, planned {planned}"
        );
    }
}
