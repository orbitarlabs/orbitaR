use crate::{
    synthetic_3d_draft, synthetic_draft, synthetic_draft_on, synthetic_meta_draft,
    with_core_kinetic,
};
use orbitar::io::{read_spec, to_json};
use orbitar::ks::{Failure, Outcome, Preconditioner, run};
use orbitar::model::{Cell, Draft, KPoints, Smearing, Solver, Spec};
use orbitar::paw::{CoreKinetic, Dataset, DatasetDraft, RadialGrid};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) fn input(positions: &[[f64; 3]], extra: &str) -> String {
    let rows: Vec<String> = positions.iter().map(|p| format!("{p:?}")).collect();
    format!(
        "schema = 1\n\n[structure]\ncell_bohr = [[6.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 0.0, 6.0]]\n\
         species = [{}]\npositions_fractional = [{}]\n\n[basis]\ncutoff_ha = 3.0\n\n\
         [kpoints]\nlist = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0]]\n\n\
         [occupations]\nsmearing = \"fermi-dirac\"\nwidth_ha = 0.002\n{extra}",
        vec!["\"C\""; positions.len()].join(", "),
        rows.join(", ")
    )
}

pub(super) fn synthetic(z: u8) -> Result<Dataset, Failure> {
    assert_eq!(z, 6, "only carbon is asked for");
    Ok(Dataset::try_from(synthetic_draft()).unwrap())
}

pub(super) fn synthetic_meta(z: u8) -> Result<Dataset, Failure> {
    assert_eq!(z, 6, "only carbon is asked for");
    Ok(Dataset::try_from(synthetic_meta_draft()).unwrap())
}

pub(super) fn solve(text: &str) -> Result<Outcome, Failure> {
    run(
        &read_spec(text).map_err(Failure::Invalid)?,
        synthetic,
        |_, _| {},
    )
}

pub(super) const ONE: [[f64; 3]; 1] = [[0.1, 0.2, 0.3]];

#[test]
fn an_unconverged_meta_gga_scf_names_its_kinetic_energy_density_change() {
    let text = input(
        &ONE,
        "\n[xc]\nfunctional = \"r2scan\"\n\n[scf]\nmax_iterations = 2\n",
    );
    let result = run(&read_spec(&text).unwrap(), synthetic_meta, |_, _| {});
    let named = |m: &str| -> Option<f64> {
        m.split("‖Δτ̃‖ = ").nth(1)?.split(' ').next()?.parse().ok()
    };
    assert!(
        matches!(&result, Err(Failure::Unconverged(m)) if named(m).is_some_and(|c| c > 1e-6)),
        "{result:?}"
    );
}

#[test]
fn a_meta_gga_3d_crystal_is_one_state_with_and_without_symmetry() {
    let solve = |symmetry: &str| {
        let text = format!(
            "schema = 1\n\n[structure]\ncell_bohr = [[-2.7, 2.7, 2.4], [2.7, -2.7, 2.4], [2.7, 2.7, -2.4]]\n\
             species = [\"Fe\"]\npositions_fractional = [[0.0, 0.0, 0.0]]\n\n[basis]\ncutoff_ha = 5.0\n\n\
             [kpoints]\nmesh = [2, 2, 2]\nsymmetry = {symmetry}\n\n[spin]\nmoments = [2.0]\n\n[occupations]\n\
             smearing = \"fermi-dirac\"\nwidth_ha = 0.01\n\n[xc]\nfunctional = \"r2scan\"\n\n[scf]\n\
             energy_tolerance_ha = 1e-10\n"
        );
        let datasets = |z: u8| {
            assert_eq!(z, 26, "only the synthetic iron is asked for");
            Ok(Dataset::try_from(synthetic_3d_draft()).unwrap())
        };
        run(&read_spec(&text).unwrap(), datasets, |_, _| {}).unwrap()
    };
    let (reduced, full) = (solve("true"), solve("false"));
    let gamma = |o: &Outcome| {
        (o.kpoints().points().iter())
            .position(|k| k == &[0.0; 3])
            .unwrap()
    };
    let bands = (0..2)
        .flat_map(|s| {
            let at = |o: &Outcome| o.eigenvalues_ha()[s][gamma(o)].clone();
            let (x, y) = (at(&reduced), at(&full));
            x.into_iter()
                .zip(y)
                .map(|(x, y)| (x - y).abs())
                .collect::<Vec<_>>()
        })
        .fold(0.0_f64, f64::max);
    let (a, b) = (reduced.scf().unwrap(), full.scf().unwrap());
    let moment = |s: &orbitar::ks::Scf| s.magnetization_bohr_magneton.unwrap();
    let gaps = [
        (a.energies.free_ha() - b.energies.free_ha()).abs(),
        (a.fermi_level_ha - b.fermi_level_ha).abs(),
        (moment(a) - moment(b)).abs(),
        bands,
    ];
    let bounds = [5e-10, 2e-11, 1e-10, 5e-11];
    assert!(
        gaps.iter().zip(bounds).all(|(g, b)| *g < b),
        "{gaps:?} against {bounds:?}"
    );
}

#[test]
fn at_the_stop_the_direct_free_energy_equals_the_double_counting_one() {
    type Datasets = fn(u8) -> Result<Dataset, Failure>;
    let cases: [(&str, Datasets); 2] = [
        ("", synthetic),
        ("\n[xc]\nfunctional = \"r2scan\"\n", synthetic_meta),
    ];
    for (extra, dataset) in cases {
        let outcome = run(&read_spec(&input(&ONE, extra)).unwrap(), dataset, |_, _| {}).unwrap();
        let scf = outcome.scf().unwrap();
        let gap = (scf.energies.free_ha() - scf.free_dc_ha).abs();
        assert!(gap <= 1e-9, "{extra:?}: {gap:e}");
    }
}

#[test]
fn at_a_loose_stop_both_free_energy_forms_lie_within_second_order_of_the_converged_one() {
    type Datasets = fn(u8) -> Result<Dataset, Failure>;
    let cases: [(&str, Datasets); 2] = [
        ("", synthetic),
        ("\n[xc]\nfunctional = \"r2scan\"\n", synthetic_meta),
    ];
    for (extra, dataset) in cases {
        let scf = |tolerance: &str| {
            let text = input(
                &ONE,
                &format!("{extra}\n[scf]\nenergy_tolerance_ha = {tolerance}\n"),
            );
            let outcome = run(&read_spec(&text).unwrap(), dataset, |_, _| {}).unwrap();
            let scf = outcome.scf().unwrap();
            (scf.energies.free_ha(), scf.free_dc_ha)
        };
        let ((direct, dc), (converged, _)) = (scf("1e-1"), scf("1e-10"));
        for (form, value) in [("direct", direct), ("double counting", dc)] {
            assert!(
                (value - converged).abs() < 1e-6,
                "{extra:?} {form}: {value} vs {converged}"
            );
        }
    }
}

#[derive(Deserialize)]
struct Archived {
    expected: Forms,
    state: State,
}

#[derive(Deserialize)]
struct Forms {
    direct_ha: f64,
    dc_ha: f64,
}

