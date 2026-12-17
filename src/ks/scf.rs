use super::crystal::{Bands, Crystal, Density, Field, Settled, Start, Vectors};
use super::diagnosis::Diagnosis;
use super::mixer::MIXING_DAMPING;
use super::profile::{Counts, Mark, Preconditioner, Profile, Seconds, StepProfile};
use super::snapshot::{CheckpointFiles, OpenCheckpoint, Snapshot};
use super::{Discretization, Failure, Mixer, MixingFailure, Occupied, Scf, Weight, occupy};
use crate::model::{Draft, KPoints, Smearing, Spec};
use crate::paw::Dataset;
use crate::pw::{BandStop, NonFinite, Pool, timed};
use std::num::NonZeroUsize;
use std::ops::RangeFrom;
use std::time::Instant;

const SCF_OPEN_BANDS: usize = 5;
const BANDS_PER_OPEN_BAND: usize = 4;
const FIRST_EIGENSOLVER_RESIDUAL_TOLERANCE: f64 = 2.5e-2;
const EIGENSOLVER_TOLERANCE_PER_DENSITY_CHANGE: f64 = 0.02;
const EIGENSOLVER_TOLERANCE_BOUNDS: [f64; 2] = [1e-13, 5e-3];
const EXTRA_BANDS_AT_REPORTED_EDGE: usize = 3;
const ATOMS_PER_BAND: usize = 2;
const MOMENT_PER_EXTRA_BAND: f64 = 2.0;
const BAND_GROWTH_DIVISOR: usize = 5;
const EMPTY: f64 = 1e-14;
const LDOS_CONFIRMATION_STEPS: usize = 2;
const DENSITY_RESIDUAL_TOLERANCE_DIVISOR: f64 = 100.0;
const ONSITE_RESIDUAL_TOLERANCE_DIVISOR: f64 = 10.0;
const KINETIC_RESIDUAL_TOLERANCE_DIVISOR: f64 = 100.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Energies {
    pub kinetic_ha: f64,
    pub hartree_ha: f64,
    pub xc_ha: f64,
    pub ewald_ha: f64,
    pub psp_core_ha: f64,
    pub local_ha: f64,
    pub one_center_ha: f64,
    pub smearing_ha: f64,
}

impl Energies {
    pub fn internal_ha(&self) -> f64 {
        self.kinetic_ha
            + self.hartree_ha
            + self.xc_ha
            + self.ewald_ha
            + self.psp_core_ha
            + self.local_ha
            + self.one_center_ha
    }

    pub fn free_ha(&self) -> f64 {
        self.internal_ha() + self.smearing_ha
    }
}

pub(super) struct Ground {
    pub(super) kpoints: KPoints,
    pub(super) basis_sizes: Vec<usize>,
    pub(super) eigenvalues: Vec<Vec<Vec<f64>>>,
    pub(super) scf: Scf,
    pub(super) resumed_at_step: Option<usize>,
    pub(super) ldos_fallback_steps: Vec<usize>,
    pub(super) diagnosis: Option<Diagnosis>,
    pub(super) discretization: Option<Discretization>,
    pub(super) profile: Option<Profile>,
}

pub(super) struct Warm {
    settings: Draft,
    kpoints: KPoints,
    free: Density,
    solution: Solution,
}

struct Solution {
    reported: usize,
    vectors: Vec<Vec<Vectors>>,
    output: Density,
}

pub(super) struct Iteration<G> {
    pub(super) guesses: Vec<Vec<G>>,
    pub(super) state: State,
}

pub(super) struct State {
    pub(super) step: usize,
    pub(super) reported: usize,
    pub(super) input: Density,
    pub(super) mixer: Mixer,
    pub(super) tolerance: f64,
    pub(super) smallest_density_change: f64,
    pub(super) ldos_mode: LdosMode,
    pub(super) ldos_fallback_steps: Vec<usize>,
    pub(super) seeds: RangeFrom<u64>,
    pub(super) change: (f64, f64, f64),
    pub(super) bands_converged: bool,
    pub(super) still_growing: bool,
}

