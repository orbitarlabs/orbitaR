use crate::harness::reference::Observable;
use crate::{
    Env, Findings,
    harness::rival::Rival,
    harness::{
        datasets,
        engine::{self, Failure},
        rival::{self, Cell, Clocks, Mode, Rivals},
    },
};
use std::{fs, path::Path, time::Duration};

mod calibrate;
mod layout;
mod mixing;

const STOP_HA: f64 = 1e-9;
const TIMEOUT: Duration = Duration::from_secs(3_600);

#[derive(Clone, Copy, PartialEq, clap::ValueEnum)]
pub enum Job {
    #[value(help = "Each element's cutoff, from RIVALS.toml's calibration cells")]
    Calibrate,
    #[value(
        help = "Check live pressure or stress references at the frozen cutoff and layout for each --cell"
    )]
    Reference,
    #[value(help = "Each code's SCF mixing, from RIVALS.toml's mixing cells (tuning cells only)")]
    Mixing,
    #[value(help = "Each thread count's layout, from RIVALS.toml's layout cells")]
    Layout,
}

#[derive(Clone)]
struct TuningCell {
    path: String,
    cell: Cell,
    jth_files: Vec<(String, Vec<u8>)>,
}

type Cells = Vec<TuningCell>;

pub(crate) fn run(
    root: &Path,
    job: Job,
    codes: &[Rival],
    only: &[String],
    stress_bound_gpa: Option<f64>,
    calibration_cutoff_ha: Option<f64>,
    env: &Env,
) -> Findings {
    if stress_bound_gpa.is_some_and(|b| job != Job::Reference || !b.is_finite() || b <= 0.0) {
        return vec![
            "--stress-bound-gpa requires a positive finite component bound and the reference job"
                .into(),
        ];
    }
    if calibration_cutoff_ha.is_some_and(|c| job != Job::Reference || !c.is_finite() || c <= 0.0) {
        return vec![
            "--calibration-cutoff-ha requires a positive finite cutoff and the reference job"
                .into(),
        ];
    }
    let chosen = match codes {
        [] => Rival::all(),
        named => named,
    };
    if !only.is_empty() && !matches!(job, Job::Calibrate | Job::Reference) {
        return vec![
            "rivals: --cell scopes calibrate or reference; mixing and layout judge every cell"
                .into(),
        ];
    }
    let Some(prefix) = env.rivals.as_deref() else {
        return vec!["rivals: set ORBITAR_RIVALS to the directory of the rival installs".into()];
    };
    let mut rivals = match Rivals::load(root, prefix) {
        Ok(rivals) => rivals,
        Err(e) => return vec![format!("rivals: {e}")],
    };
    if job == Job::Reference && only.is_empty() {
        return vec!["rivals reference requires at least one --cell".into()];
    }
    type Tune = fn(&mut Rivals, Rival, &Cells, &[String]) -> (bool, Vec<String>);
    let (paths, tune): (&[String], Tune) = match job {
        Job::Reference => {
            let observable = stress_bound_gpa.map_or_else(
                || rivals.pressure_observable(),
                |component_bound_gpa| Observable::Stress {
                    component_bound_gpa,
                },
            );
            return match cells(root, only) {
                Ok(cells) => references(
                    root,
                    &rivals,
                    chosen,
                    &cells,
                    observable,
                    calibration_cutoff_ha,
                ),
                Err(e) => vec![format!("rivals: {e}")],
            };
        }
        Job::Calibrate => (&rivals.settings.calibration_cells, calibrate::calibrate),
        Job::Mixing => (&rivals.settings.mixing_cells, |r, c, cells, _| {
            frozen(mixing::search(r, c, cells))
        }),
        Job::Layout => (&rivals.settings.layout_cells, |r, c, cells, _| {
            frozen(layout::search(r, c, cells))
        }),
    };
    if let Some(cell) = only.iter().find(|cell| !paths.contains(cell)) {
        return vec![format!(
            "rivals: --cell {cell}: not one of {}'s calibration_cells",
            rival::SETTINGS
        )];
    }
    let cells = match cells(root, paths) {
        Ok(cells) => cells,
        Err(e) => return vec![format!("rivals: {e}")],
    };
    let mut findings = Vec::new();
    let mut tuned_any = false;
    for &code in chosen {
        let cells: Cells = (cells.iter())
            .filter(|cell| rivals.settings.skips(code, &cell.path).is_none())
            .cloned()
            .collect();
        let (wrote, failures) = tune(&mut rivals, code, &cells, only);
        tuned_any |= wrote;
        findings.extend(
            failures
                .into_iter()
                .map(|e| format!("rivals: {}: {e}", code.adapter().name())),
        );
    }
    if !tuned_any {
        return findings;
    }
    let settings = &rivals.settings;
    rivals.tuned.tuning_set = (settings.calibration_cells.iter())
        .chain(&settings.layout_cells)
        .chain(&settings.mixing_cells)
        .cloned()
        .collect();
    let text = match toml::to_string(&rivals.tuned) {
        Ok(text) => format!(
            "# Written by `cargo xtask rivals` on the node; frozen before any timed run.\n{text}"
        ),
        Err(e) => return vec![format!("rivals: {e}")],
    };
    print!("{text}");
    if let Err(e) = fs::write(root.join(rival::TUNED), &text) {
        findings.push(format!("{}: {e}", rival::TUNED));
    }
    findings
}

