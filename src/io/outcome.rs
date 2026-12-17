use crate::ks::{Counts, Outcome, Preconditioner, Probed, Profile, Transforms};
use serde_json::{Value, json};

pub fn to_json(outcome: &Outcome) -> String {
    fields(outcome).to_string()
}

pub(super) fn fields(outcome: &Outcome) -> Value {
    let mut fields = json!({
        "basis_sizes": outcome.basis_sizes(),
        "eigenvalues_ha": outcome.eigenvalues_ha(),
        "kpoints_fractional": outcome.kpoints().points(),
        "kpoint_weights": outcome.kpoints().weights(),
    });
    if let (Some(scf), Some(map)) = (outcome.scf(), fields.as_object_mut()) {
        let e = &scf.energies;
        for (key, value) in [
            ("free_energy_ha", json!(e.free_ha())),
            ("internal_energy_ha", json!(e.internal_ha())),
            ("kinetic_energy_ha", json!(e.kinetic_ha)),
            ("hartree_energy_ha", json!(e.hartree_ha)),
            ("xc_energy_ha", json!(e.xc_ha)),
            ("ewald_energy_ha", json!(e.ewald_ha)),
            ("psp_core_energy_ha", json!(e.psp_core_ha)),
            ("local_energy_ha", json!(e.local_ha)),
            ("one_center_energy_ha", json!(e.one_center_ha)),
            ("smearing_energy_ha", json!(e.smearing_ha)),
            ("fermi_level_ha", json!(scf.fermi_level_ha)),
            ("occupations", json!(scf.occupations)),
            ("scf_steps", json!(scf.steps)),
        ] {
            map.insert(key.to_owned(), value);
        }
        if let Some(step) = outcome.resumed_at_step() {
            map.insert("resumed_at_step".to_owned(), json!(step));
        }
        if let Some(moment) = scf.magnetization_bohr_magneton {
            map.insert("magnetization_bohr_magneton".to_owned(), json!(moment));
        }
        if let Some(forces) = &scf.forces_ha_bohr {
            map.insert("forces_ha_bohr".to_owned(), json!(forces));
        }
        if let Some(stress) = &scf.stress_ha_bohr3 {
            map.insert("stress_ha_bohr3".to_owned(), json!(stress));
        }
        if !outcome.ldos_fallback_steps().is_empty() {
            map.insert(
                "ldos_fallback_steps".to_owned(),
                json!(outcome.ldos_fallback_steps()),
            );
        }
    }
    if let (Some(d), Some(map)) = (outcome.discretization(), fields.as_object_mut()) {
        let operations: Vec<Value> = (d.operations.iter())
            .map(|(rotation, translation)| json!({ "rotation": rotation, "translation": translation }))
            .collect();
        let hex = |h: u64| format!("{h:016x}");
        map.insert(
            "discretization".to_owned(),
            json!({
                "operations": operations,
                "coarse_grid": d.coarse_grid,
                "fine_grid": d.fine_grid,
                "plane_waves": hex(d.plane_waves),
                "density_spheres": d.density_spheres.map(hex),
                "nyquist": d.nyquist,
            }),
        );
    }
    if let (Some(p), Some(map)) = (outcome.profile(), fields.as_object_mut()) {
        map.insert("profile".to_owned(), profile(p));
    }
    fields
}

fn profile(p: &Profile) -> Value {
    let steps: Vec<Value> = (p.steps.iter())
        .map(|s| {
            let mut step = counts(&s.counts, None);
            for (key, value) in [
                ("step", json!(s.step)),
                ("elapsed_seconds", json!(s.since_solver_entry.as_secs_f64())),
                ("free_energy_ha", json!(s.free_energy_ha)),
                ("density_residual", json!(s.density_residual)),
                ("eigensolver_tolerance", json!(s.eigensolver_tolerance)),
                ("open_solves", json!(s.open_solves)),
                ("stop_resolves", json!(s.stop_resolves)),
                (
                    "preconditioner",
                    json!(s.preconditioner.map(|p| match p {
                        Preconditioner::Kerker => "kerker",
                        Preconditioner::Ldos => "ldos",
                    })),
                ),
            ] {
                step[key] = value;
            }
            step
        })
        .collect();
    let s = &p.seconds;
    let t = &s.band_tasks;
    json!({
        "setup": counts(&p.setup, None),
        "steps": steps,
        "finish": counts(&p.finish, None),
        "total": counts(&p.total(), Some((p.coarse_grid, p.fine_grid))),
        "seconds": {
            "io": 0.0,
            "setup": s.setup.as_secs_f64(),
            "potential": s.potential.as_secs_f64(),
            "bands": s.bands.as_secs_f64(),
            "output_density": s.output_density.as_secs_f64(),
            "mixing": s.mixing.as_secs_f64(),
            "forces": s.forces.as_secs_f64(),
            "stress": s.stress.as_secs_f64(),
            "band_tasks": {
                "local_h": t.local_h.as_secs_f64(),
                "nonlocal_h_s": t.nonlocal_h_s.as_secs_f64(),
                "gram": t.gram.as_secs_f64(),
                "orthonormalization": t.orthonormalization.as_secs_f64(),
                "eigensolve": t.eigensolve.as_secs_f64(),
                "rotation": t.rotation.as_secs_f64(),
                "residual_preconditioner": t.residual_preconditioner.as_secs_f64(),
            },
        },
    })
}

fn counts(c: &Counts, grids: Option<([usize; 3], [usize; 3])>) -> Value {
    let ffts = |t: &Transforms, grid: Option<[usize; 3]>| {
        let mut v = json!({ "forward": t.forward, "inverse": t.inverse });
        if let Some(grid) = grid {
            v["grid"] = json!(grid);
        }
        v
    };
    let r = &c.rayleigh_ritz;
    json!({
        "eigensolver_iterations": c.eigensolver_iterations,
        "h_columns": c.h_columns,
        "s_columns": c.s_columns,
        "ffts": {
            "coarse": ffts(&c.coarse_ffts, grids.map(|g| g.0)),
            "fine": ffts(&c.fine_ffts, grids.map(|g| g.1)),
        },
        "rayleigh_ritz": {
            "solves": r.solves(),
            "dimension_max": r.dimension_max(),
            "dimension_cubed_sum": r.dimension_cubed_sum(),
        },
        "density_evaluations": c.density_evaluations,
        "potential_builds": c.potential_builds,
    })
}

pub fn probe_json(probed: &Probed) -> String {
    match probed {
        Probed::EwaldEnergy(e) => json!({ "ewald_energy_ha": e }),
        Probed::HartreeEnergy(e) => json!({ "hartree_energy_ha": e }),
        Probed::XcEnergyDensity(points) => json!({ "xc_energy_density_ha_bohr3": points }),
        Probed::PawXc { xc_ha, d_ha } => json!({ "paw_xc_energy_ha": xc_ha, "paw_xc_d_ha": d_ha }),
    }
    .to_string()
}