#[derive(Deserialize)]
struct State {
    volume: f64,
    points: usize,
    weights: Vec<f64>,
    eigenvalues: Vec<Vec<Vec<f64>>>,
    occupations: Vec<Vec<Vec<f64>>>,
    smearing_ha: f64,
    ewald_ha: f64,
    psp_core_ha: f64,
    #[serde(rename = "in")]
    input: [f64; 4],
    out: [f64; 4],
    v: Vec<Vec<f64>>,
    v_tau: Option<Vec<Vec<f64>>>,
    n_in: Vec<Vec<f64>>,
    n_out: Vec<Vec<f64>>,
    tau_in: Option<Vec<Vec<f64>>>,
    tau_out: Option<Vec<Vec<f64>>>,
    d: Vec<Vec<Vec<Vec<f64>>>>,
    rho_in: Vec<Vec<Vec<Vec<f64>>>>,
    rho_out: Vec<Vec<Vec<Vec<f64>>>>,
}

impl State {
    fn forms(&self) -> Forms {
        let grid = |v: &[Vec<f64>], n: &[Vec<f64>]| -> f64 {
            let sum: f64 = (v.iter().zip(n))
                .flat_map(|(v, n)| v.iter().zip(n).map(|(v, n)| v * n))
                .sum();
            self.volume / self.points as f64 * sum
        };
        let onsite = |rho: &[Vec<Vec<Vec<f64>>>]| -> f64 {
            (self.d.iter().flatten().flatten().flatten())
                .zip(rho.iter().flatten().flatten().flatten())
                .map(|(d, r)| d * r)
                .sum()
        };
        let kinetic = |tau: &Option<Vec<Vec<f64>>>| match (&self.v_tau, tau) {
            (Some(v), Some(t)) => grid(v, t),
            _ => 0.0,
        };
        let band: f64 = (self.eigenvalues.iter().zip(&self.occupations))
            .flat_map(|(e, f)| self.weights.iter().zip(e.iter().zip(f)))
            .flat_map(|(w, (e, f))| e.iter().zip(f).map(move |(e, f)| w * f * e))
            .sum();
        let fixed = self.ewald_ha + self.psp_core_ha + self.smearing_ha;
        let terms = |t: &[f64; 4]| t.iter().sum::<f64>();
        Forms {
            direct_ha: band
                - grid(&self.v, &self.n_out)
                - kinetic(&self.tau_out)
                - onsite(&self.rho_out)
                + terms(&self.out)
                + fixed,
            dc_ha: band - grid(&self.v, &self.n_in) - kinetic(&self.tau_in) - onsite(&self.rho_in)
                + terms(&self.input)
                + fixed,
        }
    }
}

#[expect(
    clippy::disallowed_macros,
    reason = "the test reads its own archived state"
)]
fn archived() -> BTreeMap<String, Archived> {
    serde_json::from_str(include_str!("scf-loose-stop.json")).unwrap()
}

#[test]
fn at_a_loose_stop_each_free_energy_form_equals_its_own_value_from_the_archived_state() {
    const BOUND: f64 = 1e-10;
    type Datasets = fn(u8) -> Result<Dataset, Failure>;
    let archived = archived();
    let cases: [(&str, &str, Datasets); 2] = [
        ("pbe", "", synthetic),
        (
            "r2scan",
            "\n[xc]\nfunctional = \"r2scan\"\n",
            synthetic_meta,
        ),
    ];
    for (name, extra, dataset) in cases {
        let Archived { expected, state } = &archived[name];
        let again = state.forms();
        assert!(
            (again.direct_ha - expected.direct_ha).abs() < 1e-13
                && (again.dc_ha - expected.dc_ha).abs() < 1e-13,
            "{name}: the archived values are the state's own"
        );
        let gap = (expected.direct_ha - expected.dc_ha).abs();
        assert!(gap > 100.0 * BOUND, "{name}: the forms part by {gap:e}");
        let text = input(
            &ONE,
            &format!("{extra}\n[scf]\nenergy_tolerance_ha = 1e-1\n"),
        );
        let outcome = run(&read_spec(&text).unwrap(), dataset, |_, _| {}).unwrap();
        let scf = outcome.scf().unwrap();
        let near = |a: &[Vec<Vec<f64>>], b: &[Vec<Vec<f64>>]| {
            (a.iter().flatten().flatten().count() == b.iter().flatten().flatten().count())
                && (a.iter().flatten().flatten())
                    .zip(b.iter().flatten().flatten())
                    .all(|(a, b)| (a - b).abs() < BOUND)
        };
        assert!(
            near(outcome.eigenvalues_ha(), &state.eigenvalues)
                && near(&scf.occupations, &state.occupations),
            "{name}: the run's bands are the archived step's"
        );
        let direct = scf.energies.free_ha();
        assert!(
            (direct - expected.direct_ha).abs() < BOUND,
            "{name} direct: {direct} vs {}",
            expected.direct_ha
        );
        assert!(
            (scf.free_dc_ha - expected.dc_ha).abs() < BOUND,
            "{name} double counting: {} vs {}",
            scf.free_dc_ha,
            expected.dc_ha
        );
    }
}

#[test]
fn a_run_without_any_pseudo_core_takes_no_pseudo_core_tau_on_the_grid() {
    let free = |no_core: bool, scale: f64| {
        let dataset = |z: u8| {
            assert_eq!(z, 6);
            let mut d = synthetic_meta_draft();
            if no_core {
                d.pseudo_core_density.fill(0.0);
            }
            let k = d.core_kinetic.take().unwrap();
            let pseudo = k.pseudo().iter().map(|t| t * scale).collect();
            d.core_kinetic = Some(CoreKinetic::checked(&d.grid, k.ae().to_vec(), pseudo).unwrap());
            Ok(Dataset::try_from(d).unwrap())
        };
        let text = input(&ONE, "\n[xc]\nfunctional = \"r2scan\"\n");
        let outcome = run(&read_spec(&text).unwrap(), dataset, |_, _| {}).unwrap();
        outcome.scf().unwrap().energies.free_ha()
    };
    assert_eq!(free(true, 1.0), free(true, 2.0));
    assert!((free(false, 1.0) - free(false, 2.0)).abs() > 1e-6);
}

#[test]
fn a_run_with_a_pseudo_core_takes_every_species_pseudo_core_tau_on_the_grid() {
    let free = |scale: f64| {
        let dataset = |z: u8| {
            let carbon = synthetic_meta_draft();
            let mut d = match z {
                6 => return Ok(Dataset::try_from(carbon).unwrap()),
                14 => DatasetDraft {
                    z: 14.0,
                    core_electrons: 10.0,
                    core_density: carbon.core_density.iter().map(|n| 5.0 * n).collect(),
                    ..carbon
                },
                _ => panic!("only carbon and silicon are asked for"),
            };
            d.pseudo_core_density.fill(0.0);
            let k = d.core_kinetic.take().unwrap();
            let pseudo = k.pseudo().iter().map(|t| t * scale).collect();
            d.core_kinetic = Some(CoreKinetic::checked(&d.grid, k.ae().to_vec(), pseudo).unwrap());
            Ok(Dataset::try_from(d).unwrap())
        };
        let pair = [[0.1, 0.2, 0.3], [0.6, 0.7, 0.8]];
        let text = input(&pair, "\n[xc]\nfunctional = \"r2scan\"\n")
            .replace("species = [\"C\", \"C\"]", "species = [\"C\", \"Si\"]");
        assert!(text.contains("\"Si\""));
        let outcome = run(&read_spec(&text).unwrap(), dataset, |_, _| {}).unwrap();
        outcome.scf().unwrap().energies.free_ha()
    };
    assert!((free(1.0) - free(2.0)).abs() > 1e-6);
}

