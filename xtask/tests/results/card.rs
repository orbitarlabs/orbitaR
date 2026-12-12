use super::claim::{
    Cell, Claims, RECORD, accuracy, cells, claim_cases, claim_record, collected, lost,
    measured_record, skipping, solo_memory_case, summed,
};
use super::{WHAT, cases, commit, read, s11};
use crate::{has, lever, write};
use serde_json::json;
use sha2::{Digest, Sha256};
use statrs::statistics::Statistics as _;
use std::{fs, path::Path};

const CARDS: [&str; 8] = [
    "assets/benchmarks/card-speed-light.svg",
    "assets/benchmarks/card-speed-dark.svg",
    "assets/benchmarks/card-memory-light.svg",
    "assets/benchmarks/card-memory-dark.svg",
    "assets/benchmarks/card-scaling-light.svg",
    "assets/benchmarks/card-scaling-dark.svg",
    "assets/benchmarks/card-verification-light.svg",
    "assets/benchmarks/card-verification-dark.svg",
];

fn cards_of(root: &Path) -> Vec<String> {
    CARDS.iter().map(|p| read(root, p)).collect()
}

fn holds(card: &str, words: &[&str]) {
    for word in words {
        assert!(card.contains(word), "{word}: {card}");
    }
}

fn rendered(name: &str, cells: &[Cell], claims: Claims) -> Vec<String> {
    let root = claim_cases(name, cells, claims);
    let head = commit(&root, "head");
    let found = collected(&root, &claim_record(&root, &head, cells));
    assert_eq!(found, Vec::<String>::new());
    assert!(lever(&["results", "render"], &root).is_empty());
    cards_of(&root)
}

#[test]
fn a_passing_claim_record_gives_speed_memory_and_scaling_cards_that_show_its_numbers() {
    let root = claim_cases("cards", &cells(), Claims::Memory);
    let head = commit(&root, "head");
    assert!(collected(&root, &claim_record(&root, &head, &cells())).is_empty());
    assert!(lever(&["results", "render"], &root).is_empty());
    let first = cards_of(&root);
    assert!(lever(&["results", "render"], &root).is_empty());
    assert_eq!(cards_of(&root), first);
    assert_eq!(s11(&root), Vec::<String>::new());
    let [
        speed,
        speed_dark,
        memory,
        memory_dark,
        scaling,
        scaling_dark,
        verification,
        _,
    ] = &first[..]
    else {
        panic!("eight cards")
    };
    assert!(
        verification.is_empty(),
        "this tree has no verification case"
    );
    holds(
        speed,
        &[
            ">SPEED</text>",
            ">≥ 4.08×</text>",
            ">faster than QE</text>",
            ">≥ 3.00×</text>",
            ">faster than ABINIT</text>",
            ">95% CI lower bound (rounded down)</text>",
            ">geometric mean over 5 of 5 cells</text>",
            ">one representative cell: c</text>",
            ">of the cells that every rival ran, the one of least summed |log ratio − log G| over the rivals; ties go to the first by name</text>",
            ">64.0 s</text>",
            ">256.3 s</text>",
            ">192.2 s</text>",
            ">QE 7.5</text>",
            ">ABINIT 10.0.3</text>",
        ],
    );
    holds(
        memory,
        &[
            ">MEMORY</text>",
            ">2.00×</text>",
            ">less peak memory than QE</text>",
            ">geometric mean R (rounded down)</text>",
            ">over 4 of 5 cells in case 5</text>",
            ">2.09×</text>",
            ">one representative cell: b</text>",
            "least summed |log ratio − log R| over the rivals;",
            ">400 MB</text>",
            ">800 MB</text>",
            ">900 MB</text>",
            ">not in R against QE: input, too short to sample peak Pss</text>",
            ">not in R against ABINIT: input, too short to sample peak Pss</text>",
        ],
    );
    holds(
        scaling,
        &[
            ">SCALABILITY</text>",
            ">8.02×</text>",
            ">faster than QE at 128 atoms</text>",
            ">3.00×</text>",
            ">faster than ABINIT at 128 atoms</text>",
            ">ratio (rounded down)</text>",
            ">from median T(δ) of d</text>",
            ">N^1.85</text>",
            ">least squares over 2–128 atoms</text>",
            ">QE α 2.15 over 2–128 atoms</text>",
            ">ABINIT α 1.85 over 2–128 atoms</text>",
            ">0.1 s</text>",
            ">10000 s</text>",
        ],
    );
    assert_eq!(scaling.matches("<polyline").count(), 3, "{scaling}");
    assert_eq!(scaling.matches("<circle").count(), 12, "{scaling}");
    for card in [speed, memory, scaling] {
        holds(
            card,
            &[
                ">8 threads on Stand-in CPU · one node</text>",
                &format!(">case 5 · orbitaR at commit {}</text>", &head[..7]),
                ">δ = 0.1 meV/atom from converged energy</text>",
                ">QE 7.5 (h19104ac_2) · ABINIT 10.0.3 (h2b8cb88_2)</text>",
            ],
        );
        assert!(!card.contains("accuracy target"), "{card}");
        assert!(
            card.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"960.0\""),
            "{card}"
        );
        assert!(
            !card.contains("href") && !card.contains("url(") && !card.contains("@import"),
            "{card}"
        );
    }
    for (light, dark) in [
        (speed, speed_dark),
        (memory, memory_dark),
        (scaling, scaling_dark),
    ] {
        holds(light, &["fill=\"#f6f4ef\"", "fill=\"#bf6038\""]);
        holds(dark, &["fill=\"#101112\"", "fill=\"#eb965f\""]);
        assert!(!light.contains("#eb965f") && !dark.contains("#bf6038"));
    }
    write(&root, CARDS[2], &memory.replace("2.00×", "2.10×"));
    fs::remove_file(root.join(CARDS[5])).unwrap();
    let found = s11(&root);
    for path in [CARDS[2], CARDS[5]] {
        assert!(has(&found, &format!("S11 {path} differs")), "{found:?}");
    }
}