struct ScfProblem<'a> {
    crystal: &'a Crystal<'a>,
    pool: Option<Pool>,
    draft: &'a Draft,
    thinnest: usize,
    fewest: usize,
    mixing: Vec<Weight>,
    smearing: Smearing,
    smeared: bool,
    width: f64,
    adaptive: bool,
    valence: usize,
    most: usize,
    weights: &'a [f64],
    can_use_ldos: bool,
    stops: (f64, f64, f64),
    entry: Instant,
}

pub(super) fn ground_state(
    spec: &Spec,
    datasets: &[Dataset],
    warm: Option<&Warm>,
    diagnose: bool,
    mut on_step: impl FnMut(usize, f64),
) -> Result<(Ground, Warm), Failure> {
    let entry = Instant::now();
    let draft = spec.draft();
    let pool = pool(spec.threads()).map_err(Failure::Unsupported)?;
    let crystal = on(pool.as_ref(), || Crystal::assembled(spec, datasets))?;
    let smearing = draft.smearing.unwrap_or(Smearing::Fixed);
    let smeared = smearing != Smearing::Fixed;
    let reported = match draft.bands {
        Some(n) => n,
        None if !smeared => (crystal.electrons / 2.0).ceil() as usize,
        None => {
            let net_spin_moment: f64 = draft.moments.iter().flatten().sum();
            (crystal.electrons.ceil() as usize).div_ceil(2)
                + draft.atoms.len().div_ceil(ATOMS_PER_BAND)
                + (net_spin_moment.abs() / MOMENT_PER_EXTRA_BAND).ceil() as usize
        }
    };
    let (thinnest, fewest) = (crystal.points.iter().map(|p| p.fft.len()).enumerate())
        .min_by_key(|&(_, n)| n)
        .unwrap_or((0, 0));
    if fewest < reported + EXTRA_BANDS_AT_REPORTED_EDGE {
        return Err(Failure::Invalid(format!(
            "bands.count: {reported} bands and {EXTRA_BANDS_AT_REPORTED_EDGE} above them, but k-point {thinnest} has {fewest} plane waves"
        )));
    }
    let free = on(pool.as_ref(), || crystal.guess());
    let settings = Draft {
        atoms: draft.atoms.iter().map(|&(z, _)| (z, [0.0; 3])).collect(),
        ..draft.clone()
    };
    let warm = warm.filter(|w| w.settings == settings && w.kpoints == crystal.kpoints);
    let mut store = draft
        .checkpoint
        .as_ref()
        .map(|setting| setting.open(draft, datasets))
        .transpose()?;
    let (fresh, mixing) = Iteration::fresh(&crystal, reported, warm, &free);
    let valence = (crystal.electrons / 2.0) as usize;
    let can_use_ldos = warm.is_none()
        && smearing == Smearing::FermiDirac
        && crystal.spins == 1
        && fresh.state.input.kinetic.is_none()
        && crystal.electrons == 2.0 * valence as f64
        && mixing.iter().any(strongly_damped);
    let stops = (
        draft.energy_tolerance_ha / DENSITY_RESIDUAL_TOLERANCE_DIVISOR,
        draft.energy_tolerance_ha / ONSITE_RESIDUAL_TOLERANCE_DIVISOR,
        draft.energy_tolerance_ha / KINETIC_RESIDUAL_TOLERANCE_DIVISOR,
    );
    let problem = ScfProblem {
        crystal: &crystal,
        smearing,
        smeared,
        width: draft.width_ha.unwrap_or(0.0),
        adaptive: draft.bands.is_none() && smeared,
        valence,
        most: fewest - EXTRA_BANDS_AT_REPORTED_EDGE,
        weights: crystal.kpoints.weights(),
        pool,
        draft,
        thinnest,
        fewest,
        mixing,
        can_use_ldos,
        stops,
        entry,
    };
    let restored = store.as_ref().and_then(|store| {
        Snapshot::restored(
            &store.load()?,
            &crystal,
            problem.most,
            &free,
            &problem.mixing,
        )
    });
    let resumed_at_step = restored.as_ref().map(|it| it.state.step);
    let mut it = restored.map(Iteration::into_starts).unwrap_or(fresh);
    let [coarse_grid, fine_grid] = crystal.grids();
    let mut profile = Profile {
        coarse_grid,
        fine_grid,
        setup: Counts::between(Mark::default(), crystal.mark()),
        steps: Vec::new(),
        finish: Counts::default(),
        seconds: Seconds {
            setup: entry.elapsed(),
            ..Seconds::default()
        },
    };
    let io_error = |e: std::io::Error| Failure::Invalid(format!("checkpoint: {e}"));
    let (mut ground, solution) = loop {
        if it.state.step >= draft.max_iterations {
            return Err(it.state.unconverged(problem.stops));
        }
        match problem.advance(it, diagnose, &mut on_step, &mut profile)? {
            Advance::Continue(next) => {
                if let Some(store) = store.as_mut().filter(|s| s.due()) {
                    store.save(|out| next.write(out)).map_err(io_error)?;
                }
                it = next.into_starts();
            }
            Advance::Done(ground, solution) => break (*ground, solution),
        }
    };
    if let Some(store) = store {
        store.clear();
    }
    ground.resumed_at_step = resumed_at_step;
    ground.profile = draft.profile.then_some(profile);
    let next = Warm {
        settings,
        kpoints: crystal.kpoints.clone(),
        free,
        solution,
    };
    Ok((ground, next))
}

