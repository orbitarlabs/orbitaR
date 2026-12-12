use crate::io::checkpoint::{deck, fixture};
use orbitar::io::run_file;
use orbitar::ks::Failure;
use serde_json::Value;

#[cfg(target_os = "linux")]
#[expect(
    clippy::disallowed_methods,
    reason = "observe only the scratch descriptors for this test's run directory"
)]
fn scratch_bytes(directory: &std::path::Path) -> Vec<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let target = std::fs::read_link(&path).ok()?;
            if target.parent() != Some(directory)
                || !target
                    .file_name()?
                    .to_string_lossy()
                    .ends_with(".scratch (deleted)")
            {
                return None;
            }
            let metadata = std::fs::metadata(path).ok()?;
            assert_eq!(metadata.nlink(), 0);
            assert_eq!(metadata.mode() & 0o077, 0);
            Some(metadata.len())
        })
        .collect()
}

#[expect(
    clippy::disallowed_methods,
    reason = "compare the complete results across independent runs in the same input directory"
)]
#[test]
fn budgeting_replays_step_energies_and_the_complete_result_across_a_checkpoint() {
    let root = fixture("wavefunction-replay");
    let path = root.join("input.toml");
    let run = |threads: usize, budget: &str, checkpoint: &str| {
        let text = deck(&format!(
            "[parallel]\nthreads = {threads}\n[outputs]\nforces = true\nstress = true\nstep_energies = true\n[scf]\n{budget}{checkpoint}"
        )).replace("list = [[0.0, 0.0, 0.0]]", "mesh = [4, 4, 4]\nsymmetry = false\n[bands]\ncount = 14\nsolver = \"dense\"");
        #[cfg(target_os = "linux")]
        let full_size: u64 = {
            let spec = orbitar::io::read_spec(&text).unwrap();
            let draft = spec.draft();
            draft
                .kpoints
                .points()
                .iter()
                .map(|&k| {
                    let basis = orbitar::pw::Basis::sphere(&draft.cell, k, draft.cutoff_ha);
                    17 + (basis.millers().len() * 17 * 16) as u64
                })
                .sum()
        };
        #[cfg(target_os = "linux")]
        let mut initial_size = None;
        std::fs::write(&path, text).unwrap();
        let mut trace = Vec::new();
        let result = run_file(path.to_str().unwrap(), |step, energy| {
            #[cfg(target_os = "linux")]
            if checkpoint.is_empty() {
                let sizes = scratch_bytes(&root);
                if budget.is_empty() {
                    assert!(sizes.is_empty());
                } else {
                    assert_eq!(sizes.len(), 1);
                    if budget == "memory_budget_mib = 96\n" {
                        assert_eq!(sizes[0], 0);
                    } else {
                        assert!(sizes[0] > 0 && sizes[0] < full_size);
                        if threads == 1 {
                            assert_eq!(*initial_size.get_or_insert(sizes[0]), sizes[0]);
                        }
                    }
                }
            }
            trace.push((step, energy.to_bits()))
        });
        (result, trace)
    };
    for (threads, tight) in [
        (1, "memory_budget_mib = 35\n"),
        (4, "memory_budget_mib = 36\n"),
    ] {
        let (reference, trace) = run(threads, "", "");
        let reference = reference.unwrap();
        for budget in [tight, "memory_budget_mib = 96\n"] {
            let (result, steps) = run(threads, budget, "");
            assert_eq!(result.unwrap(), reference);
            assert_eq!(steps, trace);
        }
        for (save, restart) in [(tight, ""), ("", tight)] {
            let (interrupted, mut prefix) = run(
                threads,
                save,
                "max_iterations = 2\n[checkpoint]\ndirectory = \"save\"\nevery_seconds = 0\n",
            );
            assert!(matches!(interrupted, Err(Failure::Unconverged(_))));
            let (resumed, suffix) = run(threads, restart, "[checkpoint]\ndirectory = \"save\"\n");
            prefix.extend(suffix);
            assert_eq!(prefix, trace);
            let mut resumed: Value = serde_json::from_str(&resumed.unwrap()).unwrap();
            assert_eq!(
                resumed.as_object_mut().unwrap().remove("resumed_at_step"),
                Some(2.into())
            );
            assert_eq!(resumed.to_string(), reference);
        }
    }
    assert!(!std::fs::read_dir(root).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".scratch")
    }));
}

#[test]
fn changing_the_budget_preserves_warm_geometry_starts() {
    use super::scf::{ONE, input, synthetic};
    use orbitar::io::{read_spec, to_json};
    use orbitar::ks::Session;
    let root = fixture("wavefunction-session");
    let options = "[parallel]\nthreads = 1\n[outputs]\nstep_energies = true\n";
    let mut reference = Session::default();
    let mut budgeted = Session::default();
    for (shift, mib) in [
        (0.0, Some(64)),
        (0.03, None),
        (0.08, Some(48)),
        (0.1, Some(96)),
    ] {
        let mut positions = ONE;
        positions[0][0] += shift;
        let spec = read_spec(&input(&positions, options)).unwrap();
        let mut draft = spec.draft().clone();
        draft.memory_budget_mib = mib;
        let mut limited = orbitar::model::Spec::try_from(draft).unwrap();
        limited.resolve_directory(&root);
        let solve = |session: &mut Session, spec: &orbitar::model::Spec| {
            let mut trace = Vec::new();
            let result = session
                .run(spec, synthetic, |i, energy| {
                    trace.push((i, energy.to_bits()))
                })
                .unwrap();
            (to_json(&result), trace)
        };
        assert_eq!(solve(&mut budgeted, &limited), solve(&mut reference, &spec));
    }
}