#[test]
fn claim_card_captions_report_the_pinned_energy_and_pressure_targets_with_delta() {
    let root = claim_cases("cards-accuracy-target", &cells(), Claims::Memory);
    let energy = 1.25 / (xtask::harness::acwf::HARTREE_EV * 1e3);
    let rivals = read(&root, "benchmarks/RIVALS.toml")
        .replace(
            "energy_difference_ha_per_atom = 3.674932217565499e-5",
            &format!("energy_difference_ha_per_atom = {energy:?}"),
        )
        .replace("pressure_gpa = 0.1", "pressure_gpa = 0.24");
    write(&root, "benchmarks/RIVALS.toml", &rivals);
    let head = commit(&root, "targets");
    let mut record = claim_record(&root, &head, &cells());
    let mut accuracy = accuracy();
    accuracy["target_energy_difference_ha_per_atom"] = json!(energy);
    accuracy["target_pressure_gpa"] = json!(0.24);
    record["speed"][0]["accuracy"] = accuracy;
    record["speed"][1]["accuracy"] = json!({
        "target_energy_difference_ha_per_atom": energy,
        "target_pressure_gpa": 0.24,
    });
    assert!(collected(&root, &record).is_empty());
    assert!(lever(&["results", "render"], &root).is_empty());
    let line = "δ = 0.1 meV/atom from converged energy · accuracy targets of 1.25 meV/atom on E(V₁)−E(V₂), 0.24 GPa on pressure";
    for card in &cards_of(&root)[..6] {
        holds(card, &[&format!(">{line}</text>")]);
    }
    assert_eq!(s11(&root), Vec::<String>::new());
}

#[test]
fn speed_heroes_label_the_time_to_the_pinned_delta_in_both_themes() {
    let mut zero = cells();
    zero[0].atoms = 0;
    let root = claim_cases("cards-time-to-delta", &zero, Claims::Speed);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, &zero);
    record["speed"][0]["e_ref_shift_ha"] = serde_json::Value::Null;
    record["speed"][0]["rival"] = json!({});
    let mut record = summed(&root, record);
    assert!(collected(&root, &record).is_empty());
    assert!(lever(&["results", "render"], &root).is_empty());
    for card in &cards_of(&root)[..2] {
        let svg = roxmltree::Document::parse(card).unwrap();
        let heroes: Vec<_> = (svg.root_element().children())
            .filter(|n| n.has_tag_name("text") && n.attribute("y") == Some("228.0"))
            .filter_map(|n| n.text())
            .collect();
        assert_eq!(heroes, ["time to 0.1 meV/atom"; 2]);
    }

    record["speed"][3]["delta_ha"] = json!(1.0);
    write(&root, "benchmarks/RECORDS.jsonl", &record.to_string());
    let refused = lever(&["results", "render"], &root);
    assert!(
        has(&refused, "pins a record that no row may keep"),
        "{refused:?}"
    );
}

#[test]
fn a_configured_skip_is_named_on_the_speed_card_and_leaves_the_mean_over_fewer_cells() {
    let cards = rendered("cards-skips", &skipping(), Claims::Speed);
    holds(
        &cards[0],
        &[
            ">geometric mean over 4 of 5 cells</text>",
            ">not timed: QE c (32 atoms), skipped: no dataset converges it</text>",
        ],
    );
    assert!(
        cards[4].is_empty(),
        "a speed claim has no series: {}",
        cards[4]
    );
}

