use serde_json::Value;
use xtask::harness::{Evidence, Metrics};

const KPOINTS: u64 = 2;
const OCCUPIED_BANDS: u64 = KPOINTS * SI2_VALENCE_ELECTRONS / 2;
const SI2_VALENCE_ELECTRONS: u64 = 2 * 4;
const DENSITY_SPECTRA_PER_STEP: u64 = 1;
const FIRST_ORDER_SYNTHESES_PER_STEP: u64 = 1;
const COARSE_POTENTIAL_TRANSFERS_PER_BUILD: u64 = 1;
const DENSITIES_PER_STEP_WITHOUT_SMEARING: u64 = 1;

pub fn measure(evidence: &Evidence) -> Result<Metrics, String> {
    let output = evidence.output("input")?;
    let profile = output.profile()?;
    let steps = profile["steps"]
        .as_array()
        .filter(|steps| steps.len() > 1)
        .ok_or("the profile must hold more than one SCF step")?;
    let last = steps.len() - 1;
    let mut gaps = [0u64; 5];
    for (i, step) in steps.iter().enumerate() {
        let n = |path: &[&str]| -> Result<u64, String> {
            path.iter()
                .fold(step, |v: &Value, key| &v[*key])
                .as_u64()
                .ok_or_else(|| format!("profile step {i}: {path:?} must be a count"))
        };
        let h = n(&["h_columns"])?;
        let densities = DENSITIES_PER_STEP_WITHOUT_SMEARING + n(&["stop_resolves"])?;
        let starts = if i == 0 { KPOINTS } else { 0 };
        let builds = if i == last { 2 } else { 1 };
        let identities = [
            (n(&["s_columns"])?, h),
            (
                n(&["ffts", "coarse", "forward"])?,
                h + DENSITY_SPECTRA_PER_STEP * densities,
            ),
            (
                n(&["ffts", "coarse", "inverse"])?,
                h + OCCUPIED_BANDS * densities
                    + FIRST_ORDER_SYNTHESES_PER_STEP
                    + COARSE_POTENTIAL_TRANSFERS_PER_BUILD * builds,
            ),
            (
                n(&["rayleigh_ritz", "solves"])?,
                n(&["eigensolver_iterations"])? + starts,
            ),
            (n(&["density_evaluations"])?, densities),
        ];
        for (gap, (measured, derived)) in gaps.iter_mut().zip(identities) {
            *gap = (*gap).max(measured.abs_diff(derived));
        }
    }
    let names = [
        "s_minus_h_columns",
        "coarse_forward_gap",
        "coarse_inverse_gap",
        "rayleigh_ritz_solve_gap",
        "density_evaluation_gap",
    ];
    Ok(names
        .into_iter()
        .map(str::to_owned)
        .zip(gaps.map(|g| g as f64))
        .collect())
}
