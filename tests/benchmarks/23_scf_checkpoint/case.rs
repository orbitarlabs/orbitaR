use xtask::harness::{Evidence, Metrics};

pub fn measure(evidence: &Evidence) -> Result<Metrics, String> {
    let uninterrupted = evidence.output("input")?;
    let saved = evidence.output("saves")?;
    Ok(Metrics::from([
        (
            "term_difference_ha".into(),
            saved.largest_energy_difference(&uninterrupted, 1.0)?,
        ),
        (
            "scf_step_difference".into(),
            saved.scf_steps()?.abs_diff(uninterrupted.scf_steps()?) as f64,
        ),
    ]))
}
