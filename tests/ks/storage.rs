use crate::io::checkpoint::{deck, fixture};
use orbitar::io::run_file;
use orbitar::ks::Failure;
use orbitar::model::KPoints;
use serde_json::Value;
use std::path::Path;

const THREAD_BUDGETS: [(usize, usize); 2] = [(1, 4), (4, 4)];
const SAVE: &str = "max_iterations = 1\n[checkpoint]\ndirectory = \"save\"\nevery_seconds = 0\n";
const RESUME: &str = "[checkpoint]\ndirectory = \"save\"\n";
type Trace = Vec<(usize, u64)>;

pub(super) fn budget_above_rss(mib: usize) -> usize {
    memory_stats::memory_stats()
        .unwrap()
        .physical_mem
        .div_ceil(1 << 20)
        + mib
}

#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test a process-wide resident budget without concurrent calculations in the same address space"
)]
pub(super) fn isolated() -> bool {
    let thread = std::thread::current();
    let name = thread.name().expect("the test runner names its thread");
    if std::env::var("ORBITAR_RSS_TEST").as_deref() == Ok(name) {
        return true;
    }
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name])
        .env("ORBITAR_RSS_TEST", name)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && stdout.contains("1 passed; 0 failed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&child.stderr)
    );
    false
}

#[expect(
    clippy::disallowed_methods,
    reason = "run a public schema-1 input next to its test dataset"
)]
fn replay(
    root: &Path,
    threads: usize,
    mib: Option<usize>,
    scf: &str,
    mut observe: impl FnMut(usize),
) -> (Result<String, Failure>, Trace) {
    let mesh = KPoints::mesh([10, 8, 4], [0.0; 3]).unwrap();
    let mut points = mesh.points().to_vec();
    let gamma = points.iter().position(|k| *k == [0.0; 3]).unwrap();
    points.remove(gamma);
    points.insert(points.len() - 1, [0.0; 3]);
    let mut limit = mib.map(|_| 1);
    loop {
        let budget = limit
            .map(|n| format!("memory_budget_mib = {n}\n"))
            .unwrap_or_default();
        let settings = format!(
            "[bands]\ncount = 9\n[parallel]\nthreads = {threads}\n\
             [outputs]\nforces = true\nstress = true\nstep_energies = true\n\
             [scf]\nenergy_tolerance_ha = 1e-4\n{budget}{scf}"
        );
        let text =
            deck(&settings).replace("list = [[0.0, 0.0, 0.0]]", &format!("list = {points:?}"));
        let path = root.join("input.toml");
        std::fs::write(&path, text).unwrap();
        let mut trace = Vec::new();
        let outcome = run_file(path.to_str().unwrap(), |i, e| {
            trace.push((i, e.to_bits()));
            observe(i);
        });
        if let (Some(extra), Some(current), Err(Failure::Invalid(reason))) = (mib, limit, &outcome)
            && trace.is_empty()
            && let Some((_, need)) = reason.split_once("geometry and workspace require at least ")
        {
            let need: usize = need.split_once(" MiB").unwrap().0.parse().unwrap();
            assert!(current < need + extra + 16, "{reason}");
            limit = Some((need + extra).max(current + 1));
            continue;
        }
        return (outcome, trace);
    }
}

#[test]
fn iterative_replay_preserves_the_complete_outcome_and_every_step_energy() {
    if !isolated() {
        return;
    }
    let root = fixture("wavefunction-replay");
    for (threads, tight) in THREAD_BUDGETS {
        let (answer, trace) = replay(&root, threads, None, "", |_| {});
        let answer = answer.unwrap();
        for budget in [tight, 96] {
            let (outcome, steps) = replay(&root, threads, Some(budget), "", |_| {});
            assert_eq!(outcome.unwrap(), answer);
            assert_eq!(steps, trace);
        }
    }
}

#[test]
fn an_iterative_checkpoint_resumes_across_storage_policies_in_both_directions() {
    if !isolated() {
        return;
    }
    let root = fixture("wavefunction-resume");
    let (threads, tight) = THREAD_BUDGETS[0];
    let (answer, trace) = replay(&root, threads, None, "", |_| {});
    let answer = answer.unwrap();
    for (save, restore) in [(Some(tight), None), (None, Some(tight))] {
        let (stopped, mut prefix) = replay(&root, threads, save, SAVE, |_| {});
        assert!(matches!(stopped, Err(Failure::Unconverged(_))));
        let (outcome, suffix) = replay(&root, threads, restore, RESUME, |_| {});
        prefix.extend(suffix);
        assert_eq!(prefix, trace);
        let mut value: Value = serde_json::from_str(&outcome.unwrap()).unwrap();
        assert_eq!(
            value.as_object_mut().unwrap().remove("resumed_at_step"),
            Some(1.into())
        );
        assert_eq!(value.to_string(), answer);
    }
}

#[cfg(target_os = "linux")]
#[expect(
    clippy::disallowed_methods,
    reason = "inspect the private, unlinked descriptor belonging to this calculation"
)]
fn descriptors(root: &Path) -> Vec<std::path::PathBuf> {
    use std::os::unix::fs::MetadataExt;
    std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .flatten()
        .filter_map(|entry| {
            let fd = entry.path();
            let target = std::fs::read_link(&fd).ok()?;
            if target.parent() != Some(root)
                || !target
                    .file_name()?
                    .to_string_lossy()
                    .ends_with(".scratch (deleted)")
            {
                return None;
            }
            let metadata = std::fs::metadata(&fd).unwrap();
            assert_eq!(metadata.nlink(), 0);
            assert_eq!(metadata.mode() & 0o077, 0);
            Some(fd)
        })
        .collect()
}

