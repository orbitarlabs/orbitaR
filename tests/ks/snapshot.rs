use super::scf::{ONE, exhausted_ldos_cell, input, late_switch_cell, synthetic, synthetic_meta};
use crate::io::run::directory;
use orbitar::io::{read_spec, to_json};
use orbitar::ks::{Failure, Outcome, run};
use orbitar::model::{Checkpoint, Draft, Spec};
use orbitar::paw::Dataset;
use std::num::NonZeroUsize;

fn calculation(
    draft: Draft,
    dataset: &Dataset,
    steps: &mut Vec<(usize, u64)>,
) -> Result<Outcome, Failure> {
    run(
        &Spec::try_from(draft).unwrap(),
        |_| Ok(dataset.clone()),
        |step, energy| {
            steps.push((step, energy.to_bits()));
        },
    )
}

#[expect(
    clippy::disallowed_methods,
    reason = "check that a converged run removes its save"
)]
fn replay(
    name: &str,
    mut draft: Draft,
    dataset: Dataset,
    across_threads: bool,
    stops: impl Fn(usize) -> Vec<usize>,
) {
    draft.step_energies = true;
    draft.threads = NonZeroUsize::new(1);
    let mut expected = Vec::new();
    let reference = calculation(draft.clone(), &dataset, &mut expected).unwrap();
    assert_eq!(reference.resumed_at_step(), None);
    let n = reference.scf().unwrap().steps;
    assert!(n > 4);
    let dir = directory(name, &[]).join("ckpt");
    for stop in stops(n) {
        let mut segment = draft.clone();
        segment.checkpoint = Some(Checkpoint {
            directory: dir.clone(),
            every_seconds: 0,
        });
        segment.max_iterations = stop;
        let mut first = Vec::new();
        assert!(matches!(
            calculation(segment.clone(), &dataset, &mut first),
            Err(Failure::Unconverged(_))
        ));
        assert_eq!(first, expected[..stop]);
        segment.max_iterations = draft.max_iterations;
        if across_threads {
            segment.threads = NonZeroUsize::new(4);
        }
        let mut rest = Vec::new();
        let outcome = calculation(segment, &dataset, &mut rest).unwrap();
        assert_eq!(outcome.resumed_at_step(), Some(stop));
        assert_eq!(rest, expected[stop..]);
        let mut json: serde_json::Value = serde_json::from_str(&to_json(&outcome)).unwrap();
        assert_eq!(
            json.as_object_mut().unwrap().remove("resumed_at_step"),
            Some(stop.into())
        );
        assert_eq!(json.to_string(), to_json(&reference));
        assert!(!dir.join("scf.save").exists());
    }
}

#[test]
fn a_snapshot_continues_at_each_boundary_on_another_thread_count() {
    let spec = read_spec(&input(&ONE, "")).unwrap();
    replay(
        "checkpoint-threads",
        spec.draft().clone(),
        synthetic(6).unwrap(),
        true,
        |n| vec![1, 2, 3, n / 2, n - 1],
    );
}

#[test]
fn a_snapshot_preserves_the_spin_and_kinetic_channels() {
    let spec = read_spec(&input(
        &ONE,
        "\n[xc]\nfunctional = \"r2scan\"\n[spin]\nmoments = [1.0]\n[scf]\nenergy_tolerance_ha = 1e-3\n",
    ))
    .unwrap();
    replay(
        "checkpoint-kinetic",
        spec.draft().clone(),
        synthetic_meta(6).unwrap(),
        false,
        |_| vec![3],
    );
}

#[test]
fn a_snapshot_continues_after_the_gapped_cells_ldos_switch() {
    let (draft, dataset) = late_switch_cell();
    replay("checkpoint-ldos", draft, dataset, false, |_| vec![7, 9]);
}

#[test]
fn a_checkpoint_resumes_when_every_completed_step_has_an_ldos_fallback() {
    let (draft, dataset) = exhausted_ldos_cell();
    replay("checkpoint-first-fallback", draft, dataset, false, |_| {
        vec![1]
    });
}
