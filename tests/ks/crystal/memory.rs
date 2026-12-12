use crate::io::checkpoint::{deck, fixture};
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
    for (mib, reason) in [("1", "geometry"), ("128", "directory")] {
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