enum Advance {
    Continue(Snapshot),
    Done(Box<Ground>, Solution),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LdosMode {
    Off,
    Watching(usize),
    On,
}

impl Iteration<Start> {
    fn fresh(
        crystal: &Crystal<'_>,
        mut reported: usize,
        warm: Option<&Warm>,
        free: &Density,
    ) -> (Self, Vec<Weight>) {
        let mut seeds = 1..;
        let (guesses, input): (Vec<Vec<Start>>, _) = match warm {
            Some(w) => {
                reported = w.solution.reported;
                let vectors = (w.solution.vectors.iter())
                    .map(|spin| spin.iter().map(|v| Start::Warm(v.clone())).collect())
                    .collect();
                (vectors, w.solution.output.moved(&w.free, free))
            }
            None => {
                let atomic = (0..crystal.spins)
                    .map(|_| {
                        (crystal.points.iter().zip(seeds.by_ref()))
                            .map(|(_, seed)| Start::Atoms {
                                columns: reported + EXTRA_BANDS_AT_REPORTED_EDGE,
                                seed,
                            })
                            .collect()
                    })
                    .collect();
                (atomic, free.clone())
            }
        };
        let (_, mixing): (Vec<f64>, Vec<Weight>) = crystal.components(&input).into_iter().unzip();
        let mixer = Mixer::damped(&mixing);
        (
            Self {
                guesses,
                state: State {
                    step: 0,
                    reported,
                    input,
                    mixer,
                    seeds,
                    tolerance: FIRST_EIGENSOLVER_RESIDUAL_TOLERANCE,
                    smallest_density_change: f64::INFINITY,
                    ldos_mode: LdosMode::Off,
                    ldos_fallback_steps: Vec::new(),
                    change: (f64::INFINITY, f64::INFINITY, f64::INFINITY),
                    bands_converged: false,
                    still_growing: false,
                },
            },
            mixing,
        )
    }
}

impl ScfProblem<'_> {
    fn solved(
        &self,
        field: &Field,
        guesses: Vec<Vec<Start>>,
        stop: BandStop,
        input: &Density,
        seconds: &mut Seconds,
        counts: &mut Counts,
    ) -> Result<Solved, SolveFailure> {
        let (crystal, pool) = (self.crystal, self.pool.as_ref());
        let bands = timed(Some(&mut seconds.bands), || {
            crystal.bands(pool, field, guesses, stop)
        })
        .map_err(SolveFailure::NonFinite)?;
        for b in bands.iter().flatten() {
            *counts += b.counts;
            seconds.band_tasks += b.tasks;
        }
        let eigenvalues: Vec<Vec<Vec<f64>>> = (bands.iter())
            .map(|spin| {
                (spin.iter())
                    .map(|b| b.values[..stop.converged].to_vec())
                    .collect()
            })
            .collect();
        let occupied = occupy(
            self.smearing,
            self.width,
            &eigenvalues,
            self.weights,
            crystal.electrons,
        )
        .map_err(SolveFailure::Occupations)?;
        let counted = occupied.counted();
        let (output, kinetic_ha) = timed(Some(&mut seconds.output_density), || {
            on(pool, || crystal.output(&bands, &counted))
        });
        let change = crystal.change(input, &output);
        Ok(Solved {
            bands,
            eigenvalues,
            occupied,
            counted,
            output,
            kinetic_ha,
            change,
        })
    }