fn energy_run(
    rivals: &Rivals,
    code: Rival,
    (cell, jth): (&Cell, &[(String, Vec<u8>)]),
    layout: &rival::Layout,
    mixing: Option<&[String]>,
    timeout: Duration,
) -> Result<engine::Run, Failure> {
    let mut job = (rivals.cutoff(code, cell))
        .and_then(|cutoff| rivals.tune_job(code, cell, cutoff, layout.clone(), jth))
        .map_err(Failure::Harness)?;
    if let Some(mixing) = mixing {
        job.mixing = mixing.to_vec();
    }
    let fitted = job.layout.added_to(layout);
    (rivals.run(&job, jth, STOP_HA, Mode::Energy, Clocks::Loss, timeout)).map_err(|f| match fitted
        .is_empty()
    {
        true => f,
        false => f.map(|e| format!("with {}: {e}", fitted.join(", "))),
    })
}

fn on_cell(
    TuningCell {
        path,
        cell,
        jth_files,
    }: &TuningCell,
    run: &mut impl FnMut(&Cell, &[(String, Vec<u8>)]) -> Result<engine::Run, Failure>,
) -> Result<(f64, f64), String> {
    let done = run(cell, jth_files).map_err(|f| format!("{path}: {}", failed(f)))?;
    let last = (done.steps.last()).ok_or_else(|| format!("{path}: no step lines"))?;
    Ok((done.seconds, last.free_energy_ha))
}

fn over_cells(
    cells: &Cells,
    mut run: impl FnMut(&Cell, &[(String, Vec<u8>)]) -> Result<engine::Run, Failure>,
) -> Result<Vec<(f64, f64)>, String> {
    cells.iter().map(|cell| on_cell(cell, &mut run)).collect()
}

fn each_cell(
    cells: &Cells,
    mut run: impl FnMut(&Cell, &[(String, Vec<u8>)]) -> Result<engine::Run, Failure>,
) -> Vec<Result<(f64, f64), String>> {
    cells.iter().map(|cell| on_cell(cell, &mut run)).collect()
}

fn seconds(runs: &[(f64, f64)]) -> f64 {
    runs.iter().map(|(s, _)| s).sum()
}

fn line(
    candidate: &impl std::fmt::Debug,
    cells: &Cells,
    ran: &Result<Vec<(f64, f64)>, String>,
) -> String {
    match ran {
        Ok(runs) => {
            let each: Vec<String> = (cells.iter().zip(runs))
                .map(|(cell, (s, _))| format!("{} {s:.3} s", cell.path))
                .collect();
            format!(
                "{candidate:?}: {:.3} s ({})",
                seconds(runs),
                each.join(", ")
            )
        }
        Err(e) => format!("{candidate:?}: failed: {e}"),
    }
}

fn fastest<T>(ran: Vec<(f64, T)>) -> Option<(f64, T)> {
    ran.into_iter().min_by(|a, b| a.0.total_cmp(&b.0))
}

fn frozen(done: Result<(), String>) -> (bool, Vec<String>) {
    (done.is_ok(), done.err().into_iter().collect())
}

