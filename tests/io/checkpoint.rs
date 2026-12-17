use super::paw_xml::xml;
use super::run::{carbon, directory};
use crate::synthetic_draft;
use orbitar::io::{drive, read_spec, run_file};
use orbitar::ks::Failure;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const OUTPUTS: &str = "\n[outputs]\nstep_energies = true\n";
const HEADER: &[u8] = b"orbitaR SCF\x01";

fn fixture(name: &str) -> PathBuf {
    directory(name, &[("datasets/C.xml", xml(&synthetic_draft()))])
}

fn deck(options: &str) -> String {
    carbon(&format!(
        "\n[datasets]\nfiles = {{ C = \"C.xml\" }}\n{options}"
    ))
}

#[expect(
    clippy::disallowed_methods,
    reason = "run the input file from its directory"
)]
fn execute(root: &Path, options: &str) -> (Result<Value, Failure>, Vec<usize>) {
    let path = root.join("input.toml");
    std::fs::write(&path, deck(options)).unwrap();
    let mut steps = Vec::new();
    let run = run_file(path.to_str().unwrap(), |step, _| steps.push(step))
        .map(|line| serde_json::from_str(&line).unwrap());
    (run, steps)
}

fn settings(max: usize, seconds: u64) -> String {
    format!(
        "\n[checkpoint]\ndirectory = \"ckpt\"\nevery_seconds = {seconds}\n[scf]\nmax_iterations = {max}\n"
    )
}

fn save(root: &Path) -> PathBuf {
    let (result, steps) = execute(root, &(settings(2, 0) + OUTPUTS));
    assert!(matches!(result, Err(Failure::Unconverged(_))));
    assert_eq!(steps, [1, 2]);
    root.join("ckpt/scf.save")
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "verify that no checkpoint was due"
)]
fn a_checkpoint_has_a_half_hour_default_and_waits_for_the_interval() {
    let root = fixture("checkpoint-interval");
    let options = "\n[checkpoint]\ndirectory = \"ckpt\"\n[scf]\nmax_iterations = 3\n";
    let spec = read_spec(&deck(options)).unwrap();
    assert_eq!(
        spec.draft().checkpoint.as_ref().unwrap().every_seconds,
        1800
    );
    for opts in [options.to_owned(), settings(3, 3600)] {
        let (result, steps) = execute(&root, &(opts + OUTPUTS));
        assert!(matches!(result, Err(Failure::Unconverged(_))));
        assert_eq!(steps, [1, 2, 3]);
        assert_eq!(std::fs::read_dir(root.join("ckpt")).unwrap().count(), 0);
    }
}

#[test]
fn a_checkpoint_directory_fails_before_the_first_step_and_ipi_refuses_it() {
    let root = directory(
        "checkpoint-unwritable",
        &[
            ("ckpt", "file".into()),
            ("datasets/C.xml", xml(&synthetic_draft())),
        ],
    );
    let opts = settings(100, 0) + OUTPUTS;
    let (result, steps) = execute(&root, &opts);
    assert!(matches!(result, Err(Failure::Invalid(e)) if e.contains("checkpoint.directory")));
    assert!(steps.is_empty());
    let error = drive(
        std::io::Cursor::new(Vec::new()),
        &deck(&opts),
        &root,
        |_| {},
    )
    .unwrap_err();
    assert!(matches!(error, Failure::Invalid(e) if e.contains("ipi") && e.contains("checkpoint")));
    assert!(read_spec(&deck(&opts.replace("\"ckpt\"", "\"\""))).is_err());
}

#[expect(
    clippy::disallowed_methods,
    reason = "change raw dataset bytes and locations separately"
)]
#[test]
fn the_key_tracks_dataset_bytes_and_smearing_at_the_same_shapes() {
    let root = fixture("checkpoint-key");
    let opts = settings(100, 0) + OUTPUTS;
    let path = save(&root);
    let saved = std::fs::read(&path).unwrap();
    let input = root.join("input.toml");
    let run_text = |text: String| {
        std::fs::write(&path, &saved).unwrap();
        std::fs::write(&input, text).unwrap();
        let json = run_file(input.to_str().unwrap(), |_, _| {}).unwrap();
        serde_json::from_str::<Value>(&json).unwrap()
    };
    let text = deck(&opts);
    assert!(
        run_text(text.replace("0.002", "0.003"))
            .get("resumed_at_step")
            .is_none()
    );
    assert!(
        run_text(text.replace("cutoff_ha = 3.0", "cutoff_ha = 3.1"))
            .get("resumed_at_step")
            .is_none()
    );
    std::fs::rename(root.join("datasets"), root.join("moved")).unwrap();
    let moved = text.replace("[datasets]", "[datasets]\ndirectory = \"moved\"");
    assert_eq!(run_text(moved.clone())["resumed_at_step"], 2);
    let dataset = root.join("moved/C.xml");
    let changed = std::fs::read_to_string(&dataset).unwrap() + "\n<!-- updated -->\n";
    std::fs::write(dataset, changed).unwrap();
    assert!(run_text(moved).get("resumed_at_step").is_none());
}

