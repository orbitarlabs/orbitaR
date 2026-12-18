use super::{
    rival::{ABINIT, INPUT, PW, STRESSED_ABINIT, STRESSED_PW, TUNED, frozen, rivals_tree, script},
    speed::{both, fake},
};
use crate::{Tree, git, has, write};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use xtask::Env;
use xtask::harness::{Outcome, Session, Tier};

const QUIET: &str = r#"{"quiet": {"load_avg": [8.0, 8.0, 8.0], "others_runnable": 0, "psi_some_avg10": 20.0, "psi_some_share": 0.0}}"#;
const ALONE: &str = r#"{"quiet": {"wall_s": 0.2, "busy_cpu_s": 1.6, "child_cpu_s": 1.5, "harness_cpu_s": 0.05, "others_cpu_s": 0.05, "share": 0.03125}}"#;
const HELD_BYTES: u64 = 32 << 20;

fn pace(root: &Tree, code: &str, seconds: f64) {
    write(root, &format!("pace/{code}"), &seconds.to_string());
}

fn holding(body: &str) -> String {
    assert_eq!(body.matches("sleep $t").count(), 1, "{body}");
    let held = format!("dd if=/dev/zero bs={HELD_BYTES} count=1 2>/dev/null | sleep $t");
    body.replace("sleep $t", &held)
}

fn reusable(name: &str) -> (Tree, PathBuf) {
    reusable_from(name, TUNED, (PW, ABINIT))
}

fn reusable_from(name: &str, tuned: &str, (pw, abinit): (&str, &str)) -> (Tree, PathBuf) {
    let root = rivals_tree(name, INPUT, tuned, pw, abinit);
    for (code, bin) in [
        ("qe", "rivals/qe/bin/pw.x"),
        ("abinit", "rivals/abinit/bin/abinit"),
    ] {
        let body = std::fs::read_to_string(root.join(bin)).unwrap();
        let body = holding(body.trim_start_matches("#!/bin/sh\n"));
        let paced = root.join(format!("pace/{code}"));
        script(
            &root.join(bin),
            &format!("t=$(cat '{}')\n{body}", paced.display()),
        );
        pace(&root, code, 0.5);
        let lib = root.join(format!("rivals/{code}/lib/libfake.so"));
        write(&root, &format!("rivals/{code}/lib/libfake.so"), "build 1");
        let seen = root.join(format!("pace/ldd-env-{code}"));
        script(
            &root.join(format!("rivals/{code}/bin/ldd")),
            &format!(
                "env > '{}'\nprintf '\\tlibfake.so => {} (0x0000)\\n'",
                seen.display(),
                lib.display()
            ),
        );
    }
    let env = Env {
        rivals: Some(root.join("rivals")),
        ..crate::env(false)
    };
    assert!(xtask::run(&["node"], &root, &env).is_empty());
    write(
        &root,
        ".gitignore",
        "records/\nearlier/\npace/\nfake-engine\n",
    );
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "tree"]);
    let earlier = root.join("earlier");
    std::fs::create_dir_all(&earlier).unwrap();
    (root, earlier)
}

fn claim(root: &Tree, earlier: Option<&Path>) -> (Outcome, Value) {
    let bin = fake(root, "step -2");
    let mut session = Session::new(root, &bin, Tier::Claim, &root.join("records"))
        .with_rivals(&root.join("rivals"))
        .with_pilot();
    if let Some(dir) = earlier {
        session = session.with_rival_records(dir);
    }
    let outcome = session.evaluate("1_a", both);
    let text = std::fs::read_to_string(root.join("records/1_a.json")).unwrap();
    (outcome, serde_json::from_str(&text).unwrap())
}

fn quiet(mut record: Value) -> Value {
    let (quiet, alone): (Value, Value) = (
        serde_json::from_str(QUIET).unwrap(),
        serde_json::from_str(ALONE).unwrap(),
    );
    for b in record["speed"].as_array_mut().unwrap() {
        let runs =
            1 + b["t_delta_s"].as_array().unwrap().len() + b["losses"].as_array().unwrap().len();
        b["load"] = json!(vec![quiet.clone(); runs]);
        b["during"] = json!(vec![alone.clone(); runs]);
    }
    record
}

fn kept(root: &Tree, earlier: &Path, file: &str) -> (Value, String) {
    let text = std::fs::read_to_string(root.join("records/1_a.json")).unwrap();
    let record = quiet(serde_json::from_str(&text).unwrap());
    let text = record.to_string();
    std::fs::write(earlier.join(file), &text).unwrap();
    (record, text)
}

fn rivals(record: &Value) -> Vec<&Value> {
    (record["speed"].as_array().unwrap().iter())
        .filter(|b| b["code"] != "orbitar")
        .collect()
}

fn of<'a>(record: &'a Value, code: &str) -> &'a Value {
    rivals(record)
        .into_iter()
        .find(|b| b["code"] == code)
        .unwrap()
}

fn sha256(text: &str) -> String {
    super::hex(&<sha2::Sha256 as sha2::Digest>::digest(text))
}

fn samples(block: &Value) -> Value {
    let mut block = block.clone();
    let fields = block.as_object_mut().unwrap();
    for key in ["accuracy", "reused"] {
        fields.remove(key);
    }
    block
}