fn cells(root: &Path, paths: &[String]) -> Result<Cells, String> {
    (paths.iter())
        .map(|path| {
            let text = fs::read_to_string(root.join(path)).map_err(|e| format!("{path}: {e}"))?;
            let table: toml::Table = toml::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
            let cell = Cell::parse(&table)?;
            let species: Vec<String> = cell.elements().into_iter().map(str::to_owned).collect();
            Ok(TuningCell {
                path: path.clone(),
                cell,
                jth_files: datasets::for_species(root, datasets::DEFAULT_FAMILY, &species)?,
            })
        })
        .collect()
}

fn failed(f: Failure) -> String {
    match f {
        Failure::Harness(e) | Failure::Engine(e) => e,
    }
}

fn references(
    root: &Path,
    rivals: &Rivals,
    codes: &[Rival],
    cells: &Cells,
    observable: Observable,
    calibration_cutoff_ha: Option<f64>,
) -> Findings {
    let mut findings = Vec::new();
    for &code in codes {
        for cell in cells {
            let calibration_threads;
            let threads: &[usize] = if calibration_cutoff_ha.is_some() {
                let layout = code.calibration_layout(&cell.cell);
                calibration_threads = layout.ranks * layout.threads;
                std::slice::from_ref(&calibration_threads)
            } else {
                &rivals.settings.threads
            };
            for &threads in threads {
                if let Err(e) = write_reference(
                    root,
                    rivals,
                    code,
                    cell,
                    threads,
                    observable,
                    calibration_cutoff_ha,
                ) {
                    findings.push(format!(
                        "rivals reference: {} {} at {threads} threads: {e}",
                        code.adapter().name(),
                        cell.path
                    ));
                }
            }
        }
    }
    findings
}

fn write_reference(
    root: &Path,
    rivals: &Rivals,
    code: Rival,
    cell: &TuningCell,
    threads: usize,
    observable: Observable,
    calibration_cutoff_ha: Option<f64>,
) -> Result<(), String> {
    let input = fs::read(root.join(&cell.path)).map_err(|e| e.to_string())?;
    let hash = crate::harness::reuse::sha256(&input);
    let code_name = code.adapter().name();
    let dir = root.join("target/rival-references").join(code_name);
    let (job, stop, label) = match calibration_cutoff_ha {
        Some(c) => {
            let layout = code.calibration_layout(&cell.cell);
            let job = rivals.tune_job(code, &cell.cell, c, layout, &cell.jth_files)?;
            let label = format!("calibration-{c}");
            (job, Ok(STOP_HA), label)
        }
        None => (
            rivals.job(code, cell.cell.clone(), threads, &cell.jth_files)?,
            crate::harness::speed::start_stop(
                &cell.path,
                cell.cell.atoms(),
                rivals
                    .settings
                    .setup(code)
                    .stop_floor_ha
                    .unwrap_or_default(),
            )
            .map_err(failed),
            threads.to_string(),
        ),
    };
    let check = |stop| {
        let run = rivals
            .run(
                &job,
                &cell.jth_files,
                stop,
                Mode::Stress,
                Clocks::Warning,
                TIMEOUT,
            )
            .map_err(failed)?;
        let sample = rivals.stress_sample(&job, &cell.jth_files, stop, &run, observable)?;
        rivals.checked_reference(
            &job,
            &cell.jth_files,
            sample,
            None,
            observable,
            (Clocks::Warning, TIMEOUT),
        )
    };
    let pair = stop.and_then(check);
    let quantity = observable.name();
    let mut record = serde_json::json!({
        "code": code_name, "input_sha256": hash, "threads": threads, "cutoff_ha": job.cutoff_ha,
        "layout": job.layout, "mixing": job.mixing, "files": job.claim.as_ref().map(|c| &c.files),
        format!("{quantity}_reference"): pair.as_ref().ok(), format!("{quantity}_unmeasured"): pair.as_ref().err(),
    });
    let refused = rivals.take_refusals();
    if !refused.is_empty() || pair.is_err() {
        record["refused_pairs"] = serde_json::json!(refused);
    }
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{hash}-{label}-{quantity}.json"));
    fs::write(
        &path,
        serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("{}: {e}", path.display()))?;
    pair.map(|_| ()).map_err(|reason| {
        crate::harness::reference::refusal_finding(&reason, &record["refused_pairs"])
    })
}