#[test]
fn a_rust_dataset_whose_pseudo_core_stays_below_the_threshold_runs_as_one_without() {
    let free = |peak: f64| {
        let dataset = |z: u8| {
            let carbon = synthetic_meta_draft();
            let mut d = match z {
                6 => return Ok(Dataset::try_from(carbon).unwrap()),
                14 => DatasetDraft {
                    z: 14.0,
                    core_electrons: 10.0,
                    core_density: carbon.core_density.iter().map(|n| 5.0 * n).collect(),
                    ..carbon
                },
                _ => panic!("only carbon and silicon are asked for"),
            };
            let largest = d
                .pseudo_core_density
                .iter()
                .fold(0.0_f64, |m, x| m.max(x.abs()));
            d.pseudo_core_density
                .iter_mut()
                .for_each(|x| *x *= peak / largest);
            Ok(Dataset::try_from(d).unwrap())
        };
        let pair = [[0.1, 0.2, 0.3], [0.6, 0.7, 0.8]];
        let text = input(&pair, "\n[xc]\nfunctional = \"r2scan\"\n")
            .replace("species = [\"C\", \"C\"]", "species = [\"C\", \"Si\"]");
        let outcome = run(&read_spec(&text).unwrap(), dataset, |_, _| {}).unwrap();
        outcome.scf().unwrap().energies.free_ha()
    };
    assert_eq!(free(9.9e-7).to_bits(), free(0.0).to_bits());
}

#[test]
fn an_r2scan_output_holds_the_band_kinetic_energy_in_its_tau() {
    for spin in ["", "\n[spin]\nmoments = [1.0]\n"] {
        let text = input(&ONE, &format!("\n[xc]\nfunctional = \"r2scan\"\n{spin}"));
        let outcome = run(&read_spec(&text).unwrap(), synthetic_meta, |_, _| {}).unwrap();
        let scf = outcome.scf().unwrap();
        let tau = scf.kinetic_density_integral_ha.unwrap();
        let kinetic = scf.energies.kinetic_ha;
        assert!(
            (tau - kinetic).abs() <= 1e-12 * kinetic.abs(),
            "{spin:?}: {tau} vs {kinetic}"
        );
    }
    let pbe = solve(&input(&ONE, "")).unwrap();
    assert_eq!(pbe.scf().unwrap().kinetic_density_integral_ha, None);
}

#[test]
fn the_kinetic_energy_agrees_when_the_k_points_are_reversed() {
    let spec = read_spec(&input(
        &ONE,
        "\n[bands]\nsolver = \"dense\"\n\n[xc]\nfunctional = \"r2scan\"\n",
    ))
    .unwrap();
    let mut points: Vec<_> = (0..128).map(|i| [f64::from(i) / 128.0, 0.0, 0.0]).collect();
    let kinetic = |points| {
        let mut draft = spec.draft().clone();
        draft.kpoints = KPoints::list(points).unwrap();
        let outcome = run(&Spec::try_from(draft).unwrap(), synthetic_meta, |_, _| {}).unwrap();
        let scf = outcome.scf().unwrap();
        (
            scf.energies.kinetic_ha,
            scf.kinetic_density_integral_ha.unwrap(),
        )
    };
    let (forward, forward_tau) = kinetic(points.clone());
    points.reverse();
    let (reverse, reverse_tau) = kinetic(points);
    let limit = 8.0 * f64::EPSILON * forward.abs();
    for (a, b) in [
        (forward, reverse),
        (forward, forward_tau),
        (reverse, reverse_tau),
    ] {
        let gap = (a - b).abs();
        assert!(gap <= limit, "{a} vs {b}: {gap:e} > {limit:e}");
    }
}

#[test]
fn the_kinetic_sum_of_repeated_plane_wave_bands_matches_the_analytic_energy() {
    let delta = 2.0_f64.powi(-23);
    let points = [[0.25, 0.0, 0.0], [0.5 - delta, 0.0, 0.0]]
        .into_iter()
        .flat_map(|k| std::iter::repeat_n(k, 1024))
        .collect();
    let cell = Cell::try_from([
        [std::f64::consts::TAU, 0.0, 0.0],
        [0.0, 2.0, 0.0],
        [0.0, 0.0, 2.0],
    ])
    .unwrap();
    let mut draft = Draft::required(cell, 3.25, KPoints::list(points).unwrap());
    draft.atoms = (0..8)
        .map(|i| (6, [f64::from(i) / 8.0, 0.0, 0.0]))
        .collect();
    draft.density_cutoff_ha = Some(3.25);
    draft.solver = Solver::Dense;
    let spec = Spec::try_from(draft).unwrap();
    let dataset = |_| {
        let mut d = synthetic_draft();
        d.valence_electrons = 0.5;
        d.core_electrons = 5.5;
        d.core_density.iter_mut().for_each(|n| *n *= 2.75);
        d.pseudo_valence_density
            .iter_mut()
            .for_each(|n| *n *= 0.125);
        d.local_potential.iter_mut().for_each(|v| *v *= 0.125);
        d.channels.truncate(1);
        let c = &mut d.channels[0];
        c.occupation = Some(0.5);
        c.ae.clone_from(&c.pseudo);
        c.projector.fill(0.0);
        d.kinetic_differences = vec![0.0];
        Ok(Dataset::try_from(d).unwrap())
    };
    let outcome = run(&spec, dataset, |_, _| {}).unwrap();
    let got = outcome.scf().unwrap().energies.kinetic_ha;
    let analytic = 0.5625 + delta * delta;
    let unit_roundoff = f64::EPSILON / 2.0;
    let limit = 40.0 * unit_roundoff * analytic;
    let gap = (got - analytic).abs();
    assert!(
        gap <= limit,
        "{got:.17e} vs {analytic:.17e}: {gap:e} > {limit:e}"
    );
}

#[test]
fn two_runs_print_the_same_bytes() {
    let text = input(&ONE, "");
    assert_eq!(
        to_json(&solve(&text).unwrap()),
        to_json(&solve(&text).unwrap())
    );
}

#[test]
fn the_output_does_not_depend_on_the_thread_count() {
    let two = [[0.1, 0.2, 0.3], [0.6, 0.7, 0.8]];
    let at = |threads: usize| {
        let extra = format!("\n[spin]\nmoments = [1.5, -1.0]\n\n[parallel]\nthreads = {threads}\n");
        to_json(&solve(&input(&two, &extra)).unwrap())
    };
    assert_eq!(at(1), at(3));
}

#[test]
fn three_atoms_give_the_output_of_one_thread_on_three() {
    let three = [[0.1, 0.2, 0.3], [0.6, 0.7, 0.8], [0.35, 0.85, 0.55]];
    let at = |threads: usize| {
        let extra = format!("\n[parallel]\nthreads = {threads}\n");
        to_json(&solve(&input(&three, &extra)).unwrap())
    };
    assert_eq!(at(1), at(3));
}

#[test]
fn more_threads_than_bands_per_thread_give_the_output_of_one() {
    let two = [[0.1, 0.2, 0.3], [0.6, 0.7, 0.8]];
    let at = |threads: usize| {
        let extra = format!("\n[parallel]\nthreads = {threads}\n");
        to_json(&solve(&input(&two, &extra)).unwrap())
    };
    assert_eq!(at(1), at(5));
}