    fn density_values(&self, density: &Density) -> Vec<f64> {
        self.crystal
            .components(density)
            .into_iter()
            .map(|(value, _)| value)
            .collect()
    }

    fn advance(
        &self,
        it: Iteration<Start>,
        diagnose: bool,
        on_step: &mut impl FnMut(usize, f64),
        profile: &mut Profile,
    ) -> Result<Advance, Failure> {
        let Iteration { guesses, state } = it;
        let State {
            step,
            reported,
            mut input,
            mut mixer,
            mut seeds,
            mut tolerance,
            mut smallest_density_change,
            mut ldos_mode,
            mut ldos_fallback_steps,
            ..
        } = state;
        let step = step + 1;
        let crystal = self.crystal;
        let pool = &self.pool;
        let draft = self.draft;
        let before = crystal.mark();
        let used_tolerance = tolerance;
        let seconds = &mut profile.seconds;
        let mut counts = Counts::default();
        let field = timed(Some(&mut seconds.potential), || {
            on(pool.as_ref(), || {
                crystal.field(&input, &crystal.fine(&input))
            })
        });
        let open = match step {
            1 => 0,
            _ => SCF_OPEN_BANDS.min(reported / BANDS_PER_OPEN_BAND),
        };
        let stop = BandStop {
            converged: reported,
            open,
            tolerance,
        };
        let first = self
            .solved(&field, guesses, stop, &input, seconds, &mut counts)
            .map_err(|failure| failure.at(step))?;
        let open_solves = first.open_solves();
        let stop_resolves = usize::from(needs_strict_solve(&first, self.stops));
        let solved = match stop_resolves {
            0 => first,
            _ => {
                let strict = BandStop { open: 0, ..stop };
                let warm = first.into_warm_starts();
                self.solved(&field, warm, strict, &input, seconds, &mut counts)
                    .map_err(|failure| failure.at(step))?
            }
        };
        let converged = solved.settled().all(|s| s == Settled::Strict);
        let Solved {
            bands,
            eigenvalues,
            occupied,
            counted,
            output,
            kinetic_ha,
            change,
        } = solved;
        let top = top_share(&occupied.occupations, crystal.spins);
        let short = self.smeared && holds_charge(top);
        let grown = match short && self.adaptive && step > 1 {
            true => (reported
                + EXTRA_BANDS_AT_REPORTED_EDGE.max(reported.div_ceil(BAND_GROWTH_DIVISOR)))
            .min(self.most),
            false => reported,
        };
        let growing = self.adaptive && short && reported < self.most;
        let done = below(change, self.stops) && converged && !growing;
        let terms = |of: &Field| Energies {
            kinetic_ha,
            hartree_ha: of.hartree_ha,
            xc_ha: of.xc_ha,
            ewald_ha: crystal.ewald_ha,
            psp_core_ha: crystal.psp_core_ha,
            local_ha: of.local_ha,
            one_center_ha: of.one_center_ha,
            smearing_ha: occupied.smearing_ha,
        };
        let energies = done.then(|| {
            let produced = timed(Some(&mut seconds.potential), || {
                on(pool.as_ref(), || {
                    crystal.field(&output, &crystal.fine(&output))
                })
            });
            terms(&produced)
        });
        let free_ha = (draft.step_energies || draft.profile).then(|| match &energies {
            Some(energies) => energies.free_ha(),
            None => terms(&field).free_ha() + crystal.first_order_ha(&field, &input, &output),
        });
        let since_solver_entry = self.entry.elapsed();
        if let Some(free_ha) = free_ha.filter(|_| draft.step_energies) {
            on_step(step, free_ha);
        }
        let mut record = |counts: Counts, preconditioner| {
            if let Some(free_energy_ha) = free_ha.filter(|_| draft.profile) {
                let mut counts = counts;
                counts += Counts::between(before, crystal.mark());
                profile.steps.push(StepProfile {
                    step,
                    since_solver_entry,
                    free_energy_ha,
                    density_residual: change.0,
                    eigensolver_tolerance: used_tolerance,
                    preconditioner,
                    open_solves,
                    stop_resolves,
                    counts,
                });
            }
        };
        if let Some(energies) = energies {
            let free_dc_ha =
                terms(&field).free_ha() + crystal.first_order_ha(&field, &input, &output);
            if short && self.adaptive {
                let (thinnest, fewest) = (self.thinnest, self.fewest);
                return Err(Failure::Invalid(format!(
                    "smearing: the top of {reported} bands holds {top:.1e} of a state, above {EMPTY:.0e}; k-point \
                     {thinnest} has {fewest} plane waves, so no more bands fit; raise cutoff_ha"
                )));
            }
            if short {
                return Err(Failure::Invalid(format!(
                    "bands.count: the top of {reported} bands holds {top:.1e} of a state, above {EMPTY:.0e}; compute \
                     more bands"
                )));
            }
            record(counts, None);
            let finish_from = crystal.mark();
            let seconds = &mut profile.seconds;
            let held = |spin: &[Vec<f64>]| -> f64 {
                (spin.iter().zip(self.weights))
                    .map(|(k, w)| w * k.iter().sum::<f64>())
                    .sum()
            };
            let magnetization_bohr_magneton = match occupied.occupations.as_slice() {
                [up, down] => Some(held(up) - held(down)),
                _ => None,
            };
            let forces_ha_bohr = timed(Some(&mut seconds.forces), || {
                (draft.forces)
                    .then(|| on(pool.as_ref(), || crystal.forces(&output, &bands, &counted)))
                    .transpose()
            })?;
            let stress_ha_bohr3 = timed(Some(&mut seconds.stress), || {
                (draft.stress)
                    .then(|| on(pool.as_ref(), || crystal.stress(&output, &bands, &counted)))
                    .transpose()
            })?;
            let diagnosis = diagnose.then(|| on(pool.as_ref(), || crystal.diagnosis(&output)));
            profile.finish = Counts::between(finish_from, crystal.mark());
            let ground = Ground {
                kpoints: crystal.kpoints.clone(),
                basis_sizes: crystal.points.iter().map(|p| p.fft.len()).collect(),
                eigenvalues,
                scf: Scf {
                    energies,
                    fermi_level_ha: occupied.fermi_ha,
                    occupations: occupied.occupations,
                    magnetization_bohr_magneton,
                    forces_ha_bohr,
                    stress_ha_bohr3,
                    steps: step,
                    free_dc_ha,
                    kinetic_density_integral_ha: crystal.kinetic_integral_ha(&output),
                },
                ldos_fallback_steps,
                resumed_at_step: None,
                diagnosis,
                discretization: draft.discretization.then(|| crystal.discretization()),
                profile: None,
            };
            let solution = Solution {
                reported,
                vectors: (bands.into_iter())
                    .map(|spin| spin.into_iter().map(|b| b.vectors).collect())
                    .collect(),
                output,
            };
            return Ok(Advance::Done(Box::new(ground), solution));
        }
        let added = grown - reported;
        let switch_ldos = match &mut ldos_mode {
            LdosMode::Watching(long_wave_steps) => {
                let long_wave = added == 0
                    && Mixer::residual_favors_ldos(change.0, smallest_density_change, || {
                        has_band_gap(&eigenvalues[0], self.valence, self.width)
                            .then(|| crystal.kerker_hartree_powers(&input, &output))
                    });
                *long_wave_steps = if long_wave { *long_wave_steps + 1 } else { 0 };
                *long_wave_steps >= LDOS_CONFIRMATION_STEPS
                    && mixer.has_full_older_residual_window()
            }
            _ => false,
        };
        let eligible = if step == 1 {
            self.can_use_ldos
                && self.valence < reported
                && has_band_gap(&eigenvalues[0], self.valence, self.width)
        } else {
            ldos_mode == LdosMode::On || switch_ldos
        };
        let mut ldos = if added == 0 && eligible {
            timed(Some(&mut seconds.output_density), || {
                on(pool.as_ref(), || {
                    crystal.thermal_density(&bands, &eigenvalues[0], occupied.fermi_ha, self.width)
                })
            })
        } else {
            None
        };
        if step == 1 {
            ldos = ldos.filter(|l| crystal.has_long_wave_ldos(l));
            ldos_mode = if ldos.is_some() {
                LdosMode::On
            } else if eligible {
                LdosMode::Watching(0)
            } else {
                LdosMode::Off
            };
        } else if switch_ldos {
            ldos_mode = LdosMode::Off;
        }
        if added == 0 {
            smallest_density_change = smallest_density_change.min(change.0);
            tolerance = (EIGENSOLVER_TOLERANCE_PER_DENSITY_CHANGE * smallest_density_change).clamp(
                EIGENSOLVER_TOLERANCE_BOUNDS[0],
                EIGENSOLVER_TOLERANCE_BOUNDS[1],
            );
        }
        let guesses = (bands.into_iter())
            .map(|spin| {
                (spin.into_iter().zip(seeds.by_ref()))
                    .map(|(b, seed)| b.vectors.widened(added, seed))
                    .collect()
            })
            .collect();
        let mut preconditioner = None;
        if added == 0 {
            let mixing = &mut seconds.mixing;
            input = timed(Some(mixing), || {
                on(pool.as_ref(), || {
                    let (x, y) = (self.density_values(&input), self.density_values(&output));
                    let damped = ldos
                        .as_deref()
                        .and_then(|l| crystal.ldos_residual(l, &x, &y));
                    let mixed = match damped {
                        Some(damped) => {
                            if switch_ldos {
                                ldos_mode = LdosMode::On;
                                mixer = Mixer::damped(&self.mixing);
                            }
                            preconditioner = Some(Preconditioner::Ldos);
                            mixer.next_damped(&x, damped)
                        }
                        None => {
                            preconditioner = Some(Preconditioner::Kerker);
                            if ldos_mode == LdosMode::On || switch_ldos {
                                ldos_fallback_steps.push(step);
                            }
                            mixer.next(&x, &y)
                        }
                    };
                    mixed.map(|mixed| crystal.density(&mixed))
                })
            })
            .map_err(|failure| {
                at_step(
                    step,
                    match failure {
                        MixingFailure::NonFinite => {
                            "the density mixing met a non-finite value; the SCF diverged"
                        }
                        MixingFailure::NoConvergence => {
                            "the density mixing's singular value or eigenvalue solve did not converge"
                        }
                    },
                )
            })?;
        }
        record(counts, preconditioner);
        Ok(Advance::Continue(Iteration {
            guesses,
            state: State {
                step,
                reported: grown,
                input,
                mixer,
                seeds,
                tolerance,
                smallest_density_change,
                ldos_mode,
                ldos_fallback_steps,
                change,
                bands_converged: converged,
                still_growing: growing,
            },
        }))
    }
}