#[test]
fn a_long_skip_reason_wraps_inside_the_card_and_the_footer_uses_recorded_threads() {
    let root = claim_cases("cards-long-skip", &cells(), Claims::Memory);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, &cells());
    record["node"]["host"]["cpu"] = "AMD EPYC 9645 96-Core Processor".into();
    record["node"]["host"]["cores"] = 96.into();
    assert!(collected(&root, &summed(&root, record)).is_empty());
    let mut results: toml::Table = toml::from_str(&read(&root, "benchmarks/RESULTS.toml")).unwrap();
    let claim = results["case"].as_array_mut().unwrap().last_mut().unwrap()["claim"]
        .as_table_mut()
        .unwrap();
    claim.remove("versus");
    let wide = "W".repeat(149);
    let digits = "8".repeat(96);
    let narrow = format!("{} {}", "fitted".repeat(19), "i".repeat(35));
    let capitals = "B".repeat(86);
    let reason = format!("{wide} {narrow} {capitals} fin {digits} tail");
    let skips: String = ["abinit", "qe"]
        .into_iter()
        .map(|code| {
            format!(
                "[[rows]]\ncode = \"{code}\"\ninput = \"Si128\"\natoms = 128\nkind = \"skipped\"\nreason = \"{reason}\"\n"
            )
        })
        .collect();
    claim.insert(
        "skip".into(),
        toml::from_str::<toml::Table>(&skips)
            .unwrap()
            .remove("rows")
            .unwrap(),
    );
    write(
        &root,
        "benchmarks/RESULTS.toml",
        &toml::to_string(&results).unwrap(),
    );
    assert!(lever(&["results", "render"], &root).is_empty());
    for card in &cards_of(&root)[4..6] {
        let svg = roxmltree::Document::parse(card).unwrap();
        let root = svg.root_element();
        let width: f64 = root.attribute("width").unwrap().parse().unwrap();
        let height: f64 = root.attribute("height").unwrap().parse().unwrap();
        let footer: Vec<_> = (root.children())
            .filter(|n| n.has_tag_name("text") && n.attribute("x") == Some("48.0"))
            .filter(|n| n.attribute("y").unwrap().parse::<f64>().unwrap() > 700.0)
            .collect();
        let captions: Vec<_> = footer.iter().map(|n| n.text().unwrap()).collect();
        assert!(captions[0].starts_with("8 threads on AMD EPYC 9645 96-Core Processor"));
        assert!(captions.contains(&"not timed: ABINIT, QE Si128 (128 atoms), skipped:"));
        assert_eq!(captions.concat().matches('W').count(), wide.len());
        assert!(captions.contains(&digits.as_str()), "{captions:?}");
        assert!(captions.contains(&narrow.as_str()), "{captions:?}");
        assert!(captions.contains(&capitals.as_str()), "{captions:?}");
        assert!(captions.contains(&"tail"), "{captions:?}");
        for (node, caption) in footer.iter().zip(captions) {
            let font: f64 = node.attribute("font-size").unwrap().parse().unwrap();
            let y: f64 = node.attribute("y").unwrap().parse().unwrap();
            assert!(48.0 + font * caption.matches('W').count() as f64 <= width - 48.0);
            assert!(y + font <= height);
        }
    }
}

#[test]
fn the_case_eleven_label_names_both_speed_rivals_on_the_results_chart() {
    let root = claim_cases("cards-rivals-label", &cells(), Claims::Speed);
    let whats: toml::Table =
        toml::from_str(include_str!("../../../benchmarks/results-what.toml")).unwrap();
    let fixture = read(&root, "benchmarks/results-what.toml");
    write(
        &root,
        "benchmarks/results-what.toml",
        &fixture.replace(
            "F vs reference; speed vs rivals",
            whats["11"]["what"].as_str().unwrap(),
        ),
    );
    let head = commit(&root, "head");
    assert!(collected(&root, &claim_record(&root, &head, &cells())).is_empty());
    assert!(lever(&["results", "render"], &root).is_empty());
    let label = "F/atom vs ABINIT, speed vs QE and ABINIT";
    for path in [super::LIGHT, super::DARK] {
        holds(&read(&root, path), &[&format!(">{label}</text>")]);
    }
    holds(&read(&root, super::PAGE), &[label]);
}

#[test]
fn a_ratio_that_shows_no_advantage_is_worded_as_a_plain_quotient() {
    let mut slower = cells();
    slower[3].runs[1] = Some((256.0, 12_800_000_000));
    let cards = rendered("cards-neutral", &slower, Claims::Memory);
    holds(
        &cards[4],
        &[
            ">0.50×</text>",
            ">QE time ÷ orbitaR time at 128 atoms</text>",
        ],
    );
    assert!(!cards[4].contains("faster than QE"), "{}", cards[4]);
}

#[test]
fn the_scaling_headline_uses_the_timed_run_ranges_at_the_largest_cell() {
    let mine = [504.0, 510.0, 512.0, 515.0, 520.0];
    for (name, theirs, overlap) in [
        (
            "cards-ranges-overlap",
            [515.0, 522.0, 524.0, 527.0, 532.0],
            true,
        ),
        (
            "cards-ranges-touch",
            [520.0, 522.0, 524.0, 527.0, 532.0],
            true,
        ),
        (
            "cards-ranges-apart",
            [521.0, 522.0, 524.0, 527.0, 532.0],
            false,
        ),
    ] {
        let inputs = cells();
        let root = claim_cases(name, &inputs, Claims::Memory);
        let head = commit(&root, "head");
        let mut record = measured_record(&head, &inputs);
        for (code, timed) in [("orbitar", mine), ("qe", theirs)] {
            let block = record["speed"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|b| b["code"] == code && b["input"] == "d")
                .unwrap();
            block["t_delta_s"] = json!(timed);
            block["wall_s"] = json!(timed.map(|t| t + 1.0));
            block["range_t_delta_s"] = json!([timed[0], timed[4]]);
            block["median_t_delta_s"] = json!(timed[2]);
            let times = timed.as_slice();
            block["cv_t_delta"] = json!(times.std_dev() / times.mean());
        }
        assert!(collected(&root, &summed(&root, record)).is_empty());
        assert!(lever(&["results", "render"], &root).is_empty());
        for card in &cards_of(&root)[4..6] {
            holds(
                card,
                &[">1.02×</text>", ">faster than ABINIT at 128 atoms</text>"],
            );
            if overlap {
                holds(
                    card,
                    &[
                        ">level with QE at 128 atoms</text>",
                        ">(ranges overlap)</text>",
                    ],
                );
                assert!(
                    !card.contains(">faster than QE at 128 atoms</text>"),
                    "{name}"
                );
            } else {
                holds(card, &[">faster than QE at 128 atoms</text>"]);
                assert!(!card.contains(">(ranges overlap)</text>"), "{name}");
            }
        }
    }
}