#[test]
fn bands_that_cannot_hold_the_electrons_or_leave_the_top_one_occupied_are_refused() {
    let one = solve(&input(&ONE, "\n[bands]\ncount = 1\n"));
    assert!(
        matches!(one, Err(Failure::Invalid(m)) if m.starts_with("bands: 4 electrons need 2 bands"))
    );
    let two = solve(&input(&ONE, "\n[bands]\ncount = 2\n"));
    assert!(
        matches!(two, Err(Failure::Invalid(m)) if m.starts_with("bands: 4 electrons do not fit"))
    );
    let wide = input(&ONE, "\n[bands]\ncount = 3\n").replace("width_ha = 0.002", "width_ha = 0.02");
    let three = solve(&wide);
    assert!(
        matches!(three, Err(Failure::Invalid(m)) if m.starts_with("bands.count: the top of 3 bands holds"))
    );
}

#[test]
fn an_scf_out_of_steps_is_unconverged() {
    let result = solve(&input(&ONE, "\n[scf]\nmax_iterations = 2\n"));
    assert!(
        matches!(&result, Err(Failure::Unconverged(m)) if m.starts_with("scf.max_iterations")
            && m.contains("(limit 1e-11)") && m.contains("(limit 1e-10)") && m.contains("; not met: ")),
        "{result:?}"
    );
}

fn residuals(message: &str) -> (Vec<(String, f64, f64)>, Vec<String>) {
    let (body, unmet) = message.split_once("; not met: ").expect("a not-met list");
    let body = body.split_once(" bands, leave ").expect("the residuals").1;
    let body = body.replace(", and ", ", ").replace(") and ", "), ");
    let each = (body.split(", "))
        .map(|part| {
            let (name, rest) = part.split_once(" = ").unwrap();
            let (value, limit) = rest.split_once(" (limit ").unwrap();
            (
                name.to_owned(),
                value.parse().unwrap(),
                limit.trim_end_matches(')').parse().unwrap(),
            )
        })
        .collect();
    (each, unmet.split(", ").map(str::to_owned).collect())
}

#[test]
fn an_unconverged_message_names_each_residual_with_its_limit_and_only_the_unmet_ones() {
    type Datasets = fn(u8) -> Result<Dataset, Failure>;
    let cases: [(&str, Datasets); 4] = [
        ("\n[scf]\nmax_iterations = 2\n", synthetic),
        (
            "\n[scf]\nmax_iterations = 1\nenergy_tolerance_ha = 24.0\n",
            synthetic,
        ),
        (
            "\n[xc]\nfunctional = \"r2scan\"\n\n[scf]\nmax_iterations = 2\n",
            synthetic_meta,
        ),
        (
            "\n[xc]\nfunctional = \"r2scan\"\n\n[scf]\nmax_iterations = 3\nenergy_tolerance_ha = 3.0\n",
            synthetic_meta,
        ),
    ];
    for (extra, dataset) in cases {
        let Err(Failure::Unconverged(message)) =
            run(&read_spec(&input(&ONE, extra)).unwrap(), dataset, |_, _| {})
        else {
            panic!("{extra:?}: unconverged")
        };
        let (each, unmet) = residuals(&message);
        let above: Vec<String> = (each.iter())
            .filter(|(_, v, l)| v >= l)
            .map(|(n, _, _)| n.clone())
            .collect();
        let named: Vec<String> = unmet
            .iter()
            .filter(|n| !n.starts_with("the band"))
            .cloned()
            .collect();
        assert_eq!(named, above, "{message}");
        assert_eq!(
            each.len(),
            if extra.contains("r2scan") { 3 } else { 2 },
            "{message}"
        );
    }
}

#[test]
fn the_scf_stops_only_when_both_changes_lie_below_their_bounds() {
    let result = solve(&input(
        &ONE,
        "\n[scf]\nmax_iterations = 1\nenergy_tolerance_ha = 24.0\n",
    ));
    assert!(
        matches!(&result, Err(Failure::Unconverged(m)) if m.ends_with("(limit 2e0); not met: ‖Δñ‖")),
        "{result:?}"
    );
}

fn top_share(outcome: &Outcome) -> f64 {
    let scf = outcome.scf().unwrap();
    let full = 2.0 / scf.occupations.len() as f64;
    (scf.occupations.iter().flatten())
        .map(|k| k.last().unwrap() / full)
        .fold(0.0, f64::max)
}

const TWO: [[f64; 3]; 2] = [[0.1, 0.2, 0.3], [0.6, 0.7, 0.8]];

#[test]
fn a_smeared_default_count_starts_at_half_a_band_per_atom() {
    let spun = solve(&input(&TWO, "\n[spin]\nmoments = [-1.5, -1.0]\n")).unwrap();
    assert_eq!(spun.eigenvalues_ha()[0][0].len(), 4 + 1 + 2);
    assert!(top_share(&spun) <= 1e-14);
}

#[test]
fn a_smeared_default_count_grows_until_its_top_band_is_empty() {
    let wide = input(&TWO, "").replace("width_ha = 0.002", "width_ha = 0.02");
    let grown = solve(&wide).unwrap();
    assert!(grown.eigenvalues_ha()[0][0].len() > 12);
    assert!(top_share(&grown) <= 1e-14);
    let twelve = solve(&format!("{wide}\n[bands]\ncount = 12\n"));
    assert!(
        matches!(twelve, Err(Failure::Invalid(m)) if m.starts_with("bands.count: the top of 12 bands holds"))
    );
}

#[test]
fn a_grown_count_solves_its_input_again_and_then_converges_as_usual() {
    let grown = solve(&input(&TWO, "\n[outputs]\nprofile = true\n")).unwrap();
    assert_eq!(grown.eigenvalues_ha()[0][0].len(), 8);
    let steps = &grown.profile().unwrap().steps;
    let (last, updates) = steps.split_last().unwrap();
    let regrown: Vec<usize> = (updates.iter())
        .filter(|s| s.preconditioner.is_none())
        .map(|s| s.step)
        .collect();
    assert!(
        !regrown.is_empty(),
        "a growth step keeps its input for the next solve"
    );
    assert!(regrown.iter().all(|&step| step < last.step));
    let cap = read_spec(&input(&TWO, "")).unwrap().draft().max_iterations;
    assert!(last.step < cap, "{} steps of {cap}", last.step);
    assert_eq!(last.step, grown.scf().unwrap().steps);
}

#[test]
fn a_grown_count_does_not_depend_on_the_thread_count() {
    let at = |threads: usize| {
        let extra = format!("\n[spin]\nmoments = [1.5, -1.0]\n\n[parallel]\nthreads = {threads}\n");
        let text = input(&TWO, &extra).replace("width_ha = 0.002", "width_ha = 0.02");
        solve(&text).unwrap()
    };
    let one = at(1);
    assert!(one.eigenvalues_ha()[0][0].len() > 6);
    assert_eq!(to_json(&one), to_json(&at(3)));
}

#[test]
fn every_k_point_holds_the_computed_bands_or_the_count_is_refused() {
    let small = input(&ONE, "").replace("cutoff_ha = 3.0", "cutoff_ha = 1.2");
    assert!(solve(&format!("{small}\n[bands]\ncount = 7\n")).is_ok());
    let more = solve(&format!("{small}\n[bands]\ncount = 8\n"));
    assert!(
        matches!(more, Err(Failure::Invalid(m)) if m == "bands.count: 8 bands and 3 above them, but k-point 1 has 10 plane waves")
    );
}

