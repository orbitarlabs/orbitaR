use super::{Measured, Tensor, component, pressure_from_tensor, printed_tensor, trace};
use crate::harness::{
    engine::ColdDir,
    reuse::sha256,
    rival::{Job, Rivals, ScfProgress, printed_number},
};
use serde_json::{Value, json};
use std::{fs, io, path::Path};

pub(crate) fn refusal_finding(reason: &str, events: &Value) -> String {
    format!("{reason}; refused pairs: {events}")
}

fn read_output(path: &Path, optional: bool, errors: &mut Vec<String>) -> Option<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(e) if optional && e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            errors.push(format!("evidence unavailable: {}: {e}", path.display()));
            None
        }
    }
}

#[derive(serde::Serialize)]
struct RefusedSample {
    requested_stop_ha: f64,
    step_cap: usize,
    #[serde(flatten)]
    progress: ScfProgress,
    pressure_gpa: Option<f64>,
    pressure_resolution_gpa: Option<f64>,
    stress_gpa: Option<Tensor>,
    resolution_gpa: Option<Tensor>,
    site_moments_mu_b: Option<Vec<f64>>,
    output_sha256: Option<String>,
    output_dir: Option<std::path::PathBuf>,
}

fn measurement(job: &Job, stop: f64, dir: &ColdDir) -> Value {
    dir.retain();
    let adapter = job.code.adapter();
    let mut progress = ScfProgress::default();
    if let Some(reason) = &dir.directory_error {
        progress
            .evidence_errors
            .push(format!("evidence unavailable: {reason}"));
    }
    if let Some(reason) = dir.stdout_error.borrow().as_ref() {
        progress.evidence_errors.push(format!(
            "evidence unavailable: {}: {reason}",
            dir.path.join("stdout").display()
        ));
    }
    let mut tensor = None;
    let mut printed_pressure = None;
    let mut moments = None;
    let mut stdout_hash = None;
    for name in adapter.native_output().into_iter().chain(["stdout"]) {
        let path = dir.path.join(name);
        let Some(bytes) = read_output(&path, name != "stdout", &mut progress.evidence_errors)
        else {
            continue;
        };
        if name == "stdout" {
            stdout_hash = Some(sha256(&bytes));
        }
        let output = String::from_utf8_lossy(&bytes);
        if let std::borrow::Cow::Owned(_) = &output {
            progress
                .evidence_errors
                .push(format!("{}: invalid UTF-8", path.display()));
        }
        for line in output.lines().map(str::trim) {
            adapter.scf_progress(line, &mut progress);
            if adapter.stop_line(line) {
                progress.stop_message = Some(line.to_owned());
            }
            if let Some(tail) = adapter.total_moment(line) {
                let value = tail.split_whitespace().next().and_then(printed_number);
                progress.total_moment_mu_b = progress.field("total_moment_mu_b", line, value);
            }
            if let Some((word, scale)) = adapter.pressure_line(line) {
                printed_pressure = progress.field("pressure_gpa", line, component(word, scale));
            }
        }
        match printed_tensor(job.code, &output) {
            Ok(Some(t)) => tensor = Some(t),
            Ok(None) => (),
            Err(reason) => progress.evidence_errors.push(reason),
        }
        match adapter.site_moments(&output) {
            Ok(Some(sites)) => moments = Some(sites),
            Ok(None) => (),
            Err(reason) => progress.evidence_errors.push(reason),
        }
    }
    let pressure = tensor
        .map(|(s, r)| (pressure_from_tensor(&s), trace(&r)))
        .or(printed_pressure);
    json!(RefusedSample {
        requested_stop_ha: stop,
        step_cap: job.step_cap(),
        progress,
        pressure_gpa: pressure.map(|p| p.0),
        pressure_resolution_gpa: pressure.map(|p| p.1),
        stress_gpa: tensor.map(|t| t.0),
        resolution_gpa: tensor.map(|t| t.1),
        site_moments_mu_b: moments,
        output_sha256: stdout_hash,
        output_dir: dir.directory_error.is_none().then(|| dir.relative.clone()),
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