fn why_of<'a>(record: &'a Value, code: &str) -> Vec<&'a str> {
    (record["rival_reuse"]["rerun"].as_array().unwrap().iter())
        .filter(|r| r["code"] == code)
        .flat_map(|r| r["why"].as_array().unwrap().iter())
        .map(|w| w.as_str().unwrap())
        .collect()
}

#[test]
fn a_rival_block_whose_key_matches_an_earlier_record_is_reused_with_its_source_and_a_drift_check() {
    let (root, earlier) = reusable("reuse-match");
    let (_, first) = claim(&root, None);
    assert!(first["rival_reuse"].is_null(), "{first}");
    for b in rivals(&first) {
        for field in [
            "decks",
            "runtime",
            "protocol",
            "node",
            "declared_host",
            "identity",
        ] {
            assert!(!b["reuse_key"][field].is_null(), "{field}: {b}");
        }
        assert!(b["reused"].is_null(), "{b}");
    }
    let (source, text) = kept(&root, &earlier, "1_a.json");
    let (_, second) = claim(&root, Some(&earlier));
    let reuse = &second["rival_reuse"];
    assert_eq!(reuse["reused"], 2, "{reuse}");
    assert_eq!(reuse["mode"], "pilot", "{reuse}");
    assert!(reuse.get("records").is_none(), "{reuse}");
    let drift = reuse["drift"].as_array().unwrap();
    let codes: Vec<&Value> = drift.iter().map(|d| &d["code"]).collect();
    assert_eq!(codes, [&json!("qe"), &json!("abinit")], "{reuse}");
    for d in drift {
        for run in d["runs"].as_array().unwrap() {
            let pss = run["peak_pss_bytes"].as_u64().unwrap();
            assert!(!cfg!(target_os = "linux") || pss >= HELD_BYTES, "{d}");
        }
        assert_eq!(d["held"], true, "{d}");
        assert_eq!(d["runs"].as_array().unwrap().len(), 3, "{d}");
    }
    for b in rivals(&second) {
        assert_eq!(
            b["reused"],
            json!({
                "commit": first["commit"],
                "record_sha256": sha256(&text),
                "started_unix_ms": first["started_unix_ms"],
            }),
            "{b}"
        );
        assert_eq!(
            samples(b),
            samples(of(&source, b["code"].as_str().unwrap()))
        );
    }
    let ours = |r: &Value| r["speed"].as_array().unwrap()[2]["t_delta_s"].clone();
    assert_ne!(ours(&first), ours(&second));
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args([
            "readout",
            "1_a",
            "--dir",
            &root.join("records").to_string_lossy(),
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    for code in ["qe", "abinit"] {
        let line = (text.lines())
            .find(|l| l.starts_with(&format!("block {code} input p=8:")))
            .unwrap_or_default();
        assert!(
            line.ends_with(&format!(
                "reused from record {} at {}, started {} ms",
                sha256(&text_of(&earlier)),
                first["commit"].as_str().unwrap(),
                first["started_unix_ms"]
            )),
            "{code}: {text}"
        );
    }
}

fn text_of(earlier: &Path) -> String {
    std::fs::read_to_string(earlier.join("1_a.json")).unwrap()
}

fn altered(value: &Value) -> Value {
    match value {
        Value::Number(n) if n.is_u64() => json!(n.as_u64().unwrap() + 1),
        Value::Number(n) => json!(n.as_f64().unwrap() * 2.0 + 1.0),
        Value::String(_) => json!("other"),
        Value::Bool(b) => json!(!b),
        Value::Array(items) => {
            let mut items = items.clone();
            items.push(json!("other"));
            Value::Array(items)
        }
        Value::Object(map) => {
            let mut map = map.clone();
            match map.iter().next().map(|(k, v)| (k.clone(), altered(v))) {
                Some((k, v)) => map.insert(k, v),
                None => map.insert("other".into(), json!("other")),
            };
            Value::Object(map)
        }
        Value::Null => json!(1e-9),
    }
}

#[test]
fn a_difference_in_any_one_key_field_runs_the_rival_again() {
    let (root, earlier) = reusable("reuse-key-field");
    claim(&root, None);
    let (first, _) = kept(&root, &earlier, "1_a.json");
    std::fs::remove_file(earlier.join("1_a.json")).unwrap();
    let fields: Vec<String> = (rivals(&first)[0]["reuse_key"].as_object().unwrap().keys())
        .cloned()
        .collect();
    assert_eq!(fields.len(), 23, "{fields:?}");
    for field in &fields {
        let mut copy = first.clone();
        for b in copy["speed"].as_array_mut().unwrap() {
            if b["code"] != "orbitar" {
                b["reuse_key"][field] = altered(&b["reuse_key"][field]);
            }
        }
        std::fs::write(earlier.join(format!("{field}.json")), copy.to_string()).unwrap();
    }
    let (_, second) = claim(&root, Some(&earlier));
    let reuse = &second["rival_reuse"];
    assert_eq!(reuse["reused"], 0, "{reuse}");
    assert_eq!(reuse["drift"], json!([]), "{reuse}");
    assert!(reuse["unfit"].as_array().unwrap().is_empty(), "{reuse}");
    for code in ["qe", "abinit"] {
        let why = why_of(&second, code);
        for field in &fields {
            assert!(
                why.iter()
                    .any(|w| w.ends_with(&format!("its key differs in {field}"))),
                "{code} {field}: {why:?}"
            );
        }
    }
}

#[test]
fn a_replaced_rival_executable_runs_that_rival_again_and_reuses_the_other() {
    let (root, earlier) = reusable("reuse-executable");
    claim(&root, None);
    kept(&root, &earlier, "1_a.json");
    let bin = root.join("rivals/abinit/bin/abinit");
    let body = std::fs::read_to_string(&bin).unwrap();
    script(
        &bin,
        &format!(
            "{}\n: another build",
            body.trim_start_matches("#!/bin/sh\n")
        ),
    );
    let (_, second) = claim(&root, Some(&earlier));
    assert!(of(&second, "abinit")["reused"].is_null(), "{second}");
    assert!(!of(&second, "qe")["reused"].is_null(), "{second}");
    let why = why_of(&second, "abinit");
    assert!(
        why.iter()
            .any(|w| w.ends_with("its key differs in runtime")),
        "{why:?}"
    );
}

#[test]
fn a_changed_rival_setting_in_the_protocol_files_runs_every_rival_again() {
    let (root, earlier) = reusable("reuse-protocol");
    claim(&root, None);
    kept(&root, &earlier, "1_a.json");
    let settings = std::fs::read_to_string(root.join("benchmarks/RIVALS.toml")).unwrap();
    write(
        &root,
        "benchmarks/RIVALS.toml",
        &settings.replace("budget_s = 1000.0", "budget_s = 999.0"),
    );
    let (_, second) = claim(&root, Some(&earlier));
    assert_eq!(second["rival_reuse"]["reused"], 0, "{second}");
    for code in ["qe", "abinit"] {
        let why = why_of(&second, code);
        assert!(
            why.iter()
                .any(|w| w.ends_with("its key differs in protocol")),
            "{why:?}"
        );
    }
}

#[test]
fn a_changed_timed_stop_changes_only_the_timed_deck_and_runs_the_rival_again() {
    let (root, earlier) = reusable("reuse-timed-stop");
    claim(&root, None);
    let (first, _) = kept(&root, &earlier, "1_a.json");
    let input = std::fs::read_to_string(root.join("benchmarks/1_a/input.toml")).unwrap();
    let tighter = input.replace(
        "energy_tolerance_ha = 0.001",
        "energy_tolerance_ha = 0.0001",
    );
    assert_ne!(tighter, input);
    write(&root, "benchmarks/1_a/input.toml", &tighter);
    let (_, second) = claim(&root, Some(&earlier));
    assert_eq!(second["rival_reuse"]["reused"], 0, "{second}");
    for code in ["qe", "abinit"] {
        let decks = |record: &Value| of(record, code)["reuse_key"]["decks"].clone();
        let (was, now) = (decks(&first), decks(&second));
        let changed: Vec<&String> = (was.as_object().unwrap().keys())
            .filter(|k| was[k.as_str()] != now[k.as_str()])
            .collect();
        assert_eq!(changed, ["timed"], "{code}: {was} {now}");
        assert_eq!(of(&second, code)["timed_stop"], json!(0.0001), "{second}");
    }
}

#[test]
fn a_rival_cutoff_changed_since_the_earlier_record_runs_the_rival_again() {
    let (root, earlier) = reusable("reuse-cutoff");
    claim(&root, None);
    kept(&root, &earlier, "1_a.json");
    let tuned = std::fs::read_to_string(root.join("benchmarks/TUNED.toml")).unwrap();
    write(
        &root,
        "benchmarks/TUNED.toml",
        &tuned.replace("Si = 10.0", "Si = 12.0"),
    );
    let (_, second) = claim(&root, Some(&earlier));
    assert_eq!(second["rival_reuse"]["reused"], 0, "{second}");
    for code in ["qe", "abinit"] {
        let why = why_of(&second, code);
        let differs = why.iter().find(|w| w.contains("its key differs in"));
        assert!(
            differs.is_some_and(|w| w.contains("cutoff_ha") && w.contains("decks")),
            "{why:?}"
        );
    }
}

#[test]
fn a_rival_slower_than_its_drift_budget_refuses_its_own_reuse_and_keeps_the_others() {
    let (root, earlier) = reusable("reuse-drift");
    claim(&root, None);
    kept(&root, &earlier, "1_a.json");
    pace(&root, "abinit", 0.8);
    let (_, second) = claim(&root, Some(&earlier));
    let reuse = &second["rival_reuse"];
    let drift = reuse["drift"].as_array().unwrap();
    let abinit = drift.iter().find(|d| d["code"] == "abinit").unwrap();
    assert_eq!(abinit["held"], false, "{reuse}");
    assert!(
        abinit["why"].as_str().unwrap().contains("median T(δ)"),
        "{abinit}"
    );
    assert!(reuse["refused_codes"]["abinit"].is_string(), "{reuse}");
    let fresh = of(&second, "abinit");
    assert!(fresh["reused"].is_null(), "{second}");
    assert!(
        fresh["median_t_delta_s"].as_f64().unwrap() > 0.7,
        "{second}"
    );
    assert!(!of(&second, "qe")["reused"].is_null(), "{second}");
    assert_eq!(reuse["reused"], 1, "{reuse}");
}

#[test]
fn a_dirty_later_pilot_or_foreign_record_is_no_source() {
    let (root, earlier) = reusable("reuse-unfit");
    claim(&root, None);
    let (first, _) = kept(&root, &earlier, "1_a.json");
    std::fs::remove_file(earlier.join("1_a.json")).unwrap();
    let edits: [(&str, &str, Value); 6] = [
        ("schema", "its schema is 3", json!(3)),
        ("dirty", "its dirty is true", json!(true)),
        ("pilot", "its pilot is false", json!(false)),
        ("commit", "it names no full commit hash", json!("abc")),
        (
            "started_unix_ms",
            "not before the reusing run's",
            json!(u64::MAX / 2),
        ),
        ("node", "its node is not NODE.toml's: host.cpu", Value::Null),
    ];
    for (field, _, value) in &edits {
        let mut copy = first.clone();
        match *field {
            "node" => copy["node"]["host"]["cpu"] = json!("another CPU"),
            _ => copy[*field] = value.clone(),
        }
        std::fs::write(earlier.join(format!("{field}.json")), copy.to_string()).unwrap();
    }
    let mut stranger = first.clone();
    stranger["commit"] = json!("0".repeat(40));
    std::fs::write(earlier.join("stranger.json"), stranger.to_string()).unwrap();
    let (_, second) = claim(&root, Some(&earlier));
    let reuse = &second["rival_reuse"];
    assert_eq!(reuse["reused"], 0, "{reuse}");
    let unfit: Vec<String> = (reuse["unfit"].as_array().unwrap().iter())
        .map(|u| u.as_str().unwrap().to_owned())
        .collect();
    for (field, why, _) in &edits {
        assert!(has(&unfit, why), "{field}: {unfit:?}");
    }
    assert!(
        has(&unfit, "is no ancestor of the reusing run's commit"),
        "{unfit:?}"
    );
}

#[test]
fn a_host_that_is_not_the_declared_node_reuses_nothing() {
    let (root, earlier) = reusable("reuse-host");
    claim(&root, None);
    kept(&root, &earlier, "1_a.json");
    let text = std::fs::read_to_string(root.join("benchmarks/NODE.toml")).unwrap();
    let mut node: toml::Table = text.parse().unwrap();
    node["host"]["cpu"] = "elsewhere".into();
    write(
        &root,
        "benchmarks/NODE.toml",
        &toml::to_string(&node).unwrap(),
    );
    let (_, second) = claim(&root, Some(&earlier));
    let reuse = &second["rival_reuse"];
    assert_eq!(reuse["reused"], 0, "{reuse}");
    assert!(
        reuse["refused"]
            .as_str()
            .unwrap()
            .starts_with("this host is not benchmarks/NODE.toml's node: host.cpu"),
        "{reuse}"
    );
}

#[test]
fn a_replaced_library_that_the_rivals_own_loader_resolves_runs_that_rival_again() {
    let (root, earlier) = reusable("reuse-library");
    claim(&root, None);
    kept(&root, &earlier, "1_a.json");
    write(&root, "rivals/abinit/lib/libfake.so", "build 2");
    let (_, second) = claim(&root, Some(&earlier));
    assert!(of(&second, "abinit")["reused"].is_null(), "{second}");
    assert!(!of(&second, "qe")["reused"].is_null(), "{second}");
    let why = why_of(&second, "abinit");
    assert!(
        why.iter()
            .any(|w| w.ends_with("its key differs in runtime")),
        "{why:?}"
    );
    let seen = std::fs::read_to_string(root.join("pace/ldd-env-abinit")).unwrap();
    assert!(seen.contains("OMP_NUM_THREADS=8"), "{seen}");
    assert!(seen.contains("OPENBLAS_NUM_THREADS=1"), "{seen}");
    for inherited in ["CARGO_MANIFEST_DIR=", "HOME=", "LD_LIBRARY_PATH="] {
        assert!(!seen.contains(inherited), "{inherited}: {seen}");
    }
}

#[test]
fn a_script_interpreter_found_through_env_on_the_rivals_path_is_in_the_key() {
    let (root, earlier) = reusable("reuse-env-interpreter");
    let bin = root.join("rivals/qe/bin/pw.x");
    let body = std::fs::read_to_string(&bin).unwrap();
    let body = body.replacen("#!/bin/sh\n", "#!/usr/bin/env review-sh\n", 1);
    std::fs::write(&bin, body).unwrap();
    script(&root.join("rivals/qe/bin/review-sh"), "exec /bin/sh \"$@\"");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "an env interpreter"]);
    let (_, first) = claim(&root, None);
    let runtime = &of(&first, "qe")["reuse_key"]["runtime"];
    assert!(
        runtime
            .as_object()
            .unwrap()
            .keys()
            .any(|k| k.ends_with("qe/bin/review-sh")),
        "{runtime}"
    );
    kept(&root, &earlier, "1_a.json");
    script(
        &root.join("rivals/qe/bin/review-sh"),
        "exec /bin/sh \"$@\" # rebuilt",
    );
    let (_, second) = claim(&root, Some(&earlier));
    assert!(of(&second, "qe")["reused"].is_null(), "{second}");
    assert!(!of(&second, "abinit")["reused"].is_null(), "{second}");
    let why = why_of(&second, "qe");
    assert!(
        why.iter()
            .any(|w| w.ends_with("its key differs in runtime")),
        "{why:?}"
    );
}

