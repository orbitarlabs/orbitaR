use super::{Measured, component, tensor, trace};
use crate::harness::{
    engine::ColdDir,
    reuse::sha256,
    rival::{Job, Rival, Rivals},
};
use serde_json::{Value, json};
use std::fs;

fn number(word: &str) -> Option<f64> {
    word.replace(['D', 'd'], "E")
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
}

fn measurement(job: &Job, stop: f64, dir: &ColdDir) -> Value {
    dir.retain();
    let bytes = fs::read(dir.path.join("stdout")).ok();
    let stdout = String::from_utf8_lossy(bytes.as_deref().unwrap_or_default());
    let abo = fs::read_to_string(dir.path.join("run.abo")).unwrap_or_default();
    let lines = || stdout.lines().chain(abo.lines());
    let last = |prefix: &str| {
        lines()
            .filter_map(|line| {
                number(
                    line.trim()
                        .strip_prefix(prefix)?
                        .split_whitespace()
                        .next()?,
                )
            })
            .next_back()
    };
    let t = tensor(job.code, &stdout).or_else(|| tensor(job.code, &abo));
    let pressure = t.map(|(s, r)| (-trace(&s), trace(&r))).or_else(|| {
        lines()
            .filter_map(|line| {
                let (token, scale) = match job.code {
                    Rival::Abinit => (
                        line.split_once("[Pressure=")?.1.split_whitespace().next()?,
                        1.0,
                    ),
                    Rival::Qe => (line.split_once("(kbar)")?.1.split_once("P=")?.1.trim(), 0.1),
                };
                component(token, scale)
            })
            .next_back()
    });
    let adapter = job.code.adapter();

    let (steps, delta, accuracy, total) = match job.code {
        Rival::Abinit => {
            let scf = |output: &str| {
                output
                    .lines()
                    .filter_map(|l| {
                        let mut cols = l.split_whitespace();
                        (cols.next()? == "ETOT").then_some(())?;
                        let n = cols.next()?.parse::<usize>().ok()?;
                        let delta = cols.nth(1).and_then(number);
                        Some((n, delta))
                    })
                    .next_back()
            };
            let step = scf(&stdout).or_else(|| scf(&abo));
            let total = last("Total magnetization (exact up - dn):")
                .or_else(|| last("Magnetization (Bohr magneton)="));
            (step.map(|s| s.0), step.and_then(|s| s.1), None, total)
        }
        Rival::Qe => {
            let steps = stdout
                .lines()
                .filter_map(|l| {
                    l.trim()
                        .strip_prefix("iteration #")?
                        .split_whitespace()
                        .next()?
                        .parse::<usize>()
                        .ok()
                })
                .next_back();
            let accuracy = stdout
                .lines()
                .filter_map(|l| {
                    let tail = l
                        .trim()
                        .strip_prefix("estimated scf accuracy")?
                        .trim()
                        .strip_prefix('<')?;
                    number(tail.trim().strip_suffix("Ry")?.trim()).map(|ry| ry / 2.0)
                })
                .next_back();
            let total = stdout
                .lines()
                .filter_map(|l| {
                    let tail = l
                        .trim()
                        .strip_prefix("total magnetization")?
                        .trim()
                        .strip_prefix('=')?;
                    number(tail.split_whitespace().next()?)
                })
                .next_back();
            (steps, None, accuracy, total)
        }
    };
    let termination = lines()
        .rfind(|l| {
            adapter.unconverged(l)
                || l.contains("convergence has been achieved")
                || (l.contains("At SCF step") && l.contains("converged"))
        })
        .map(str::trim);
    json!({
        "requested_stop_ha": stop, "steps": steps, "step_cap": job.step_cap(),
        "last_energy_change_ha": delta, "estimated_accuracy_ha": accuracy, "stop_message": termination,
        "pressure_gpa": pressure.map(|p| p.0), "stress_gpa": t.map(|(s,_)| s),
        "resolution_gpa": t.map(|(_,r)| r), "pressure_resolution_gpa": pressure.map(|p| p.1),
        "total_moment_mu_b": total, "site_moments_mu_b": adapter.moments(&stdout).or_else(|| adapter.moments(&abo)),
        "output_sha256": bytes.as_deref().map(sha256), "output_dir": std::path::Path::new("runs").join(dir.path.file_name().unwrap_or_default())
    })
}

impl Rivals {
    pub(in crate::harness) fn refused(&self, job: &Job, runs: &[(f64, &ColdDir)], reason: &str) {
        let samples: Vec<_> = runs
            .iter()
            .map(|(stop, dir)| measurement(job, *stop, dir))
            .collect();
        let event = json!({"code":job.code.adapter().name(), "cutoff_ha":job.cutoff_ha, "reason":reason, "samples":samples});
        println!("rivals: refused reference: {event}");
        self.refusals.borrow_mut().push(event);
    }

    pub(crate) fn include_check(&self, job: &Job, stop: f64, files: &ColdDir, reason: &str) {
        let mut events = self.refusals.borrow_mut();
        if let Some(samples) = events
            .last_mut()
            .and_then(|event| event["samples"].as_array_mut())
        {
            samples.push(measurement(job, stop, files));
        } else {
            drop(events);
            self.refused(job, &[(stop, files)], reason);
        }
    }

    pub(crate) fn refuse_sample(&self, job: &Job, sample: &Measured, reason: &str) {
        self.refused(job, &[(sample.sample.stop_ha, &sample.files)], reason);
    }

    pub(crate) fn include_coarse(&self, job: &Job, coarse: &Measured, start: usize, reason: &str) {
        let mut events = self.refusals.borrow_mut();
        if let Some(samples) = events
            .get_mut(start)
            .and_then(|e| e["samples"].as_array_mut())
        {
            samples.insert(0, measurement(job, coarse.sample.stop_ha, &coarse.files));
        } else {
            drop(events);
            self.refused(job, &[(coarse.sample.stop_ha, &coarse.files)], reason);
        }
    }

    pub(crate) fn take_refusals(&self) -> Vec<Value> {
        self.refusals.take()
    }
}