#[expect(
    clippy::disallowed_methods,
    reason = "restore the same saved state for each independent key exclusion"
)]
#[test]
fn outputs_budget_threads_and_save_interval_are_independent_of_the_key() {
    let root = fixture("checkpoint-exclusions");
    let path = save(&root);
    let saved = std::fs::read(&path).unwrap();
    for extra in [
        OUTPUTS.to_owned(),
        OUTPUTS.to_owned() + "forces = true\n",
        OUTPUTS.to_owned() + "stress = true\n",
        OUTPUTS.to_owned() + "discretization = true\n",
        OUTPUTS.to_owned() + "profile = true\n",
        "\n[outputs]\nstep_energies = false\n".to_owned(),
        OUTPUTS.to_owned() + "[parallel]\nthreads = 4\n",
    ] {
        std::fs::write(&path, &saved).unwrap();
        let (result, steps) = execute(&root, &(settings(100, 3600) + &extra));
        let value = result.unwrap();
        assert_eq!(value["resumed_at_step"], 2, "{extra}");
        assert_eq!(
            value.get("forces_ha_bohr").is_some(),
            extra.contains("forces = true")
        );
        assert_eq!(
            value.get("stress_ha_bohr3").is_some(),
            extra.contains("stress = true")
        );
        assert_eq!(
            steps.first(),
            (!extra.contains("step_energies = false")).then_some(&3)
        );
        let first_profiled = value.pointer("/profile/steps/0/step");
        assert_eq!(
            first_profiled.and_then(Value::as_u64),
            extra.contains("profile = true").then_some(3)
        );
    }
}

fn reseal(bytes: &mut [u8]) {
    let start = HEADER.len() + 32;
    let end = bytes.len() - 32;
    let seal = Sha256::digest(&bytes[start..end]);
    bytes[end..].copy_from_slice(&seal);
}

#[expect(
    clippy::disallowed_methods,
    reason = "change only the reported band count in an otherwise valid sealed save"
)]
#[test]
fn a_checkpoint_accepts_the_last_reportable_band_and_refuses_counts_outside_the_range() {
    let root = fixture("checkpoint-reported-bands");
    let reference = execute(&root, OUTPUTS).0.unwrap();
    let rows = reference["basis_sizes"][0].as_u64().unwrap();
    let most = rows - 3;
    let options = settings(1, 0) + OUTPUTS + &format!("[bands]\ncount = {most}\n");
    let (stopped, steps) = execute(&root, &options);
    assert!(matches!(stopped, Err(Failure::Unconverged(_))));
    assert_eq!(steps, [1]);
    let path = root.join("ckpt/scf.save");
    let saved = std::fs::read(&path).unwrap();
    let start = HEADER.len() + 32 + 8;
    assert_eq!(&saved[start..start + 8], &most.to_le_bytes());
    let (restored, steps) = execute(&root, &options);
    assert_eq!(restored, stopped);
    assert!(steps.is_empty());

    for reported in [0, most + 1] {
        let mut bytes = saved.clone();
        bytes[start..start + 8].copy_from_slice(&reported.to_le_bytes());
        reseal(&mut bytes);
        std::fs::write(&path, bytes).unwrap();
        let (fresh, steps) = execute(&root, &options);
        assert_eq!(fresh, stopped);
        assert_eq!(
            steps,
            [1],
            "reported {reported} with {rows} available columns"
        );
    }
}

fn word(bytes: &[u8], at: usize) -> usize {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) as usize
}

fn offsets(save: &[u8]) -> (usize, usize) {
    let start = HEADER.len() + 32;
    let fallback_offset = match save[start + 40] {
        0 | 2 => 41,
        1 => 49,
        tag => panic!("unknown LDOS mode {tag}"),
    };
    let fallbacks = word(save, start + fallback_offset);
    (
        fallback_offset,
        fallback_offset + 8 + 8 * fallbacks + 24 + 2,
    )
}