#[test]
fn a_lost_orbitar_run_prevents_a_faster_headline_at_the_largest_cell() {
    let inputs = cells();
    let root = claim_cases("cards-orbitar-loss", &inputs, Claims::Memory);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, &inputs);
    let block = record["speed"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|b| b["code"] == "orbitar" && b["input"] == "d")
        .unwrap();
    let timed = [
        450.0, 512.0, 570.0, 512.0, 512.0, 512.0, 512.0, 512.0, 512.0,
    ];
    let times = timed.as_slice();
    block["t_delta_s"] = json!(timed);
    block["wall_s"] = json!(timed.map(|t| t + 1.0));
    for key in ["peak_rss_bytes", "peak_pss_bytes", "steps"] {
        let samples = block[key].as_array_mut().unwrap();
        samples.resize(timed.len(), samples[0].clone());
    }
    block["losses"] = json!(["orbitar: lost"]);
    block["range_t_delta_s"] = json!([450.0, 570.0]);
    block["cv_t_delta"] = json!(times.std_dev() / times.mean());
    for key in ["load", "during"] {
        let readings = block[key].as_array_mut().unwrap();
        readings.resize(timed.len() + 2, readings[0].clone());
    }
    for key in ["runs_s", "peak_rss_bytes"] {
        let samples = record[key].as_array_mut().unwrap();
        samples.resize(samples.len() + timed.len() - 5, samples[0].clone());
    }
    assert_eq!(
        collected(&root, &summed(&root, record)),
        Vec::<String>::new()
    );
    assert!(lever(&["results", "render"], &root).is_empty());
    for card in &cards_of(&root)[4..6] {
        holds(
            card,
            &[
                ">8.02×</text>",
                ">level with QE at 128 atoms</text>",
                ">level with ABINIT at 128 atoms</text>",
                ">(ranges overlap)</text>",
            ],
        );
        assert!(!card.contains("faster than"), "{card}");
    }
}

#[test]
fn close_scaling_endpoints_keep_distinct_labels_and_their_measured_positions() {
    for (name, times, point_y) in [
        (
            "cards-close-endpoints",
            [512.0, 520.0, 1537.536],
            ["427.4", "427.0", "398.8"],
        ),
        (
            "cards-bottom-endpoints",
            [0.1, 0.101, 0.102],
            ["650.0", "649.7", "649.4"],
        ),
    ] {
        let mut inputs = cells();
        for (run, time) in inputs[3].runs.iter_mut().zip(times) {
            run.as_mut().unwrap().0 = time;
        }
        let cards = rendered(name, &inputs, Claims::Memory);
        for card in &cards[4..6] {
            let svg = roxmltree::Document::parse(card).unwrap();
            let nodes = || svg.root_element().children();
            let coordinate = |node: roxmltree::Node<'_, '_>, name| {
                node.attribute(name).unwrap().parse::<f64>().unwrap()
            };
            let mut labels: Vec<_> = ["orbitaR", "QE", "ABINIT"]
                .into_iter()
                .zip(point_y)
                .map(|(series, expected_y)| {
                    let label = nodes()
                        .find(|n| n.has_tag_name("text") && n.text() == Some(series))
                        .unwrap();
                    (expected_y.parse::<f64>().unwrap(), expected_y, label)
                })
                .collect();
            labels.sort_by(|a, b| a.0.total_cmp(&b.0));
            let boxes: Vec<_> = labels
                .iter()
                .map(|&(_, _, label)| {
                    let y = coordinate(label, "y");
                    assert!((355.0..=655.0).contains(&y), "{name}: {card}");
                    (y - coordinate(label, "font-size"), y + 4.0)
                })
                .collect();
            assert!(
                boxes.windows(2).all(|pair| pair[0].1 <= pair[1].0),
                "{name}: overlapping label boxes {boxes:?}"
            );
            for (point_y, expected_y, label) in labels {
                let fill = label.attribute("fill").unwrap();
                assert!(nodes().any(|n| {
                    n.has_tag_name("circle")
                        && n.attribute("fill") == Some(fill)
                        && n.attribute("cx") == Some("816.0")
                        && n.attribute("cy") == Some(expected_y)
                }));
                let y = coordinate(label, "y") - 5.0;
                if (y - point_y).abs() > 0.05 {
                    assert!(nodes().any(|n| {
                        n.has_tag_name("line")
                            && n.attribute("stroke") == Some(fill)
                            && n.attribute("x1") == Some("821.0")
                            && n.attribute("x2") == Some("826.0")
                            && n.attribute("y1") == Some(expected_y)
                            && (coordinate(n, "y2") - y).abs() < 0.05
                    }));
                }
            }
        }
    }
}