#[test]
fn the_top_band_bound_counts_a_state_as_two_electrons_without_spin_and_one_with_it() {
    let at = |extra: &str| {
        let text = input(&ONE, &format!("\n[bands]\ncount = 3\n{extra}"));
        solve(&text.replace("width_ha = 0.002", "width_ha = 0.0021"))
    };
    let plain = at("");
    assert!(
        matches!(&plain, Err(Failure::Invalid(m)) if m.starts_with("bands.count: the top of 3 bands holds 1.8e-14"))
    );
    assert_eq!(plain, at("\n[spin]\nmoments = [0.0]\n"));
}

#[test]
fn the_first_step_starts_from_the_atoms_moments() {
    let change = |extra: &str| {
        let text = input(&ONE, &format!("{extra}\n[scf]\nmax_iterations = 1\n"));
        let Err(Failure::Unconverged(message)) = solve(&text) else {
            panic!("one step cannot meet the stop rule")
        };
        let value = message
            .split("‖Δñ‖ = ")
            .nth(1)
            .and_then(|s| s.split(' ').next());
        value
            .expect("the message names ‖Δñ‖")
            .parse::<f64>()
            .unwrap()
    };
    let (spin, plain) = (change("\n[spin]\nmoments = [2.0]\n"), change(""));
    assert!(spin > 1.2 * plain && spin < 2.0 * plain, "{spin} {plain}");
}

#[test]
fn fixed_occupations_fill_whole_bands_with_no_smearing_term() {
    let fixed = input(&ONE, "").replace(
        "smearing = \"fermi-dirac\"\nwidth_ha = 0.002\n",
        "smearing = \"fixed\"\n",
    );
    let outcome = solve(&fixed).unwrap();
    let scf = outcome.scf().unwrap();
    assert!(scf.occupations[0].iter().all(|k| k == &[2.0, 2.0]));
    assert_eq!(scf.energies.smearing_ha, 0.0);
    assert_eq!(
        scf.fermi_level_ha,
        outcome.eigenvalues_ha()[0]
            .iter()
            .map(|k| k[1])
            .fold(f64::MIN, f64::max)
    );
}

#[test]
fn a_grown_count_stops_where_a_k_point_holds_no_more_plane_waves() {
    let small = input(&ONE, "")
        .replace("cutoff_ha = 3.0", "cutoff_ha = 1.2")
        .replace("width_ha = 0.002", "width_ha = 0.2");
    let capped = solve(&small);
    assert!(
        matches!(&capped, Err(Failure::Invalid(m)) if m.starts_with("smearing: the top of 7 bands holds")
            && m.ends_with("k-point 1 has 10 plane waves, so no more bands fit; raise cutoff_ha")),
        "{capped:?}"
    );
}

#[test]
fn a_short_count_grows_even_when_the_first_step_already_meets_the_stop_rule() {
    let loose = input(&TWO, "\n[scf]\nenergy_tolerance_ha = 1000.0\n");
    let grown = solve(&loose).unwrap();
    assert!(grown.eigenvalues_ha()[0][0].len() > 5);
    assert!(top_share(&grown) <= 1e-14);
}

#[test]
fn an_r2scan_step_energy_lies_within_the_second_order_of_the_step_from_its_outputs_own_energy() {
    let stepped = |text: &str| {
        let mut steps = Vec::new();
        let outcome = run(&read_spec(text).unwrap(), synthetic_meta, |_, f| {
            steps.push(f)
        })
        .unwrap();
        (steps, outcome.scf().unwrap().energies.free_ha())
    };
    let pair = [[0.1, 0.2, 0.3], [0.55, 0.6, 0.7]];
    for (atoms, spin) in [
        (&ONE[..], ""),
        (&pair[..], "\n[spin]\nmoments = [2.0, 1.0]\n"),
    ] {
        let extra =
            format!("\n[xc]\nfunctional = \"r2scan\"\n{spin}\n[outputs]\nstep_energies = true\n");
        let (tight, _) = stepped(&input(atoms, &extra));
        for tolerance in [1e-1, 1e-2, 1e-3] {
            let scf = format!("\n[scf]\nenergy_tolerance_ha = {tolerance:e}\n");
            let (loose, own) = stepped(&input(atoms, &(extra.clone() + &scf)));
            let k = loose.len();
            assert!(k < tight.len(), "the looser run stops first");
            assert_eq!(loose[..k - 1], tight[..k - 1], "the same steps");
            let bound = 10.0 * (tolerance / 100.0_f64).powi(2);
            let gap = (tight[k - 1] - own).abs();
            assert!(
                gap <= bound,
                "{spin:?} tolerance {tolerance}: {gap:e} above {bound:e}"
            );
        }
    }
}

#[test]
fn a_step_energy_lies_within_the_second_order_of_the_step_from_its_outputs_own_energy() {
    let lda = |z: u8| {
        assert_eq!(z, 6, "only carbon is asked for");
        let mut draft = synthetic_draft();
        draft.functional = orbitar::model::Functional::Lda;
        Ok(Dataset::try_from(draft).unwrap())
    };
    let stepped = |text: &str| {
        let mut steps = Vec::new();
        let outcome = run(&read_spec(text).unwrap(), lda, |_, f| steps.push(f)).unwrap();
        (steps, outcome.scf().unwrap().energies.free_ha())
    };
    let pair = [[0.1, 0.2, 0.3], [0.55, 0.6, 0.7]];
    for (atoms, spin) in [
        (&ONE[..], ""),
        (&pair[..], "\n[spin]\nmoments = [2.0, 1.0]\n"),
    ] {
        let extra =
            format!("\n[xc]\nfunctional = \"lda\"\n{spin}\n[outputs]\nstep_energies = true\n");
        let (tight, _) = stepped(&input(atoms, &extra));
        for tolerance in [1e-1, 1e-2, 1e-3] {
            let scf = format!("\n[scf]\nenergy_tolerance_ha = {tolerance:e}\n");
            let (loose, own) = stepped(&input(atoms, &(extra.clone() + &scf)));
            let k = loose.len();
            assert!(k < tight.len(), "the looser run stops first");
            assert_eq!(loose[..k - 1], tight[..k - 1], "the same steps");
            let bound = 2.0 * (tolerance / 100.0_f64).powi(2);
            let gap = (tight[k - 1] - own).abs();
            assert!(
                gap <= bound,
                "tolerance {tolerance}: {gap:e} above {bound:e}"
            );
        }
    }
}

pub(super) type Datasets = fn(u8) -> Result<Dataset, Failure>;

const PAIR: [[f64; 3]; 2] = [[0.1, 0.2, 0.3], [0.55, 0.6, 0.7]];

fn stop_rows() -> [(&'static [[f64; 3]], &'static str, Datasets); 4] {
    [
        (&ONE, "", synthetic),
        (&PAIR, "\n[spin]\nmoments = [2.0, 1.0]\n", synthetic),
        (&ONE, "\n[xc]\nfunctional = \"r2scan\"\n", synthetic_meta),
        (
            &PAIR,
            "\n[xc]\nfunctional = \"r2scan\"\n\n[spin]\nmoments = [2.0, 1.0]\n",
            synthetic_meta,
        ),
    ]
}

struct Stopped {
    eigenvalues: Vec<f64>,
    fermi_level: f64,
    free: f64,
    terms: [f64; 6],
    steps: usize,
}