impl State {
    fn unconverged(&self, (density_stop, onsite_stop, kinetic_stop): (f64, f64, f64)) -> Failure {
        let Self {
            change,
            input,
            reported,
            bands_converged,
            still_growing,
            ldos_fallback_steps,
            ..
        } = self;
        let changes = [
            ("‖Δñ‖", change.0, density_stop),
            ("max |Δρ_ij|", change.1, onsite_stop),
            ("‖Δτ̃‖", change.2, kinetic_stop),
        ];
        let changes = &changes[..if input.kinetic.is_some() { 3 } else { 2 }];
        let each: Vec<String> = (changes.iter())
            .map(|(name, value, limit)| format!("{name} = {value:.1e} (limit {limit:.0e})"))
            .collect();
        let mut unmet: Vec<&str> = (changes.iter())
            .filter(|&&(_, value, limit)| !below_limit(value, limit))
            .map(|&(name, _, _)| name)
            .collect();
        if !bands_converged {
            unmet.push("the bands' convergence");
        }
        if *still_growing {
            unmet.push("the band count, still growing");
        }
        let last = each.len() - 1;
        let mut message = format!(
            "scf.max_iterations: {} steps, at {reported} bands, leave {}{}{}; not met: {}",
            self.step,
            each[..last].join(", "),
            if last > 1 { ", and " } else { " and " },
            each[last],
            unmet.join(", ")
        );
        if !ldos_fallback_steps.is_empty() {
            message.push_str(&format!(
                ". LDOS fell back to Kerker at steps {ldos_fallback_steps:?}"
            ));
        }
        Failure::Unconverged(message)
    }
}