#[test]
fn a_bound_just_below_a_hundredth_is_cut_and_never_rounded_up() {
    let mut close = cells();
    for cell in &mut close {
        let (t, pss) = cell.runs[0].unwrap();
        cell.runs[2] = Some((t * 1.229_999_999_9, pss * 2));
    }
    let cards = rendered("cards-cut", &close, Claims::Speed);
    holds(
        &cards[0],
        &[
            ">≥ 1.22×</text>",
            ">faster than ABINIT</text>",
            ">95% CI lower bound (rounded down)</text>",
        ],
    );
    assert!(!cards[0].contains("1.23×"), "{}", cards[0]);
}

#[test]
fn a_memory_mean_rounds_down_to_the_hundredth() {
    let close = steady([(8.0, 1_000_000), (48.0, 2_099_000), (32.0, 1_736_000)]);
    let cards = rendered("cards-floor-memory", &close, Claims::Memory);
    for card in &cards[2..4] {
        holds(
            card,
            &[
                ">2.09×</text>",
                ">1.73×</text>",
                ">geometric mean R (rounded down)</text>",
                ">over 5 of 5 cells in case 5</text>",
            ],
        );
    }
}

#[test]
fn a_failing_claim_record_makes_no_card_and_render_removes_a_stray_one() {
    let root = claim_cases("no-card", &cells(), Claims::Memory);
    let head = commit(&root, "head");
    let mut failing = claim_record(&root, &head, &cells());
    failing["outcome"] = "fail".into();
    failing["failures"] = serde_json::json!(["G against qe is below its bar"]);
    assert!(collected(&root, &failing).is_empty());
    let results = read(&root, "benchmarks/RESULTS.toml");
    assert!(
        results.contains("id = \"5_e\"") && !results.contains("[case.claim"),
        "{results}"
    );
    assert!(lever(&["results", "render"], &root).is_empty());
    assert!(CARDS.iter().all(|p| !root.join(p).exists()));
    write(&root, CARDS[0], "<svg/>");
    assert_eq!(
        s11(&root),
        [format!(
            "science: S11 {} exists, but no row of benchmarks/RESULTS.toml backs it; `cargo xtask results render` removes it",
            CARDS[0]
        )]
    );
    assert!(lever(&["results", "render"], &root).is_empty());
    assert!(!root.join(CARDS[0]).exists());
    fs::remove_file(root.join("benchmarks/RESULTS.toml")).unwrap();
    fs::remove_file(root.join(RECORD)).unwrap();
    write(&root, CARDS[7], "<svg/>");
    assert!(has(
        &s11(&root),
        &format!("S11 {} exists without benchmarks/RESULTS.toml", CARDS[7])
    ));
}

const CHECKS: [(&str, &str, &str); 6] = [
    (
        "6_f",
        "free_energy_error_ha_max = 5e-10",
        r#""free_energy_error_ha":1.7e-10"#,
    ),
    (
        "9_i",
        "term_difference_ha_max = 0.0\nfermi_level_difference_ha_max = 0.0",
        r#""term_difference_ha":0.0,"fermi_level_difference_ha":0.0"#,
    ),
    (
        "13_m",
        "gaas_force_difference_ha_bohr_max = 1e-6",
        r#""gaas_force_difference_ha_bohr":2.4e-7"#,
    ),
    (
        "15_o",
        "gaas_stress_difference_ha_bohr3_max = 1.0\nafm_order_share_min = 0.5",
        r#""gaas_stress_difference_ha_bohr3":0.375,"afm_order_share":0.6"#,
    ),
    (
        "20_t",
        "free_energy_error_ha_max = 5e-10",
        r#""free_energy_error_ha":2.0e-10"#,
    ),
    (
        "22_v",
        "fe_stress_difference_ha_bohr3_max = 2e-9",
        r#""fe_stress_difference_ha_bohr3":1e-10"#,
    ),
];

fn check_record(id: &str, commit: &str, metrics: &str, outcome: &str) -> String {
    let (_, tolerance, _) = CHECKS.iter().find(|c| c.0 == id).unwrap();
    bounded_record(id, tolerance, commit, metrics, outcome)
}

fn bounded_record(id: &str, tolerance: &str, commit: &str, metrics: &str, outcome: &str) -> String {
    let tolerance: Vec<String> = (tolerance.lines())
        .map(|l| l.split_once(" = ").unwrap())
        .map(|(k, v)| format!("\"{k}\":{v}"))
        .collect();
    format!(
        r#"{{"schema":4,"failures":[],"filter":null,"case":"{id}","tier":"push","commit":"{commit}","dirty":false,"pilot":false,"engine_sha256":"{}","outcome":"{outcome}","metrics":{{{metrics}}},"tolerance":{{{}}}}}"#,
        "ef".repeat(32),
        tolerance.join(",")
    )
}

