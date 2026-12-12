use xtask::harness::{Evidence, Metrics};

pub fn measure(evidence: &Evidence) -> Result<Metrics, String> {
    let reference = evidence.output("input")?;
    let limited = evidence.output("limited")?;
    let mib = evidence.input("limited")?.number("scf.memory_budget_mib")?;
    let budget = mib * (1_u64 << 20) as f64;
    Ok(Metrics::from([
        (
            "outcome_mismatch".into(),
            f64::from(!reference.bitwise_equal(&limited)),
        ),
        (
            "unbudgeted_bytes_over_budget".into(),
            evidence.peak_rss_bytes("input")? as f64 - budget,
        ),
        (
            "spilled_bytes".into(),
            evidence.scratch_bytes("limited")? as f64,
        ),
        (
            "rss_fraction_of_budget".into(),
            evidence.peak_rss_bytes("limited")? as f64 / budget,
        ),
    ]))
}
