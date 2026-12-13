use super::orbitar;
use crate::io::checkpoint::deck;
use crate::io::paw_xml::xml;
use crate::io::run::directory;
use crate::{synthetic_draft, synthetic_meta_draft};
use orbitar::paw::DatasetDraft;
use std::path::{Path, PathBuf};

const SMEARED: &str = "[occupations]\nsmearing = \"fermi-dirac\"\nwidth_ha = 0.002\n";

struct Run {
    code: i32,
    stdout: String,
    steps: Vec<String>,
    plan: Option<String>,
    stderr: String,
}

fn fixture(name: &str, dataset: &DatasetDraft) -> PathBuf {
    directory(name, &[("datasets/C.xml", xml(dataset))])
}

fn input(settings: &str, mesh: [usize; 3]) -> String {
    deck(&format!("[outputs]\nstep_energies = true\n{settings}")).replace(
        "list = [[0.0, 0.0, 0.0]]",
        &format!("mesh = {mesh:?}\nsymmetry = false"),
    )
}

#[expect(
    clippy::disallowed_methods,
    reason = "run an input file from its own directory, as a user does"
)]
fn run(root: &Path, text: &str, mib: Option<usize>) -> Run {
    let budget = mib.map_or(String::new(), |n| format!("memory_budget_mib = {n}\n"));
    let path = root.join("input.toml");
    std::fs::write(&path, text.replace("[scf]\n", &format!("[scf]\n{budget}"))).unwrap();
    let (code, stdout, stderr) = orbitar(&["run", path.to_str().unwrap()], "");
    let lines = |prefix: &str| {
        (stderr.lines())
            .filter(|line| line.starts_with(prefix))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    Run {
        code,
        stdout,
        steps: lines("scf_step "),
        plan: lines("scf_memory_plan ").pop(),
        stderr,
    }
}

fn minimum(root: &Path, text: &str) -> usize {
    let refused = run(root, text, Some(1));
    assert_eq!(refused.code, 2, "{}", refused.stderr);
    assert!(refused.steps.is_empty());
    let (_, rest) = (refused.stderr)
        .split_once("geometry and workspace require at least ")
        .unwrap_or_else(|| panic!("{}", refused.stderr));
    rest.split_once(" MiB").unwrap().0.parse().unwrap()
}

fn same(budgeted: &Run, reference: &Run) {
    assert_eq!(budgeted.code, reference.code, "{}", budgeted.stderr);
    assert_eq!(budgeted.stdout, reference.stdout);
    assert_eq!(budgeted.steps, reference.steps);
    assert!(!reference.steps.is_empty());
    assert_eq!(reference.plan, None);
}

#[test]
fn the_printed_minimum_completes_the_run_and_changes_no_bit() {
    for (name, dataset, settings) in [
        (
            "smeared",
            synthetic_draft(),
            "[bands]\ncount = 9\n[parallel]\nthreads = 1\n",
        ),
        ("fixed", synthetic_draft(), "[parallel]\nthreads = 4\n"),
        (
            "r2scan",
            synthetic_meta_draft(),
            "[bands]\ncount = 9\n[parallel]\nthreads = 4\n[xc]\nfunctional = \"r2scan\"\n",
        ),
    ] {
        let root = fixture(&format!("budget-minimum-{name}"), &dataset);
        let mut text = input(&format!("{settings}[scf]\nmax_iterations = 3\n"), [4, 4, 4]);
        if name == "fixed" {
            assert!(text.contains(SMEARED));
            text = text.replace(SMEARED, "");
        }
        let reference = run(&root, &text, None);
        assert!([0, 4].contains(&reference.code), "{}", reference.stderr);
        let least = minimum(&root, &text);
        let budgeted = run(&root, &text, Some(least));
        same(&budgeted, &reference);
        assert!(budgeted.plan.is_some(), "{name}: {}", budgeted.stderr);
    }
}

#[test]
fn pooled_solves_that_spill_change_no_bit() {
    let root = fixture("budget-pooled", &synthetic_draft());
    let text = input(
        "[bands]\ncount = 9\n[parallel]\nthreads = 4\n[scf]\nmax_iterations = 3\n",
        [6, 6, 6],
    );
    let reference = run(&root, &text, None);
    let least = minimum(&root, &text);
    for mib in (least..least + 256).step_by(2) {
        let budgeted = run(&root, &text, Some(mib));
        let plan = budgeted.plan.clone().unwrap();
        let (resident, rest) = (plan.strip_prefix("scf_memory_plan "))
            .and_then(|p| p.split_once(" of "))
            .unwrap();
        let blocks = rest.split_once(' ').unwrap().0;
        if resident == blocks {
            break;
        }
        if plan.ends_with("pooled solves") {
            same(&budgeted, &reference);
            return;
        }
    }
    panic!("no budget from {least} MiB pooled the solves while spilling");
}

#[test]
fn smeared_occupations_without_a_band_count_name_the_starting_count() {
    let root = fixture("budget-adaptive", &synthetic_draft());
    let text = input("[scf]\nmax_iterations = 3\n", [2, 2, 2]);
    let refused = run(&root, &text, Some(4096));
    assert_eq!(refused.code, 2);
    assert!(refused.steps.is_empty());
    assert!(
        refused
            .stderr
            .contains("scf.memory_budget_mib with smeared occupations requires bands.count")
            && refused
                .stderr
                .contains("this input starts at bands.count = 3"),
        "{}",
        refused.stderr
    );
    let counted = text.replace("[scf]\n", "[bands]\ncount = 3\n[scf]\n");
    assert!(run(&root, &counted, Some(4096)).plan.is_some());
}