fn verified(name: &str) -> (crate::Tree, String) {
    verified_with(name, &CHECKS)
}

fn verified_with(name: &str, checks: &[(&str, &str, &str)]) -> (crate::Tree, String) {
    let root = cases(name);
    let mut what = WHAT.to_owned();
    for &(id, tolerance, _) in checks {
        write(
            &root,
            &format!("benchmarks/{id}/case.toml"),
            &format!(
                "[case]\ntier = \"push\"\nstatus = \"active\"\nclaims = [\"correctness\"]\nreference = \"analytic\"\n\n[tolerance]\n{tolerance}\n"
            ),
        );
        let (number, _) = id.split_once('_').unwrap();
        let metrics: Vec<String> = (tolerance.lines())
            .map(|l| l.split_once(" = ").unwrap().0)
            .map(|k| format!("\"{}\"", &k[..k.len() - 4]))
            .collect();
        let (phrase, unit) = match number {
            "9" => ("2 vs 8 threads", ""),
            "13" => ("forces vs finite differences", "Ha/Bohr"),
            "15" | "22" => ("stress vs finite differences", "Ha/Bohr³"),
            _ => ("F vs ABINIT", "Ha"),
        };
        what.push_str(&format!(
            "\n[{number}]\nwhat = \"{phrase}\"\nmetric = [{}]\nunit = \"{unit}\"\n",
            metrics.join(", ")
        ));
    }
    write(&root, "benchmarks/results-what.toml", &what);
    let head = commit(&root, "checks");
    for &(id, tolerance, metrics) in checks {
        write(
            &root,
            &format!("target/benchmarks/push/{id}.json"),
            &bounded_record(id, tolerance, &head, metrics, "pass"),
        );
    }
    assert_eq!(lever(&["results", "collect"], &root), Vec::<String>::new());
    assert!(lever(&["results", "render"], &root).is_empty());
    (root, head)
}

#[test]
fn the_verification_card_shows_each_active_check_against_its_bound_and_only_when_every_one_passes()
{
    let (root, head) = verified("verification");
    let cards = cards_of(&root);
    assert!(
        cards[..6].iter().all(String::is_empty),
        "no claim row, no claim card"
    );
    let (light, dark) = (&cards[6], &cards[7]);
    holds(
        light,
        &[
            ">VERIFICATION</text>",
            ">1.7 × 10⁻¹⁰ Ha</text>",
            ">case 6</text>",
            ">bound 5.0 × 10⁻¹⁰</text>",
            ">2.0 × 10⁻¹⁰ Ha</text>",
            ">case 20</text>",
            ">free energy vs ABINIT</text>",
            ">r2SCAN, same datasets</text>",
            ">dF/dx ✓</text>",
            ">cases 13, 15, 22</text>",
            ">worst ≤ 38% of its bound</text>",
            ">All zero</text>",
            ">2 measured differences</text>",
            ">2 vs 8 threads</text>",
            ">case 9</text>",
            &format!(
                ">orbitaR at commit {} · verification, separate from accuracy</text>",
                &head[..7]
            ),
        ],
    );
    holds(dark, &["fill=\"#101112\"", ">dF/dx ✓</text>"]);
    assert_eq!(s11(&root), Vec::<String>::new());
    write(
        &root,
        "target/benchmarks/push/15_o.json",
        &check_record(
            "15_o",
            &head,
            r#""gaas_stress_difference_ha_bohr3":2.0,"afm_order_share":0.6"#,
            "fail",
        ),
    );
    assert!(lever(&["results", "collect"], &root).is_empty());
    assert!(has(
        &s11(&root),
        "card-verification-light.svg exists, but no row"
    ));
    assert!(lever(&["results", "render"], &root).is_empty());
    assert!(cards_of(&root).iter().all(String::is_empty));
}

fn pinned(cards: &[String], head: &str) -> Vec<String> {
    (cards.iter())
        .map(|card| card.replace(&head[..7], "0000000"))
        .map(|card| crate::harness::hex(&Sha256::digest(card)))
        .collect()
}

const DRAWN_SHA256: [&str; 8] = [
    "speed-light 55dcb130067ddc8c3acb873b8e29dfd0ce244fb051a1423251e7c5e23eb5c5fa",
    "speed-dark 279960751f4fdf60f6e2d7ca64cc60d7422818f6ff363a227da285a262d6fc84",
    "memory-light e9fb36726d760b6a31ddbb823cfcba4e19130176dd6f2b6f4931e34b7be7a59d",
    "memory-dark 706301eab3cd02c58f4516628f14b2f68dd1d2dbf9f7a0085e7e49afa6183719",
    "scaling-light 338932270bc5bda62f07090174b8186fbcd7ecaafc5e4130692ea4b3d41d73be",
    "scaling-dark 0a1ccfd9431828bcf09b8ac77dbe3f892aff2c442625bfe62791c349f820cd40",
    "verification-light 1448daee1bd2f5e98e94a4e28977894ea21ccc97f9919d0fa936b4dbc1fe1ec0",
    "verification-dark fba71f5efbe8fe48fe4f1347dd735e70204b0002f65fde74ade1d93864bbab36",
];