fn stopped(atoms: &[[f64; 3]], extra: &str, dataset: Datasets) -> Stopped {
    let outcome = run(
        &read_spec(&input(atoms, extra)).unwrap(),
        dataset,
        |_, _| {},
    )
    .unwrap();
    let scf = outcome.scf().unwrap();
    let e = &scf.energies;
    Stopped {
        eigenvalues: (outcome.eigenvalues_ha().iter().flatten().flatten())
            .copied()
            .collect(),
        fermi_level: scf.fermi_level_ha,
        free: e.free_ha(),
        terms: [
            e.kinetic_ha,
            e.hartree_ha,
            e.xc_ha,
            e.local_ha,
            e.one_center_ha,
            e.smearing_ha,
        ],
        steps: scf.steps,
    }
}

fn largest_gap(a: &[f64], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len());
    (a.iter().zip(b))
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f64::max)
}

#[test]
fn at_the_stop_eigenvalues_and_e_f_lie_within_0_54_terms_within_1_density_limit_of_a_tight_stop() {
    let scf = |tolerance: f64| {
        format!("\n[scf]\nenergy_tolerance_ha = {tolerance:e}\nmax_iterations = 300\n")
    };
    for (atoms, extra, dataset) in stop_rows() {
        let tight = stopped(atoms, &format!("{extra}{}", scf(1e-12)), dataset);
        for tolerance in [1e-6, 1e-8] {
            let limit = tolerance / 100.0;
            let loose = stopped(atoms, &format!("{extra}{}", scf(tolerance)), dataset);
            let shares = [
                (
                    "eigenvalues",
                    largest_gap(&loose.eigenvalues, &tight.eigenvalues),
                    0.54,
                ),
                ("E_F", (loose.fermi_level - tight.fermi_level).abs(), 0.54),
                ("F", (loose.free - tight.free).abs(), 0.01),
                ("terms", largest_gap(&loose.terms, &tight.terms), 1.0),
            ];
            for (what, gap, share) in shares {
                assert!(
                    gap <= share * limit,
                    "{extra:?} at {tolerance:e}: {what} {gap:e} above {share} × {limit:e}"
                );
            }
        }
    }
}

#[test]
fn the_eigensolver_tolerance_that_follows_the_density_change_costs_at_most_one_scf_step_over_the_dense_solver()
 {
    for (atoms, extra, dataset) in stop_rows() {
        let iterative = stopped(atoms, extra, dataset);
        let dense = stopped(
            atoms,
            &format!("{extra}\n[bands]\nsolver = \"dense\"\n"),
            dataset,
        );
        eprintln!("{extra:?}: {} {}", iterative.steps, dense.steps);
        assert!(
            iterative.steps <= dense.steps + 1,
            "{extra:?}: {} against {}",
            iterative.steps,
            dense.steps
        );
    }
}

pub(super) fn long_gapped_cell(width: f64) -> (Draft, Dataset) {
    let mut draft = synthetic_draft();
    draft.core_electrons = 4.0;
    draft.valence_electrons = 2.0;
    draft.channels[1].occupation = Some(0.0);
    for density in [&mut draft.core_density, &mut draft.pseudo_core_density] {
        for value in density {
            *value *= 2.0;
        }
    }
    let dataset = Dataset::try_from(draft).unwrap();
    let mut smeared = read_spec(&input(&ONE, "")).unwrap().draft().clone();
    smeared.cell = Cell::try_from([[6.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 0.0, 24.0]]).unwrap();
    smeared.bands = Some(8);
    smeared.max_iterations = 240;
    smeared.width_ha = Some(width);
    smeared.step_energies = true;
    (smeared, dataset)
}

fn solve_long_gapped_cell(width: f64) -> (Outcome, Vec<f64>) {
    let (draft, dataset) = long_gapped_cell(width);
    let mut trace = Vec::new();
    let outcome = run(
        &Spec::try_from(draft).unwrap(),
        |_| Ok(dataset.clone()),
        |_, free_ha| trace.push(free_ha),
    )
    .unwrap();
    (outcome, trace)
}

#[test]
fn a_gapped_long_cell_reaches_the_same_ground_state_in_fewer_steps() {
    let (outcome, _) = solve_long_gapped_cell(0.00025);
    let scf = outcome.scf().unwrap();
    let kerker_energy = -15.308_108_741_959_63;
    assert!(scf.steps <= 18, "{}", scf.steps);
    let gap = (scf.energies.free_ha() - kerker_energy).abs();
    assert!(gap < 1e-9, "free energy difference {gap:e}");
}

#[test]
fn a_gapped_long_cell_with_two_filled_bands_uses_ldos() {
    let (mut draft, _) = long_gapped_cell(0.00225);
    draft.bands = None;
    let outcome = run(&Spec::try_from(draft).unwrap(), synthetic, |_, _| {}).unwrap();
    let scf = outcome.scf().unwrap();
    assert!(scf.steps < 30, "{}", scf.steps);
    let kerker_energy = -4.065_235_373_712_384;
    let gap = (scf.energies.free_ha() - kerker_energy).abs();
    assert!(gap < 1e-9, "free energy difference {gap:e}");
}

#[test]
fn a_narrow_gap_uses_the_projected_ldos_solve_on_the_first_update() {
    let (outcome, trace) = solve_long_gapped_cell(0.003);
    let expected = [-25.827_529_402_664_254, -15.358_541_276_961_47];
    for (actual, expected) in trace[..expected.len()].iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-6, "{actual} vs {expected}");
    }
    assert!(outcome.ldos_fallback_steps().is_empty());
}

#[test]
fn a_gapped_long_cell_without_thermal_response_keeps_the_kerker_update() {
    let (smeared, dataset) = long_gapped_cell(1e-8);
    let fixed = Draft {
        smearing: Some(Smearing::Fixed),
        width_ha: None,
        ..smeared.clone()
    };
    assert_eq!(
        first_two_scf_energies(smeared, &dataset),
        first_two_scf_energies(fixed, &dataset)
    );
}

#[test]
fn a_compact_gapped_cell_keeps_the_kerker_update_for_a_localized_response() {
    let (mut draft, dataset) = long_gapped_cell(0.05);
    draft.cell = Cell::try_from([[6.7, 0.0, 0.0], [0.0, 6.7, 0.0], [0.0, 0.0, 6.7]]).unwrap();
    draft.kpoints = KPoints::list(vec![[0.0; 3]]).unwrap();
    draft.solver = Solver::Dense;
    let mut atom = dataset.draft().clone();
    for (potential, &r) in atom.local_potential.iter_mut().zip(atom.grid.radii()) {
        *potential -= 15.0 * (-r * r).exp();
    }
    let dataset = Dataset::try_from(atom).unwrap();
    let fixed = Draft {
        smearing: Some(Smearing::Fixed),
        width_ha: None,
        ..draft.clone()
    };
    let kerker = first_two_scf_energies(fixed, &dataset);
    let smeared = first_two_scf_energies(draft, &dataset);
    for (actual, expected) in smeared.into_iter().zip(kerker) {
        assert!((actual - expected).abs() < 1e-8, "{actual} vs {expected}");
    }
}

#[test]
fn a_gapped_supercell_with_repeated_thermal_response_keeps_the_kerker_update() {
    let (mut draft, dataset) = long_gapped_cell(0.001);
    draft.cell = Cell::try_from([[6.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 0.0, 19.0]]).unwrap();
    draft.atoms = vec![(6, [0.0, 0.0, 0.0]), (6, [0.0, 0.0, 0.5])];
    draft.bands = Some(10);
    draft.kpoints = KPoints::mesh([2, 1, 1], [0.0; 3]).unwrap();
    draft.solver = Solver::Dense;
    let [_, actual] = first_two_scf_energies(draft, &dataset);
    let expected = -61.727_847_903_130_03;
    assert!((actual - expected).abs() < 1e-6, "{actual} vs {expected}");
}