#[expect(
    clippy::disallowed_methods,
    reason = "damage the file between independent public API runs"
)]
#[test]
fn a_damaged_snapshot_and_an_invalid_sealed_shape_start_fresh() {
    let root = fixture("checkpoint-damage");
    let path = save(&root);
    let valid = std::fs::read(&path).unwrap();
    assert!(valid.starts_with(HEADER));
    let start = HEADER.len() + 32;
    let put = |bytes: &mut [u8], at: usize, n: u64| {
        bytes[start + at..start + at + 8].copy_from_slice(&n.to_le_bytes())
    };
    let get = |at: usize| word(&valid, start + at);
    let (fallback_offset, vectors) = offsets(&valid);
    let fallbacks = get(fallback_offset);
    assert_eq!(get(vectors), 1);
    assert_eq!(get(vectors + 8), 1);
    let rows = get(vectors + 17);
    let columns = get(vectors + 25);
    let width = if valid[start + vectors + 16] == 1 {
        8
    } else {
        16
    };
    let middle = start + vectors + 33 + width * (rows * columns / 2);
    let mut damaged = valid.clone();
    damaged[middle] ^= 1;
    let mut version = valid.clone();
    version[HEADER.len() - 1] ^= 1;
    let mut key = valid.clone();
    key[HEADER.len()] ^= 1;
    let mut unknown_mode = valid.clone();
    unknown_mode[start + 40] = 3;
    reseal(&mut unknown_mode);
    let mut cases = vec![
        damaged,
        valid[..middle].to_vec(),
        version,
        key,
        unknown_mode,
    ];
    for (at, n) in [
        (0, 0),
        (0, 1_u64 << 53),
        (16, 1_u64 << 53),
        (8, rows as u64),
        (vectors, 2),
        (vectors + 17, 1),
        (vectors + 25, 1),
    ] {
        let mut invalid = valid.clone();
        put(&mut invalid, at, n);
        reseal(&mut invalid);
        cases.push(invalid);
    }
    let mut excess_fallbacks = valid.clone();
    let n = get(0) + 1;
    let entries = start + fallback_offset + 8;
    excess_fallbacks.splice(
        entries..entries + 8 * fallbacks,
        (0..n).flat_map(|_| 1_u64.to_le_bytes()),
    );
    put(&mut excess_fallbacks, fallback_offset, n as u64);
    reseal(&mut excess_fallbacks);
    cases.push(excess_fallbacks);
    for bytes in cases {
        std::fs::write(&path, bytes).unwrap();
        let (result, steps) = execute(&root, &(settings(100, 3600) + OUTPUTS));
        assert_eq!(steps.first(), Some(&1));
        assert!(result.unwrap().get("resumed_at_step").is_none());
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "leave an interrupted write next to the last sealed save"
)]
#[test]
fn opening_a_store_removes_abandoned_partials_and_keeps_the_last_save_usable() {
    let root = fixture("checkpoint-partials");
    let path = save(&root);
    let dir = path.parent().unwrap();
    let partial = dir.join("scf-dead.partial");
    let unrelated = dir.join("other.partial");
    let other_scf_file = dir.join("scf-other.data");
    let subdirectory = dir.join("scf-directory.partial");
    std::fs::create_dir(&subdirectory).unwrap();
    for file in [&partial, &unrelated, &other_scf_file] {
        std::fs::write(file, b"unfinished").unwrap();
    }
    let (result, steps) = execute(&root, &(settings(100, 3600) + OUTPUTS));
    assert_eq!(steps.first(), Some(&3));
    assert_eq!(result.unwrap()["resumed_at_step"], 2);
    assert!(!partial.exists());
    assert!(subdirectory.is_dir());
    for file in [unrelated, other_scf_file] {
        assert_eq!(std::fs::read(file).unwrap(), b"unfinished");
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "make retiring the checkpoint fail even with elevated permissions"
)]
#[test]
fn failure_to_remove_a_checkpoint_preserves_the_converged_result() {
    let root = fixture("checkpoint-retire");
    let reference = execute(&root, OUTPUTS).0.unwrap();
    let path = root.join("input.toml");
    std::fs::write(&path, deck(&(settings(100, 3600) + OUTPUTS))).unwrap();
    std::fs::create_dir_all(root.join("ckpt/scf.save")).unwrap();
    let (code, stdout, stderr) = crate::main::orbitar(&["run", path.to_str().unwrap()], "");
    assert_eq!(code, 0);
    assert_eq!(serde_json::from_str::<Value>(&stdout).unwrap(), reference);
    assert!(stderr.contains("checkpoint: could not retire"));
    assert!(stderr.contains("ckpt/scf.save"));
}

