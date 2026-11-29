use xtask::harness::{Evidence, Metrics};

const PAIRS: [(&str, &str, bool); 4] = [
    ("input", "si-double", false),
    ("fe", "fe-double", true),
    ("mgo", "mgo-double", false),
    ("cr-afm", "cr-afm-double", true),
];
const MIN_CR_ORDER_GAP_HA: f64 = 1e-4;
const MAX_CR_ORDER_GAP_HA: f64 = 1e-2;

pub fn measure(evidence: &Evidence) -> Result<Metrics, String> {
    if !evidence
        .input("cr-nm")?
        .equal_apart_from(&evidence.input("cr-afm")?, &["spin"])
    {
        return Err("cr-nm must differ from cr-afm in spin only".to_owned());
    }
    let cr_order_gap = evidence.output("cr-nm")?.energy_ha("free_energy_ha")?
        - evidence.output("cr-afm")?.energy_ha("free_energy_ha")?;
    if !(MIN_CR_ORDER_GAP_HA..=MAX_CR_ORDER_GAP_HA).contains(&cr_order_gap) {
        return Err(format!(
            "Cr order gap {cr_order_gap:e} Ha lies outside [{MIN_CR_ORDER_GAP_HA:e}, {MAX_CR_ORDER_GAP_HA:e}] Ha"
        ));
    }
    let (mut term, mut fermi, mut moment) = (0.0_f64, 0.0_f64, 0.0_f64);
    for (cell, supercell, spin) in PAIRS {
        let (a, b) = (
            evidence.input(cell)?.cell_bohr()?,
            evidence.input(supercell)?.cell_bohr()?,
        );
        if b[0] != a[0].map(|x| 2.0 * x) || b[1] != a[1] || b[2] != a[2] {
            return Err(format!(
                "{supercell} must double a1 of {cell} and keep a2, a3"
            ));
        }
        let (one, two) = (evidence.output(cell)?, evidence.output(supercell)?);
        term = term.max(one.largest_energy_difference(&two, 2.0)?);
        fermi = fermi.max((two.fermi_level_ha()? - one.fermi_level_ha()?).abs());
        if spin {
            moment = moment.max(
                (two.magnetization_bohr_magneton()? - 2.0 * one.magnetization_bohr_magneton()?)
                    .abs(),
            );
        }
    }
    Ok(Metrics::from([
        ("term_difference_ha".to_owned(), term),
        ("fermi_level_difference_ha".to_owned(), fermi),
        ("magnetization_difference_bohr_magneton".to_owned(), moment),
        ("cr_order_gap_ha".to_owned(), cr_order_gap),
    ]))
}