fn first_two_scf_energies(mut draft: Draft, dataset: &Dataset) -> [f64; 2] {
    draft.max_iterations = 2;
    let mut trace = Vec::new();
    let result = run(
        &Spec::try_from(draft).unwrap(),
        |_| Ok(dataset.clone()),
        |_, free_ha| trace.push(free_ha),
    );
    assert!(matches!(result, Err(Failure::Unconverged(_))), "{result:?}");
    trace.try_into().unwrap()
}

pub(super) fn late_switch_cell() -> (Draft, Dataset) {
    let (mut draft, dataset) = long_gapped_cell(0.001);
    draft.cell = Cell::try_from([[6.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 0.0, 26.0]]).unwrap();
    draft.atoms = vec![(6, [0.0, 0.0, 0.0]), (6, [0.0, 0.0, 0.53])];
    draft.bands = Some(10);
    draft.kpoints = KPoints::mesh([2, 1, 1], [0.0; 3]).unwrap();
    draft.solver = Solver::Dense;
    (draft, dataset)
}

#[test]
fn a_gapped_cell_can_switch_to_ldos_after_a_kerker_start() {
    let (draft, dataset) = late_switch_cell();
    let solve = |threads| {
        let mut draft = draft.clone();
        draft.threads = std::num::NonZeroUsize::new(threads);
        let mut trace = Vec::new();
        let outcome = run(
            &Spec::try_from(draft).unwrap(),
            |_| Ok(dataset.clone()),
            |_, energy| trace.push(energy),
        )
        .unwrap();
        (outcome, trace)
    };
    let (outcome, trace) = solve(1);
    let (parallel, parallel_trace) = solve(3);
    assert_eq!(trace, parallel_trace);
    assert_eq!(to_json(&outcome), to_json(&parallel));
    for (actual, expected) in [
        (trace[7], -50.375_213_079_928_08),
        (trace[8], -50.346_133_172_072_854),
    ] {
        assert!((actual - expected).abs() < 1e-6, "{actual} vs {expected}");
    }
    let free = outcome.scf().unwrap().energies.free_ha();
    assert!((free + 50.340_059_592_764_94).abs() < 1e-9, "{free}");
}

#[test]
fn a_gapped_cell_waits_for_hartree_residual_dominance_before_switching() {
    let (mut draft, dataset) = long_gapped_cell(0.002);
    draft.cell = Cell::try_from([[6.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 0.0, 19.0]]).unwrap();
    draft.atoms = vec![(6, [0.0, 0.0, 0.0]), (6, [0.0, 0.0, 0.5])];
    draft.bands = Some(10);
    draft.kpoints = KPoints::mesh([2, 1, 1], [0.0; 3]).unwrap();
    draft.solver = Solver::Dense;
    let mut trace = Vec::new();
    run(
        &Spec::try_from(draft).unwrap(),
        |_| Ok(dataset.clone()),
        |_, energy| trace.push(energy),
    )
    .unwrap();
    for (step, expected) in [
        (9, -61.492_793_298_791_38),
        (11, -61.492_966_832_755_286),
        (14, -61.492_966_923_189_81),
    ] {
        let actual = trace[step - 1];
        assert!(
            (actual - expected).abs() < 1e-10,
            "step {step}: {actual} vs {expected}"
        );
    }
}

#[test]
fn the_first_update_switches_across_six_smearing_widths() {
    let screened = (0.001, -15.579_886_183_037_724);
    let kerker = (0.00115, -24.682_223_815_353_865);
    for (width, expected) in [screened, kerker] {
        let (mut draft, dataset) = long_gapped_cell(width);
        draft.cell = Cell::try_from([[6.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 0.0, 32.0]]).unwrap();
        draft.bands = Some(16);
        let mut second = None;
        let outcome = run(
            &Spec::try_from(draft).unwrap(),
            |_| Ok(dataset.clone()),
            |step, free_ha| {
                if step == 2 {
                    second = Some(free_ha);
                }
            },
        )
        .unwrap();
        let actual = second.unwrap();
        assert!(
            (actual - expected).abs() < 1e-6,
            "{width}: {actual} vs {expected}"
        );
        assert!(outcome.ldos_fallback_steps().is_empty());
    }
}

pub(super) fn exhausted_ldos_cell() -> (Draft, Dataset) {
    let (mut draft, dataset) = long_gapped_cell(0.000065);
    draft.cell = Cell::try_from([[6.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 0.0, 64.0]]).unwrap();
    draft.bands = Some(16);
    (draft, dataset)
}

#[test]
fn an_exhausted_ldos_solve_reports_its_kerker_fallback() {
    let (mut draft, dataset) = exhausted_ldos_cell();
    let solve = |draft| {
        run(
            &Spec::try_from(draft).unwrap(),
            |_| Ok(dataset.clone()),
            |_, _| {},
        )
    };
    let outcome = solve(draft.clone()).unwrap();
    assert_eq!(outcome.ldos_fallback_steps(), &[1]);
    let json: serde_json::Value = serde_json::from_str(&to_json(&outcome)).unwrap();
    assert_eq!(json["ldos_fallback_steps"], serde_json::json!([1]));

    draft.max_iterations = 1;
    let stopped = solve(draft);
    assert!(
        matches!(&stopped, Err(Failure::Unconverged(message))
            if message.ends_with("LDOS fell back to Kerker at steps [1]")),
        "{stopped:?}"
    );
}

#[test]
fn a_cold_long_cell_with_no_empty_reported_band_names_the_band_limit() {
    let (mut draft, dataset) = long_gapped_cell(0.00025);
    draft.bands = Some(1);
    let points = (0..15)
        .map(|i| [f64::from(i) / 320.0, 0.0, 0.0])
        .chain([[0.5, 0.0, 0.0]])
        .collect();
    draft.kpoints = KPoints::list(points).unwrap();
    let result = run(
        &Spec::try_from(draft).unwrap(),
        |_| Ok(dataset.clone()),
        |_, _| {},
    );
    assert!(
        matches!(&result, Err(Failure::Invalid(message))
            if message.starts_with("bands.count: the top of 1 bands holds")),
        "{result:?}"
    );
}