struct Solved {
    bands: Vec<Vec<Bands>>,
    eigenvalues: Vec<Vec<Vec<f64>>>,
    occupied: Occupied,
    counted: Vec<Vec<Vec<f64>>>,
    output: Density,
    kinetic_ha: f64,
    change: (f64, f64, f64),
}

impl Solved {
    fn settled(&self) -> impl Iterator<Item = Settled> + '_ {
        self.bands.iter().flatten().map(|b| b.settled)
    }

    fn into_warm_starts(self) -> Vec<Vec<Start>> {
        (self.bands.into_iter())
            .map(|spin| spin.into_iter().map(|b| Start::Warm(b.vectors)).collect())
            .collect()
    }

    fn open_solves(&self) -> usize {
        self.settled().filter(|&s| s == Settled::Open).count()
    }
}

fn needs_strict_solve(solved: &Solved, stops: (f64, f64, f64)) -> bool {
    solved.open_solves() > 0 && below(solved.change, stops)
}

fn strongly_damped(weight: &Weight) -> bool {
    weight.damping < 0.5 * MIXING_DAMPING
}

impl Iteration<Vectors> {
    fn into_starts(self) -> Iteration<Start> {
        Iteration {
            state: self.state,
            guesses: self
                .guesses
                .into_iter()
                .map(|spin| spin.into_iter().map(Start::Warm).collect())
                .collect(),
        }
    }
}