#[cfg(target_os = "linux")]
#[expect(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "perturb only a test-owned wavefunction between completed SCF steps"
)]
fn inspect_blocks(root: &Path, perturb: bool) -> (usize, usize) {
    use std::os::unix::fs::FileExt;
    let fds = descriptors(root);
    assert_eq!(fds.len(), 1);
    let bytes = std::fs::read(&fds[0]).unwrap();
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&fds[0])
        .unwrap();
    let mut counts = [0; 2];
    let mut offset = 0;
    while offset < bytes.len() {
        let tag = usize::from(bytes[offset]);
        let count =
            |i| usize::try_from(u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap())).unwrap();
        let rows = count(offset + 1);
        let columns = count(offset + 9);
        assert_eq!(columns, 12);
        assert!(rows > 3 * columns);
        counts[tag] += 1;
        let width = if tag == 1 { 8 } else { 16 };
        let start = offset + 17;
        let size = rows * width;
        if perturb {
            for column in 0..columns {
                let at = start + column * size;
                let last = at + size - width;
                file.write_all_at(&bytes[last..last + width], at as u64)
                    .unwrap();
                file.write_all_at(&bytes[at..at + width], last as u64)
                    .unwrap();
            }
        }
        offset = start + columns * size;
    }
    assert_eq!(offset, bytes.len());
    (counts[0], counts[1])
}

#[cfg(target_os = "linux")]
#[test]
fn mixed_real_and_complex_spills_are_read_as_iterative_starts() {
    if !isolated() {
        return;
    }
    let root = fixture("wavefunction-perturb");
    let (threads, mib) = THREAD_BUDGETS[0];
    let steps = |budget, perturb| {
        let (result, trace) = replay(&root, threads, budget, "max_iterations = 2\n", |step| {
            if step == 1 {
                if budget.is_none() {
                    assert!(descriptors(&root).is_empty());
                } else {
                    let (complex, real) = inspect_blocks(&root, perturb);
                    assert!(complex > 0 && real > 0 && complex + real < 320);
                }
            }
        });
        assert!(matches!(result, Err(Failure::Unconverged(_))));
        assert!(descriptors(&root).is_empty());
        trace
    };
    let clean = steps(None, false);
    assert_eq!(steps(Some(mib), false), clean);
    let damaged = steps(Some(mib), true);
    assert_eq!(damaged[0], clean[0]);
    assert_ne!(damaged[1], clean[1]);
}

#[test]
fn one_budget_holds_a_session_of_geometries_with_their_warm_starts() {
    if !isolated() {
        return;
    }
    use super::scf::{ONE, input, synthetic};
    use orbitar::io::{read_spec, to_json};
    use orbitar::ks::Session;
    use orbitar::model::Spec;
    let root = fixture("wavefunction-session");
    let options = "[bands]\ncount = 6\n[parallel]\nthreads = 1\n[outputs]\nstep_energies = true\n";
    let geometry = |shift: f64, mib: Option<usize>| {
        let mut positions = ONE;
        positions[0][0] += shift;
        let mut draft = read_spec(&input(&positions, options))
            .unwrap()
            .draft()
            .clone();
        draft.memory_budget_mib = mib;
        let mut spec = Spec::try_from(draft).unwrap();
        spec.set_run_directory(&root);
        spec
    };
    let solve = |session: &mut Session, spec: &Spec| {
        let mut trace = Vec::new();
        let result = session.run(spec, synthetic, |i, energy| {
            trace.push((i, energy.to_bits()))
        });
        result.map(|outcome| (to_json(&outcome), trace))
    };
    let Err(Failure::Invalid(reason)) = solve(&mut Session::default(), &geometry(0.0, Some(1)))
    else {
        panic!("one MiB holds no geometry");
    };
    let (_, need) = reason.split_once("require at least ").unwrap();
    let budget = need.split_once(" MiB").unwrap().0.parse::<usize>().unwrap() + 16;
    let mut reference = Session::default();
    let mut budgeted = Session::default();
    for shift in [0.0, 0.03, 0.08, 0.1] {
        assert_eq!(
            solve(&mut budgeted, &geometry(shift, Some(budget))).unwrap(),
            solve(&mut reference, &geometry(shift, None)).unwrap()
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
#[expect(
    clippy::disallowed_types,
    reason = "truncate the test calculation's unlinked scratch descriptor after its first step"
)]
fn a_short_scratch_read_is_a_runtime_io_failure() {
    if !isolated() {
        return;
    }
    let root = fixture("wavefunction-short-read");
    let (threads, mib) = THREAD_BUDGETS[0];
    let (_, control) = replay(&root, threads, None, "max_iterations = 2\n", |_| {});
    assert_eq!(control.len(), 2);
    let (result, steps) = replay(&root, threads, Some(mib), "", |step| {
        assert_eq!(step, 1);
        let descriptors = descriptors(&root);
        assert_eq!(descriptors.len(), 1);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&descriptors[0])
            .unwrap()
            .set_len(0)
            .unwrap();
    });
    assert_eq!(steps, control[..1], "{result:?}");
    assert!(
        matches!(result, Err(Failure::Io(message)) if message.contains("wavefunction scratch"))
    );
    assert!(descriptors(&root).is_empty());
}