#[test]
fn a_rival_whose_libraries_cannot_be_listed_is_never_reused() {
    let (root, earlier) = reusable("reuse-unlisted");
    claim(&root, None);
    kept(&root, &earlier, "1_a.json");
    std::fs::remove_file(root.join("rivals/qe/bin/ldd")).unwrap();
    let ldd_elsewhere = ["/usr/bin/ldd", "/bin/ldd"]
        .iter()
        .any(|p| Path::new(p).exists());
    let (_, second) = claim(&root, Some(&earlier));
    let why = why_of(&second, "qe");
    match ldd_elsewhere {
        true => assert!(why.iter().any(|w| w.contains("runtime")), "{why:?}"),
        false => assert!(
            why.iter()
                .any(|w| w.contains("its libraries cannot be fingerprinted")),
            "{why:?}"
        ),
    }
    assert!(of(&second, "qe")["reused"].is_null(), "{second}");
}

#[test]
fn a_held_out_variant_beyond_the_generators_is_keyed_to_the_bytes_of_its_paired_input() {
    let (root, earlier) = reusable("reuse-held-out");
    let held = Tree(std::env::temp_dir().join(format!("xtask-reuse-held-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&*held);
    let beyond = INPUT.replace("[[0.0, 0.0, 0.25]]", "[[0.1, 0.1, 0.35]]");
    write(&held, "1_a/input.toml", &beyond);
    let pilot = |root: &Tree, earlier: Option<&Path>| {
        let bin = fake(root, "step -2");
        let mut session = Session::new(root, &bin, Tier::Claim, &root.join("records"))
            .with_rivals(&root.join("rivals"))
            .with_pilot()
            .with_held_out(&held);
        if let Some(dir) = earlier {
            session = session.with_rival_records(dir);
        }
        session.evaluate("1_a", both);
        let text = std::fs::read_to_string(root.join("records/1_a.json")).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()
    };
    let first = pilot(&root, None);
    let blocks = rivals(&first);
    for (input, text) in [("input", INPUT), ("held-out-input", beyond.as_str())] {
        for code in ["qe", "abinit"] {
            let block = blocks
                .iter()
                .find(|b| b["code"] == code && b["input"] == input)
                .unwrap_or_else(|| panic!("missing {code} block for {input}: {first}"));
            assert_eq!(
                block["reuse_key"]["identity"]["input_sha256"],
                sha256(text),
                "{code} {input}"
            );
        }
    }
    let variant = blocks
        .into_iter()
        .find(|b| b["code"] == "qe" && b["input"] == "held-out-input")
        .unwrap();
    let identity = &variant["reuse_key"]["identity"];
    assert_eq!(identity["paired"], "input", "{identity}");
    assert_eq!(
        identity["variant"], "a held-out variant beyond the generators",
        "{identity}"
    );
    assert!(identity["base"].is_null(), "{identity}");
    assert_eq!(identity["paired_sha256"], sha256(INPUT), "{identity}");
    kept(&root, &earlier, "1_a.json");
    write(
        &root,
        "benchmarks/1_a/input.toml",
        &INPUT.replace("[[0.0, 0.0, 0.25]]", "[[0.0, 0.0, 0.26]]"),
    );
    let second = pilot(&root, Some(&earlier));
    let rerun = (second["rival_reuse"]["rerun"].as_array().unwrap().iter())
        .find(|r| r["code"] == "qe" && r["input"] == "held-out-input")
        .unwrap();
    let why = rerun["why"].to_string();
    assert!(why.contains("its key differs in identity\""), "{why}");
}

#[test]
fn a_claim_refuses_rival_records_and_times_every_rival_fresh() {
    let (root, earlier) = reusable("reuse-claim");
    claim(&root, None);
    kept(&root, &earlier, "1_a.json");
    let refused = Session::from_vars(&root, |key: &str| match key {
        "ORBITAR_BIN" => Some("/bin/true".into()),
        "ORBITAR_TIER" => Some("claim".into()),
        "ORBITAR_RIVAL_RECORDS" => Some("/elsewhere".into()),
        _ => None,
    })
    .err()
    .unwrap();
    let rule = "ORBITAR_RIVAL_RECORDS reuses rival blocks in a pilot alone";
    assert!(refused.starts_with(rule), "{refused}");
    let bin = fake(&root, "step -2");
    let outcome = Session::new(&root, &bin, Tier::Claim, &root.join("records"))
        .with_rivals(&root.join("rivals"))
        .with_rival_records(&earlier)
        .evaluate("1_a", both);
    assert!(
        matches!(&outcome, Outcome::Fail(why) if why.contains(rule)),
        "{outcome:?}"
    );
    let text = std::fs::read_to_string(root.join("records/1_a.json")).unwrap();
    assert!(!text.contains("\"reused\""), "{text}");
}

#[test]
fn rival_records_reuse_only_in_the_claim_tier() {
    let root = rivals_tree("reuse-tier", INPUT, TUNED, PW, ABINIT);
    let refused = Session::from_vars(&root, |key: &str| match key {
        "ORBITAR_BIN" => Some("/bin/true".into()),
        "ORBITAR_TIER" => Some("node".into()),
        "ORBITAR_RIVAL_RECORDS" => Some("/elsewhere".into()),
        _ => None,
    })
    .err()
    .unwrap();
    assert!(
        refused.starts_with("ORBITAR_RIVAL_RECORDS reuses rival blocks in a pilot alone"),
        "{refused}"
    );
}

#[test]
fn the_measuring_protocol_names_only_files_of_this_checkout() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for file in xtask::harness::REUSE_PROTOCOL {
        assert!(root.join(file).is_file(), "{file}");
    }
}

fn file_sha256(path: &Path) -> String {
    super::hex(&<sha2::Sha256 as sha2::Digest>::digest(
        std::fs::read(path).unwrap(),
    ))
}

#[test]
fn a_fresh_rival_key_names_the_decks_the_runtime_and_the_node_that_its_rival_ran_with() {
    let (root, _) = reusable("reuse-fresh-key");
    let external_library = root.join("pace/liboutside.so");
    write(&root, "pace/liboutside.so", "outside the rival install");
    let external_path_sha256 = super::hex(&<sha2::Sha256 as sha2::Digest>::digest(
        external_library.as_os_str().as_encoded_bytes(),
    ));
    let rivals = [("qe", "pw.x", "pw.in"), ("abinit", "abinit", "run.abi")];
    for (code, program, deck) in rivals {
        let kept = root.join(format!("pace/decks-{code}"));
        std::fs::create_dir_all(&kept).unwrap();
        let bin = root.join(format!("rivals/{code}/bin/{program}"));
        let body = std::fs::read_to_string(&bin).unwrap();
        script(
            &bin,
            &format!(
                "cp {deck} \"$(mktemp '{}/deck.XXXXXX')\"\n{}",
                kept.display(),
                body.trim_start_matches("#!/bin/sh\n")
            ),
        );
        let ldd = root.join(format!("rivals/{code}/bin/ldd"));
        let body = std::fs::read_to_string(&ldd).unwrap();
        script(
            &ldd,
            &format!(
                "{}\nprintf '\\tliboutside.so => %s (0x0000)\\n' '{}'",
                body.trim_start_matches("#!/bin/sh\n"),
                external_library.display()
            ),
        );
    }
    git(&root, &["add", "-A"]);
    git(
        &root,
        &["commit", "-q", "-m", "rivals that keep their decks"],
    );
    let (_, first) = claim(&root, None);
    let memory_total_gib = (std::fs::read_to_string("/proc/meminfo").ok())
        .and_then(|m| {
            let kib = m.lines().find_map(|l| l.strip_prefix("MemTotal:"))?;
            kib.trim().strip_suffix("kB")?.trim().parse::<f64>().ok()
        })
        .map(|kib| (kib / 1_048_576.0).round());
    let limits = [
        "cpu.max",
        "cpu.weight",
        "cpuset.cpus.effective",
        "memory.high",
        "memory.max",
        "memory.swap.max",
        "pids.max",
    ];
    for (code, program, _) in rivals {
        let key = &of(&first, code)["reuse_key"];
        let decks: std::collections::BTreeSet<&str> = (key["decks"].as_object().unwrap().values())
            .map(|v| v.as_str().unwrap())
            .collect();
        let ran: std::collections::BTreeSet<String> =
            (std::fs::read_dir(root.join(format!("pace/decks-{code}"))).unwrap())
                .map(|entry| file_sha256(&entry.unwrap().path()))
                .collect();
        let ran: std::collections::BTreeSet<&str> = ran.iter().map(String::as_str).collect();
        assert_eq!(decks, ran, "{code}: {key}");
        assert_eq!(key["decks"].get("v2").is_some(), code == "abinit", "{key}");
        let mut runtime = serde_json::Map::new();
        runtime.insert("/bin/sh".into(), json!(file_sha256(Path::new("/bin/sh"))));
        runtime.insert(
            format!("<rivals>/{code}/bin/{program}"),
            json!(file_sha256(
                &root.join(format!("rivals/{code}/bin/{program}"))
            )),
        );
        runtime.insert(
            format!("<rivals>/{code}/lib/libfake.so"),
            json!(sha256("build 1")),
        );
        runtime.insert(
            format!("outside the rivals and the system: path sha256 {external_path_sha256}"),
            json!(file_sha256(&external_library)),
        );
        assert_eq!(key["runtime"], Value::Object(runtime), "{code}");
        assert_eq!(key["identity"]["variant"], "a case input", "{key}");
        let node = &key["node"];
        assert_eq!(
            node["memory_total_gib_rounded"],
            json!(memory_total_gib),
            "{node}"
        );
        for chain in ["harness", "user_service"] {
            let files: Vec<&String> =
                (node["cgroup_limits"][chain].as_object().unwrap().keys()).collect();
            assert_eq!(files, limits, "{node}");
        }
    }
    let invoked = |code: &str| of(&first, code)["reuse_key"]["invocation_sha256"].clone();
    assert_ne!(invoked("qe"), invoked("abinit"));
    for b in (first["speed"].as_array().unwrap().iter()).filter(|b| b["code"] == "orbitar") {
        for field in ["e_v2_ha", "p_ref_gpa", "reuse_key"] {
            assert!(b[field].is_null(), "{field}: {b}");
        }
    }
}

#[test]
fn under_frozen_stops_each_rivals_keyed_timed_deck_is_the_stress_printing_deck_that_ran() {
    let tuned = frozen(&["orbitar", "qe", "abinit"]);
    let pw = format!("e=-4.00000000\n{PW}\n{STRESSED_PW}");
    let abinit = format!("e=-2.000000000000\n{ABINIT}\n{STRESSED_ABINIT}");
    let (root, _) = reusable_from("reuse-frozen-key", &tuned, (&pw, &abinit));
    let rivals = [
        (
            "qe",
            "pw.x",
            "pw.in",
            ["conv_thr = 6e-5", "tstress = .true."],
        ),
        (
            "abinit",
            "abinit",
            "run.abi",
            ["tolvrs 2e-5", "optstress 1"],
        ),
    ];
    for (code, program, deck, _) in rivals {
        let kept = root.join(format!("pace/decks-{code}"));
        std::fs::create_dir_all(&kept).unwrap();
        let bin = root.join(format!("rivals/{code}/bin/{program}"));
        let body = std::fs::read_to_string(&bin).unwrap();
        script(
            &bin,
            &format!(
                "cp {deck} \"$(mktemp '{}/deck.XXXXXX')\"\n{}",
                kept.display(),
                body.trim_start_matches("#!/bin/sh\n")
            ),
        );
    }
    git(&root, &["add", "-A"]);
    git(
        &root,
        &["commit", "-q", "-m", "rivals that keep their decks"],
    );
    let (_, first) = claim(&root, None);
    for (code, _, _, lines) in rivals {
        let timed: std::collections::BTreeSet<String> =
            (std::fs::read_dir(root.join(format!("pace/decks-{code}"))).unwrap())
                .map(|entry| entry.unwrap().path())
                .filter(|path| {
                    let deck = std::fs::read_to_string(path).unwrap();
                    lines.iter().all(|l| deck.lines().any(|d| d.trim() == *l))
                })
                .map(|path| file_sha256(&path))
                .collect();
        let keyed = of(&first, code)["reuse_key"]["decks"]["timed"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(timed, [keyed].into(), "{code}: {first}");
    }
}

#[test]
fn a_library_that_the_rivals_own_loader_cannot_find_keeps_that_rival_from_reuse() {
    let (root, earlier) = reusable("reuse-not-found");
    claim(&root, None);
    kept(&root, &earlier, "1_a.json");
    script(
        &root.join("rivals/qe/bin/ldd"),
        "printf '\\tlibmissing.so => not found\\n'",
    );
    let (_, second) = claim(&root, Some(&earlier));
    assert!(of(&second, "qe")["reused"].is_null(), "{second}");
    assert!(!of(&second, "abinit")["reused"].is_null(), "{second}");
    let why = why_of(&second, "qe");
    assert!(
        why.iter().any(|w| w.ends_with("libmissing.so not found")),
        "{why:?}"
    );
}

#[test]
fn a_saved_live_pressure_without_its_pair_requires_a_fresh_reference() {
    damaged_pressure_is_rerun("reuse-pressure-pair", |b| {
        assert!(
            b.as_object_mut()
                .unwrap()
                .remove("pressure_reference")
                .unwrap()
                .is_object()
        );
    });
}

#[test]
fn a_tampered_pressure_beside_a_valid_pair_requires_a_fresh_reference() {
    damaged_pressure_is_rerun("reuse-tampered-pressure", |b| {
        assert!(b["pressure_reference"].is_object());
        b["p_ref_gpa"] = json!(0.001);
    });
}

#[test]
fn a_supplied_check_one_decade_beyond_the_next_tighter_stop_is_refused() {
    damaged_pressure_is_rerun("reuse-wrong-check-stop", |block| {
        let next = block["pressure_reference"]["tight"]["tolvrs"]
            .as_f64()
            .unwrap();
        let supplied = next / 10.0;
        let deck = block["reuse_key"]["decks"][format!("stress_{supplied:e}")]
            .as_str()
            .unwrap()
            .to_owned();
        let check = &mut block["pressure_reference"]["tight"];
        check["tolvrs"] = json!(supplied);
        check["deck_sha256"] = json!(deck);
    });
}

fn replay_pressure(name: &str, cap_tight: bool, damage: impl FnOnce(&mut Value)) -> Value {
    let (root, earlier) = reusable(name);
    write(
        &root,
        "benchmarks/1_a/inputs/b.toml",
        &INPUT.replace("0.25]]", "0.3]]"),
    );
    let path = root.join("rivals/abinit/bin/abinit");
    let mut body = std::fs::read_to_string(&path).unwrap();
    if cap_tight {
        body.push_str("\nif grep -qx 'tolvrs 1e-13' run.abi && ! grep -q '^tolrde ' run.abi; then echo 'nstep=500 was not enough SCF cycles to converge'; exit 0; fi\n");
    }
    body.push_str("\nif grep -q '^optstress 1' run.abi; then abinit_stress 0; fi\n");
    std::fs::write(path, body).unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "measure the second cell"]);
    claim(&root, None);
    let (mut saved, _) = kept(&root, &earlier, "prior.json");
    let block = saved["speed"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["input"] == "b" && r["code"] == "abinit")
        .unwrap();
    assert_eq!(block["p_ref_gpa"], 0.0, "{block}");
    let pair = &block["pressure_reference"];
    let decks = &block["reuse_key"]["decks"];
    assert_eq!(decks["stress_1e-12"], pair["coarse"]["deck_sha256"]);
    assert_ne!(decks["reference"], decks["stress_1e-12"]);
    let tight = if cap_tight {
        "stress_1e-13_retry"
    } else {
        "stress_1e-13"
    };
    assert_eq!(decks[tight], pair["tight"]["deck_sha256"]);
    assert_eq!(pair["coarse"]["retried"], false, "{pair}");
    assert_eq!(pair["tight"]["retried"], cap_tight, "{pair}");
    assert_ne!(decks["check"], decks["stress_1e-13"]);
    assert_ne!(decks["check"], decks["reference"]);
    damage(block);
    std::fs::write(earlier.join("prior.json"), saved.to_string()).unwrap();
    claim(&root, Some(&earlier)).1
}

fn replayed_pressure(record: &Value) -> &Value {
    rivals(record)
        .into_iter()
        .find(|r| r["input"] == "b" && r["code"] == "abinit")
        .unwrap()
}

fn damaged_pressure_is_rerun(name: &str, damage: impl FnOnce(&mut Value)) {
    let second = replay_pressure(name, false, damage);
    let block = replayed_pressure(&second);
    assert!(
        block["reused"].is_null() && block["pressure_reference"].is_object(),
        "{block}"
    );
    let reasons = why_of(&second, "abinit");
    assert!(
        reasons
            .iter()
            .any(|s| s.ends_with("it holds no reference pressure")),
        "{reasons:?}"
    );
}

#[test]
fn a_reference_from_a_different_stress_deck_requires_a_fresh_run() {
    damaged_pressure_is_rerun("reuse-wrong-stress-deck", |block| {
        block["pressure_reference"]["tight"]["deck_sha256"] =
            json!(sha256("different stress deck"));
    });
}

#[test]
fn a_pressure_pair_from_both_recorded_decks_is_reused() {
    let second = replay_pressure("reuse-matching-stress-decks", false, |_| {});
    let block = replayed_pressure(&second);
    assert!(
        block["reused"].is_object(),
        "{:?}",
        why_of(&second, "abinit")
    );
    assert_eq!(block["p_ref_gpa"], 0.0, "{block}");
}

#[test]
fn a_pair_with_a_cold_retry_is_reused_with_its_actual_deck() {
    let second = replay_pressure("reuse-retried-stress-deck", true, |_| {});
    assert!(
        replayed_pressure(&second)["reused"].is_object(),
        "{:?}",
        why_of(&second, "abinit")
    );
}

#[test]
fn a_retry_flag_that_disagrees_with_its_deck_requires_a_fresh_run() {
    let second = replay_pressure("reuse-retry-flag-disagrees", true, |block| {
        block["pressure_reference"]["tight"]["retried"] = json!(false);
    });
    let block = replayed_pressure(&second);
    assert!(block["reused"].is_null(), "{block}");
    let reasons = why_of(&second, "abinit");
    assert!(
        reasons
            .iter()
            .any(|s| s.ends_with("it holds no reference pressure")),
        "{reasons:?}"
    );
}

#[test]
fn a_pair_recorded_before_the_retry_flag_is_reused_by_either_deck() {
    let second = replay_pressure("reuse-retry-flag-absent", true, |block| {
        let pair = &mut block["pressure_reference"];
        for sample in ["coarse", "tight"] {
            pair[sample].as_object_mut().unwrap().remove("retried");
        }
    });
    assert!(
        replayed_pressure(&second)["reused"].is_object(),
        "{:?}",
        why_of(&second, "abinit")
    );
}

#[test]
fn a_plain_pair_flagged_retried_requires_a_fresh_run() {
    let second = replay_pressure("reuse-retry-flag-on-plain", false, |block| {
        block["pressure_reference"]["tight"]["retried"] = json!(true);
    });
    let block = replayed_pressure(&second);
    assert!(block["reused"].is_null(), "{block}");
    let reasons = why_of(&second, "abinit");
    assert!(
        reasons
            .iter()
            .any(|s| s.ends_with("it holds no reference pressure")),
        "{reasons:?}"
    );
}

#[test]
fn under_frozen_stops_a_rival_whose_pressure_pair_moved_is_never_reused() {
    let tuned = frozen(&["orbitar", "qe", "abinit"]);
    let pw = format!("e=-4.00000000\n{PW}\n{STRESSED_PW}");
    let abinit = format!("e=-2.000000000000\n{ABINIT}\n{STRESSED_ABINIT}");
    let (root, earlier) = reusable_from("reuse-frozen-pair", &tuned, (&pw, &abinit));
    claim(&root, None);
    kept(&root, &earlier, "1_a.json");
    let (_, same) = claim(&root, Some(&earlier));
    for code in ["qe", "abinit"] {
        assert!(!of(&same, code)["reused"].is_null(), "{code}: {same}");
    }
    let (head, tail) = tuned.split_once("[qe.timed_stop]").unwrap();
    let moved = tail.replacen("reference_stop = 1e-11", "reference_stop = 1e-12", 1);
    let moved = format!("{head}[qe.timed_stop]{moved}");
    assert_ne!(moved, tuned);
    write(
        &root,
        "benchmarks/TUNED.toml",
        &super::rival::with_layout_policies(&root, &moved),
    );
    git(&root, &["commit", "-qam", "qe's pair one decade tighter"]);
    let (_, second) = claim(&root, Some(&earlier));
    assert!(of(&second, "qe")["reused"].is_null(), "{second}");
    assert_eq!(
        of(&second, "qe")["pressure_reference"]["coarse"]["stop_ha"],
        json!(1e-11),
        "{second}"
    );
    assert!(!of(&second, "abinit")["reused"].is_null(), "{second}");
}