const DRAWN: [&str; 8] = [
    "speed-light",
    "speed-dark",
    "memory-light",
    "memory-dark",
    "scaling-light",
    "scaling-dark",
    "verification-light",
    "verification-dark",
];

#[test]
fn each_card_of_a_fixed_record_keeps_its_drawn_bytes() {
    let root = claim_cases("cards-pinned", &cells(), Claims::Memory);
    let head = commit(&root, "head");
    assert!(collected(&root, &claim_record(&root, &head, &cells())).is_empty());
    assert!(lever(&["results", "render"], &root).is_empty());
    let mut found = pinned(&cards_of(&root)[..6], &head);
    let (checks, head) = verified("cards-pinned-checks");
    found.extend(pinned(&cards_of(&checks)[6..], &head));
    let named: Vec<String> = (DRAWN.iter().zip(&found))
        .map(|(card, sha)| format!("{card} {sha}"))
        .collect();
    assert_eq!(named, DRAWN_SHA256);
}

fn steady(at_b: [(f64, u64); 3]) -> Vec<Cell> {
    let mut steady = cells();
    for (cell, scale) in steady.iter_mut().zip([0.5, 1.0, 2.0, 4.0, 8.0]) {
        cell.runs = at_b.map(|(t, pss)| Some((t * scale, (pss as f64 * scale) as u64)));
    }
    steady
}

#[test]
fn each_bar_names_its_time_and_its_peak_in_the_unit_of_their_range() {
    for (name, at_b, shown) in [
        (
            "cards-units-low",
            [
                (9.5, 1_000_000_000),
                (600.0, 2_000_000_000),
                (36_000.0, 1_500_000_000),
            ],
            [
                ">9.50 s</text>",
                ">10.0 min</text>",
                ">10.0 h</text>",
                ">1.00 GB</text>",
                ">2.00 GB</text>",
                ">1.50 GB</text>",
            ],
        ),
        (
            "cards-units-high",
            [
                (10.0, 250_000_000),
                (700.0, 999_000_000),
                (40_000.0, 500_000_000),
            ],
            [
                ">10.0 s</text>",
                ">11.7 min</text>",
                ">11.1 h</text>",
                ">250 MB</text>",
                ">999 MB</text>",
                ">500 MB</text>",
            ],
        ),
    ] {
        let cards = rendered(name, &steady(at_b), Claims::Memory);
        holds(&cards[0], &[">one representative cell: b</text>"]);
        holds(&cards[0], &shown[..3]);
        holds(&cards[2], &shown[3..]);
    }
}

#[test]
fn a_size_series_flat_at_one_power_of_ten_spans_one_decade_above_it() {
    let mut flat = cells();
    for cell in &mut flat {
        cell.runs = [Some((10.0, 400_000_000)); 3];
    }
    let cards = rendered("cards-flat", &flat, Claims::Memory);
    holds(&cards[4], &[">10 s</text>", ">100 s</text>"]);
    assert!(!cards[4].contains(">1 s</text>"), "{}", cards[4]);
    assert!(!cards[4].contains("NaN"), "{}", cards[4]);
}

#[test]
fn identical_timing_ranges_at_the_largest_size_are_worded_as_level() {
    let mut even = cells();
    even[3].runs[1] = Some((512.0, 12_864_000_000));
    let cards = rendered("cards-even", &even, Claims::Memory);
    holds(
        &cards[4],
        &[
            ">1.00×</text>",
            ">level with QE at 128 atoms</text>",
            ">(ranges overlap)</text>",
        ],
    );
    assert!(!cards[4].contains("faster than QE"), "{}", cards[4]);
}

#[test]
fn a_size_series_of_orbitar_alone_draws_no_scaling_card() {
    let root = super::cases("cards-solo");
    let head = commit(&root, "solo");
    solo_memory_case(&root, &head);
    commit(&root, "solo case");
    assert_eq!(lever(&["results", "collect"], &root), Vec::<String>::new());
    assert!(lever(&["results", "render"], &root).is_empty());
    assert!(cards_of(&root)[4].is_empty());
}

#[test]
fn the_scaling_card_takes_the_first_row_with_orbitars_and_a_rivals_series() {
    let root = claim_cases("cards-two-rows", &cells(), Claims::Memory);
    let head = commit(&root, "head");
    solo_memory_case(&root, &head);
    let head = commit(&root, "solo case");
    let found = collected(&root, &claim_record(&root, &head, &cells()));
    assert_eq!(found, Vec::<String>::new());
    let results = read(&root, "benchmarks/RESULTS.toml");
    assert!(
        results.find("id = \"4_d\"") < results.find("id = \"5_e\""),
        "{results}"
    );
    assert!(lever(&["results", "render"], &root).is_empty());
    holds(
        &cards_of(&root)[4],
        &[">faster than QE at 128 atoms</text>"],
    );
}

#[test]
fn a_size_series_of_two_sizes_draws_its_scaling_card() {
    let mut two = cells();
    for cell in &mut two[2..] {
        cell.atoms = 8;
    }
    let cards = rendered("cards-two-sizes", &two, Claims::Memory);
    holds(
        &cards[4],
        &[
            ">SCALABILITY</text>",
            ">least squares over 2–8 atoms</text>",
        ],
    );
}