#[test]
fn the_six_width_gap_boundary_selects_the_first_update() {
    use std::io::Write;

    let (mut draft, dataset) = long_gapped_cell(0.00025);
    draft.solver = Solver::Dense;
    let atomic = Spec::try_from(Draft {
        energy_tolerance_ha: 1e4,
        ..draft.clone()
    })
    .unwrap();
    let first = run(&atomic, |_| Ok(dataset.clone()), |_, _| {}).unwrap();
    assert_eq!(first.scf().unwrap().steps, 1);
    let gap = gap_above_first_band(&first);
    assert!(gap.is_finite() && gap > 0.0);
    let mut kerker_width = gap / 6.0;
    if 6.0 * kerker_width < gap {
        kerker_width = kerker_width.next_up();
    }
    while 6.0 * kerker_width.next_down() >= gap {
        kerker_width = kerker_width.next_down();
    }
    let ldos_width = kerker_width.next_down();
    assert!(6.0 * ldos_width < gap && gap <= 6.0 * kerker_width);

    let first_update = |width_ha| {
        let spec = Spec::try_from(Draft {
            width_ha: Some(width_ha),
            ..draft.clone()
        })
        .unwrap();
        let mut trace = Vec::new();
        let outcome = run(
            &spec,
            |_| Ok(dataset.clone()),
            |_, free_ha| {
                trace.push(free_ha);
            },
        )
        .unwrap();
        let halfway = trace[0].midpoint(outcome.scf().unwrap().energies.free_ha());
        (trace[1], halfway)
    };
    let (ldos, ldos_halfway) = first_update(ldos_width);
    let (kerker, kerker_halfway) = first_update(kerker_width);
    assert!(ldos > ldos_halfway, "{ldos} vs {ldos_halfway}");
    assert!(kerker < kerker_halfway, "{kerker} vs {kerker_halfway}");
    let case = if 6.0 * kerker_width == gap {
        "the exact boundary"
    } else {
        "adjacent widths"
    };
    writeln!(std::io::stdout().lock(), "Six-width gap guard used {case}").unwrap();
}

fn gap_above_first_band(outcome: &Outcome) -> f64 {
    let bands = &outcome.eigenvalues_ha()[0];
    let empty = bands.iter().map(|k| k[1]).fold(f64::INFINITY, f64::min);
    let filled = bands.iter().map(|k| k[0]).fold(f64::NEG_INFINITY, f64::max);
    empty - filled
}

#[test]
fn a_small_atomic_guess_gap_keeps_the_kerker_trajectory_as_the_gap_opens() {
    let width = 0.015;
    let (mut first, dataset) = long_gapped_cell(width);
    first.solver = Solver::Dense;
    first.energy_tolerance_ha = 1e4;
    let first = run(
        &Spec::try_from(first).unwrap(),
        |_| Ok(dataset.clone()),
        |_, _| {},
    )
    .unwrap();
    assert_eq!(first.scf().unwrap().steps, 1);
    let (mut draft, dataset) = long_gapped_cell(width);
    draft.profile = true;
    let cold = run(
        &Spec::try_from(draft).unwrap(),
        |_| Ok(dataset.clone()),
        |_, _| {},
    )
    .unwrap();
    assert!(
        gap_above_first_band(&first) < 6.0 * width && gap_above_first_band(&cold) > 6.0 * width
    );
    let updates = &cold.profile().unwrap().steps[..5];
    for update in updates {
        assert_eq!(
            update.preconditioner,
            Some(Preconditioner::Kerker),
            "the update after step {} makes the input of step {}",
            update.step,
            update.step + 1
        );
    }
    assert!(cold.ldos_fallback_steps().is_empty());
    let json: serde_json::Value = serde_json::from_str(&to_json(&cold)).unwrap();
    assert!(json.get("ldos_fallback_steps").is_none());
}

const FIVE_KPOINTS: &str = "list = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [0.25, 0.0, 0.0], [0.0, 0.25, 0.5], [0.1, 0.2, 0.3]]";

const THREE_KPOINTS: &str = "list = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0], [0.1, 0.2, 0.3]]";

const APART: [[f64; 3]; 2] = [[0.1, 0.2, 0.3], [0.62, 0.55, 0.83]];

const CROWD: [[f64; 3]; 5] = [
    [0.1, 0.2, 0.3],
    [0.62, 0.55, 0.83],
    [0.35, 0.85, 0.55],
    [0.8, 0.1, 0.45],
    [0.45, 0.4, 0.05],
];

const OPPOSED_MOMENTS: &str = "\n[spin]\nmoments = [1.5, -1.0, 1.0, -0.5, 0.5]\n";

const ALIGNED_MOMENTS: &str = "\n[spin]\nmoments = [1.0, 1.0]\n";

const LOOSE_STOP: &str = "\n[scf]\nenergy_tolerance_ha = 1e-5\n";

const R2SCAN: &str = "\n[xc]\nfunctional = \"r2scan\"\n";

const FORCES_AND_STRESS: &str = "\n[outputs]\nforces = true\nstress = true\n";

fn coarse_meta(z: u8) -> Result<Dataset, Failure> {
    assert_eq!(z, 6, "only carbon is asked for");
    let grid = RadialGrid::logarithmic(1e-3, 0.03, 334).unwrap();
    Ok(Dataset::try_from(with_core_kinetic(synthetic_draft_on(grid))).unwrap())
}

fn first_difference(a: &Value, b: &Value, path: &str) -> Option<String> {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => {
            let keys: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
            keys.into_iter()
                .find_map(|key| match (a.get(key), b.get(key)) {
                    (Some(a), Some(b)) => first_difference(a, b, &format!("{path}/{key}")),
                    _ => Some(format!("{path}/{key}")),
                })
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => (a.iter().zip(b).enumerate())
            .find_map(|(i, (a, b))| first_difference(a, b, &format!("{path}/{i}"))),
        _ => (a != b).then(|| path.to_owned()),
    }
}

fn outcome_at(
    threads: usize,
    atoms: &[[f64; 3]],
    kpoints: &str,
    extra: &str,
    datasets: Datasets,
) -> String {
    let text = input(
        atoms,
        &format!("{extra}\n[parallel]\nthreads = {threads}\n"),
    )
    .replace("list = [[0.0, 0.0, 0.0], [0.5, 0.0, 0.0]]", kpoints);
    to_json(&run(&read_spec(&text).unwrap(), datasets, |_, _| {}).unwrap())
}

fn the_outcome_is_the_same_at_every_thread_count(
    atoms: &[[f64; 3]],
    kpoints: &str,
    extra: &str,
    datasets: Datasets,
) {
    let every = std::thread::available_parallelism().unwrap().get();
    let one = outcome_at(1, atoms, kpoints, extra, datasets);
    let parsed = |json: &str| -> Value { serde_json::from_str(json).unwrap() };
    let count = kpoints.matches("], [").count() + 1;
    assert_eq!(
        parsed(&one)["kpoints_fractional"].as_array().map(Vec::len),
        Some(count)
    );
    for threads in [3, every] {
        let other = outcome_at(threads, atoms, kpoints, extra, datasets);
        assert!(
            other == one,
            "{extra:?}: 1 and {threads} threads differ first at {:?}",
            first_difference(&parsed(&one), &parsed(&other), "")
        );
    }
}

#[test]
fn a_pbe_spin_cell_of_ten_occupied_bands_has_the_same_outcome_forces_and_stress_at_every_thread_count()
 {
    the_outcome_is_the_same_at_every_thread_count(
        &CROWD,
        THREE_KPOINTS,
        &format!("{OPPOSED_MOMENTS}{FORCES_AND_STRESS}"),
        synthetic,
    );
}

#[test]
fn an_r2scan_cell_has_the_same_outcome_forces_and_stress_at_every_thread_count() {
    the_outcome_is_the_same_at_every_thread_count(
        &APART,
        FIVE_KPOINTS,
        &format!("{R2SCAN}{FORCES_AND_STRESS}"),
        coarse_meta,
    );
}

#[test]
fn an_r2scan_spin_cell_has_the_same_outcome_at_every_thread_count() {
    the_outcome_is_the_same_at_every_thread_count(
        &APART,
        THREE_KPOINTS,
        &format!("{R2SCAN}{ALIGNED_MOMENTS}{LOOSE_STOP}"),
        coarse_meta,
    );
}
