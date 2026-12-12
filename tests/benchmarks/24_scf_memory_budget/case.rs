use xtask::harness::{Evidence, Metrics};

pub fn measure(evidence: &Evidence) -> Result<Metrics, String> {
    let reference = evidence.output("input")?;
    let limited = evidence.output("limited")?;
    let mib = evidence.input("limited")?.number("scf.memory_budget_mib")?;
    let budget = mib * (1_u64 << 20) as f64;
    let base = evidence.measurements("input")?;
    let spill = evidence.measurements("limited")?;
    let steps = reference.scf_steps()?;
    let same_trace = !base.step_energy_bits.is_empty()
        && base.step_energy_bits.iter().all(|run| run.len() == steps)
        && base.step_energy_bits == spill.step_energy_bits;
    Ok(Metrics::from([
        (
            "outcome_mismatch".into(),
            f64::from(!reference.bitwise_equal(&limited) || !same_trace),
        ),
        (
            "unbudgeted_bytes_over_budget".into(),
            base.peak_rss_bytes as f64 - budget,
        ),
        ("spilled_bytes".into(), spill.scratch_bytes as f64),
        (
            "rss_fraction_of_budget".into(),
            spill.peak_rss_bytes as f64 / budget,
        ),
    ]))
}