enum SolveFailure {
    NonFinite(NonFinite),
    Occupations(String),
}

impl SolveFailure {
    fn at(self, step: usize) -> Failure {
        match self {
            Self::NonFinite(cause) => at_step(
                step,
                &format!("the band solve met a non-finite {cause}; the SCF diverged"),
            ),
            Self::Occupations(message) => Failure::Invalid(message),
        }
    }
}

fn at_step(step: usize, cause: &str) -> Failure {
    Failure::Unconverged(format!("scf: step {step}: {cause}"))
}

fn has_band_gap(bands: &[Vec<f64>], valence: usize, width: f64) -> bool {
    const MINIMUM_GAP_IN_SMEARING_WIDTHS: f64 = 6.0;
    let (occupied, empty) = bands.iter().fold(
        (f64::NEG_INFINITY, f64::INFINITY),
        |(occupied, empty), k| (occupied.max(k[valence - 1]), empty.min(k[valence])),
    );
    empty - occupied > MINIMUM_GAP_IN_SMEARING_WIDTHS * width
}

fn pool(threads: NonZeroUsize) -> Result<Option<Pool>, String> {
    if threads.get() == 1 {
        return Ok(None);
    }
    Pool::try_from(threads.get())
        .map(Some)
        .map_err(|e| format!("parallel.threads: {e}"))
}

fn on<R: Send>(pool: Option<&Pool>, op: impl FnOnce() -> R + Send) -> R {
    match pool {
        Some(pool) => pool.run(op),
        None => op(),
    }
}

fn top_share(occupations: &[Vec<Vec<f64>>], spins: usize) -> f64 {
    let full = 2.0 / spins as f64;
    (occupations.iter().flatten())
        .filter_map(|k| k.last())
        .map(|f| f / full)
        .fold(0.0, f64::max)
}

fn holds_charge(share: f64) -> bool {
    share > EMPTY
}

fn below(change: (f64, f64, f64), bounds: (f64, f64, f64)) -> bool {
    below_limit(change.0, bounds.0)
        && below_limit(change.1, bounds.1)
        && below_limit(change.2, bounds.2)
}

fn below_limit(change: f64, limit: f64) -> bool {
    change < limit
}