#[expect(
    clippy::disallowed_methods,
    reason = "compare the complete save before and after exhausting the budget"
)]
#[test]
fn a_resume_at_or_above_its_budget_reports_the_saved_step_without_repeating_it() {
    let root = fixture("checkpoint-budget");
    let opts = settings(2, 0) + OUTPUTS;
    let (first, steps) = execute(&root, &opts);
    assert!(matches!(first, Err(Failure::Unconverged(_))));
    assert_eq!(steps, [1, 2]);
    let path = root.join("ckpt/scf.save");
    let saved = std::fs::read(&path).unwrap();
    for budget in [2, 1] {
        let (again, steps) = execute(&root, &(settings(budget, 0) + OUTPUTS));
        assert_eq!(again, first);
        assert!(steps.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), saved);
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "advance an intact save just across each integer limit"
)]
#[test]
fn an_unrepresentable_next_step_or_seed_leaves_the_last_save_intact() {
    let root = fixture("checkpoint-integer-limit");
    let path = save(&root);
    let saved = std::fs::read(&path).unwrap();
    let limit = 1_u64 << 53;
    for at in [0, 16] {
        let mut bytes = saved.clone();
        let offset = HEADER.len() + 32 + at;
        bytes[offset..offset + 8].copy_from_slice(&(limit - 1).to_le_bytes());
        reseal(&mut bytes);
        std::fs::write(&path, &bytes).unwrap();
        let opts = settings(limit as usize, 0) + OUTPUTS;
        let (result, steps) = execute(&root, &opts);
        assert_eq!(steps, [if at == 0 { limit as usize } else { 3 }]);
        assert!(matches!(result, Err(Failure::Invalid(e)) if e.contains("integer exceeds")));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "write a non-finite value into an otherwise valid sealed save"
)]
#[test]
fn a_non_finite_saved_vector_density_or_mixing_step_ends_the_run_with_its_cause() {
    for solver in ["lobpcg", "dense"] {
        let root = fixture(&format!("checkpoint-non-finite-{solver}"));
        let bands = format!("[bands]\nsolver = \"{solver}\"\n");
        let (result, steps) = execute(&root, &(settings(2, 0) + OUTPUTS + &bands));
        assert!(matches!(result, Err(Failure::Unconverged(_))));
        assert_eq!(steps, [1, 2]);
        let path = root.join("ckpt/scf.save");
        let valid = std::fs::read(&path).unwrap();
        let start = HEADER.len() + 32;
        let (_, vectors) = offsets(&valid);
        let get = |at: usize| word(&valid, start + vectors + at);
        let (rows, columns) = (get(17), get(25));
        let width = if valid[start + vectors + 16] == 1 {
            8
        } else {
            16
        };
        let first_vector_value = start + vectors + 33;
        let first_density_value = first_vector_value + width * rows * columns + 16;
        let last_mixing_value = valid.len() - 32 - 1 - 8;
        let residual_count = |n: usize| last_mixing_value - 8 * n;
        let components = (1..valid.len() / 16)
            .find(|&n| word(&valid, residual_count(n)) == n)
            .unwrap();
        let last_mixing_input = residual_count(components) - 8;
        let mut cases = vec![
            (
                first_density_value,
                "the band solve met a non-finite H x image",
            ),
            (
                last_mixing_value,
                "the density mixing met a non-finite value",
            ),
            (
                last_mixing_input,
                "the density mixing met a non-finite value",
            ),
        ];
        if solver == "lobpcg" {
            cases.push((
                first_vector_value,
                "the band solve met a non-finite start vector",
            ));
        }
        for (at, cause) in cases {
            for value in [f64::NAN, f64::INFINITY] {
                let mut bytes = valid.clone();
                bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
                reseal(&mut bytes);
                std::fs::write(&path, bytes).unwrap();
                let options = settings(100, 3600) + OUTPUTS + &bands;
                let (result, _) = execute(&root, &options);
                let Err(Failure::Unconverged(message)) = result else {
                    panic!("{solver}, {cause}: {result:?}");
                };
                assert!(message.starts_with("scf: step 3: "), "{solver}: {message}");
                assert!(message.contains(cause), "{solver}: {message}");
            }
        }
    }
}