#[test]
fn a_rival_that_lost_every_run_of_the_representative_cell_shows_a_lost_run_bar_on_each_card() {
    let root = claim_cases("cards-lost", &cells(), Claims::Speed);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, &cells());
    lost(&mut record, "qe");
    let found = collected(&root, &summed(&root, record));
    assert_eq!(found, Vec::<String>::new());
    assert!(lever(&["results", "render"], &root).is_empty());
    let cards = cards_of(&root);
    let qe_bar = "width=\"540.0\" height=\"38.0\" rx=\"6.0\" fill=\"#2f7f78\"";
    for card in [&cards[0], &cards[2]] {
        holds(card, &[">lost run</text>", qe_bar]);
        assert!(!card.contains("inf"), "{card}");
    }
}

#[test]
fn a_card_whose_finite_bars_are_all_zero_draws_them_at_full_length() {
    let mut zero = cells();
    for cell in &mut zero {
        let (t, _) = cell.runs[0].unwrap();
        cell.runs[0] = Some((t, 0));
    }
    let root = claim_cases("cards-zero", &zero, Claims::Speed);
    let head = commit(&root, "head");
    let mut record = measured_record(&head, &zero);
    lost(&mut record, "qe");
    lost(&mut record, "abinit");
    let found = collected(&root, &summed(&root, record));
    assert_eq!(found, Vec::<String>::new());
    assert!(lever(&["results", "render"], &root).is_empty());
    let memory = &cards_of(&root)[2];
    holds(
        memory,
        &[
            "<rect x=\"240.0\" y=\"358.0\" width=\"540.0\" height=\"38.0\" rx=\"6.0\" fill=\"#bf6038\"/>",
            "<text x=\"792.0\" y=\"383.0\" font-size=\"17.0\" font-weight=\"600\" fill=\"#171817\">0 MB</text>",
        ],
    );
    assert!(!memory.contains("NaN"), "{memory}");
}

#[test]
fn verification_reserves_two_lines_for_a_caption_with_multiple_commits() {
    let (root, head) = verified("verification-multiple-commits");
    let later = commit(&root, "later verification");
    write(
        &root,
        "target/benchmarks/push/9_i.json",
        &check_record("9_i", &later, CHECKS[1].2, "pass"),
    );
    assert!(lever(&["results", "collect"], &root).is_empty());
    assert!(lever(&["results", "render"], &root).is_empty());

    let mut commits = [&head[..7], &later[..7]];
    commits.sort_unstable();
    for card in &cards_of(&root)[6..] {
        holds(
            card,
            &[
                "width=\"960.0\" height=\"424.0\" viewBox=\"0 0 960.0 424.0\"",
                &format!(">orbitaR at commits {}</text>", commits.join(", ")),
                "y=\"384.0\" font-size=\"13.0\" fill=",
                ">verification, separate from accuracy</text>",
            ],
        );
    }
}

#[test]
fn the_identical_tile_needs_each_quantity_bound_at_zero_or_no_verification_card_shows() {
    let mut checks = CHECKS;
    checks[1].1 = "term_difference_ha_max = 1e-12\nfermi_level_difference_ha_max = 0.0";
    let (root, _) = verified_with("verification-loose", &checks);
    assert!(cards_of(&root).iter().all(String::is_empty));
}

#[test]
fn the_scaling_card_skips_a_row_whose_series_lack_orbitar_and_takes_the_next_eligible_row() {
    let root = claim_cases("cards-no-orbitar-row", &cells(), Claims::Memory);
    let head = commit(&root, "head");
    assert!(collected(&root, &claim_record(&root, &head, &cells())).is_empty());
    let mut results: toml::Table = toml::from_str(&read(&root, "benchmarks/RESULTS.toml")).unwrap();
    let rows = results["case"].as_array_mut().unwrap();
    let ours = rows
        .iter()
        .position(|r| r["id"].as_str() == Some("5_e"))
        .unwrap();
    let early = rows
        .iter()
        .position(|r| r["id"].as_str() == Some("4_d"))
        .unwrap();
    let mut rivals_only = rows[ours].clone();
    let row = rivals_only.as_table_mut().unwrap();
    row.insert("number".into(), 4.into());
    row.insert("id".into(), "4_d".into());
    let series = row["claim"]["series"].as_array().unwrap().clone();
    let kept: Vec<toml::Value> = (series.into_iter())
        .filter(|s| s["code"].as_str() != Some("orbitar"))
        .collect();
    assert_eq!(kept.len(), 2);
    row["claim"]
        .as_table_mut()
        .unwrap()
        .insert("series".into(), kept.into());
    rows[early] = rivals_only;
    write(
        &root,
        "benchmarks/RESULTS.toml",
        &toml::to_string(&results).unwrap(),
    );
    assert_eq!(lever(&["results", "render"], &root), Vec::<String>::new());
    holds(
        &cards_of(&root)[4],
        &[
            ">faster than QE at 128 atoms</text>",
            ">N^1.85</text>",
            ">case 5 · orbitaR at commit ",
        ],
    );
}
