use super::{
    Outcome, Row,
    claim::{Claim, ORBITAR, Pair, Point, Series, Versus},
    escaped, log10, px, sha256,
};
use crate::harness::{acwf::HARTREE_EV, speed::BlockRecord};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    num::NonZeroUsize,
};

pub(super) const CARDS: [&str; 8] = [
    "assets/benchmarks/card-speed-light.svg",
    "assets/benchmarks/card-speed-dark.svg",
    "assets/benchmarks/card-memory-light.svg",
    "assets/benchmarks/card-memory-dark.svg",
    "assets/benchmarks/card-scaling-light.svg",
    "assets/benchmarks/card-scaling-dark.svg",
    "assets/benchmarks/card-verification-light.svg",
    "assets/benchmarks/card-verification-dark.svg",
];

const WIDTH: f64 = 960.0;
const PAD: f64 = 48.0;
const CAPTION_WIDTH: f64 = WIDTH - 2.0 * PAD;
const CAPTION_SIZE: f64 = 13.0;
const CAPTION_STEP: f64 = 20.0;

type Colour = [&'static str; 2];

struct Palette {
    surface: Colour,
    border: Colour,
    text: Colour,
    muted: Colour,
    grid: Colour,
    track: Colour,
    orbitar: Colour,
    qe: Colour,
    abinit: Colour,
}

const PALETTE: Palette = Palette {
    surface: ["#f6f4ef", "#101112"],
    border: ["#e3dfd5", "#2c2d2f"],
    text: ["#171817", "#f6f4ef"],
    muted: ["#6b6964", "#a6a39c"],
    grid: ["#e3dfd5", "#2c2d2f"],
    track: ["#ece8df", "#1c1d1f"],
    orbitar: ["#bf6038", "#eb965f"],
    qe: ["#2f7f78", "#5cbfb3"],
    abinit: ["#5b5f97", "#a0a5e3"],
};

fn colour(code: &str) -> Colour {
    match code {
        ORBITAR => PALETTE.orbitar,
        "qe" => PALETTE.qe,
        "abinit" => PALETTE.abinit,
        _ => PALETTE.muted,
    }
}

fn named(code: &str) -> String {
    match code {
        ORBITAR => "orbitaR".into(),
        rival => rival.to_uppercase(),
    }
}

pub(super) fn cards(
    rows: &[Row],
    records: &BTreeMap<String, String>,
) -> Vec<(&'static str, Option<String>)> {
    let drawn: [Option<Box<dyn Card + '_>>; 4] = [
        bars(rows, Metric::Speed, records).map(|c| Box::new(c) as Box<dyn Card>),
        bars(rows, Metric::Memory, records).map(|c| Box::new(c) as Box<dyn Card>),
        scaling(rows, records).map(|c| Box::new(c) as Box<dyn Card>),
        verification(rows).map(|c| Box::new(c) as Box<dyn Card>),
    ];
    let mut out = Vec::new();
    for (paths, card) in CARDS.chunks(2).zip(drawn) {
        for (theme, path) in paths.iter().enumerate() {
            out.push((*path, card.as_ref().map(|c| c.draw(theme))));
        }
    }
    out
}

trait Card {
    fn draw(&self, theme: usize) -> String;
}

fn lower_bound(x: f64) -> String {
    if x.is_infinite() {
        return "∞".into();
    }
    let text = format!("{x}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let digits: String = fraction
        .chars()
        .chain(std::iter::repeat('0'))
        .take(2)
        .collect();
    format!("{whole}.{digits}")
}

fn cells(n: usize) -> String {
    match n {
        1 => "1 cell".into(),
        n => format!("{n} cells"),
    }
}

fn seconds(v: f64) -> String {
    match v {
        v if v.is_infinite() => "lost run".into(),
        v if v < 10.0 => format!("{v:.2} s"),
        v if v < 600.0 => format!("{v:.1} s"),
        v if v < 36_000.0 => format!("{:.1} min", v / 60.0),
        v => format!("{:.1} h", v / 3600.0),
    }
}

fn bytes(v: f64) -> String {
    match v {
        v if v.is_infinite() => "lost run".into(),
        v if v < 1e9 => format!("{:.0} MB", v / 1e6),
        v => format!("{:.2} GB", v / 1e9),
    }
}

fn superscript(text: &str) -> String {
    (text.chars())
        .map(|c| match c {
            '-' => '⁻',
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            other => other,
        })
        .collect()
}

fn scientific(v: f64) -> String {
    let text = format!("{v:.1e}");
    match text.split_once('e') {
        Some((mantissa, "0")) => mantissa.to_owned(),
        Some((mantissa, exponent)) => format!("{mantissa} × 10{}", superscript(exponent)),
        None => text,
    }
}

fn stem(input: &str) -> &str {
    let name = input.rsplit('/').next().unwrap_or(input);
    name.strip_suffix(".toml").unwrap_or(name)
}

struct Svg {
    out: String,
    theme: usize,
}

impl Svg {
    fn new(height: f64, theme: usize) -> Svg {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\" font-family=\"system-ui, sans-serif\">",
            w = px(WIDTH),
            h = px(height)
        );
        let _ = writeln!(
            out,
            "<rect x=\"0.5\" y=\"0.5\" width=\"{}\" height=\"{}\" rx=\"16\" fill=\"{}\" stroke=\"{}\"/>",
            px(WIDTH - 1.0),
            px(height - 1.0),
            PALETTE.surface[theme],
            PALETTE.border[theme]
        );
        Svg { out, theme }
    }

    fn text(&mut self, x: f64, y: f64, size: f64, style: &str, fill: Colour, body: &str) {
        let _ = writeln!(
            self.out,
            "<text x=\"{}\" y=\"{}\" font-size=\"{}\"{style} fill=\"{}\">{}</text>",
            px(x),
            px(y),
            px(size),
            fill[self.theme],
            escaped(body)
        );
    }

    fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, rx: f64, fill: Colour) {
        let _ = writeln!(
            self.out,
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"{}\" fill=\"{}\"/>",
            px(x),
            px(y),
            px(w),
            px(h),
            px(rx),
            fill[self.theme]
        );
    }

    fn line(&mut self, from: (f64, f64), to: (f64, f64), stroke: Colour, width: f64) {
        let _ = writeln!(
            self.out,
            "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{}\" stroke-width=\"{}\"/>",
            px(from.0),
            px(from.1),
            px(to.0),
            px(to.1),
            stroke[self.theme],
            px(width)
        );
    }

    fn head(&mut self, tag: &str, title: &str, subtitle: &str) {
        self.text(
            PAD,
            56.0,
            13.0,
            " font-weight=\"700\" letter-spacing=\"1.5\"",
            PALETTE.orbitar,
            tag,
        );
        self.text(PAD, 94.0, 30.0, " font-weight=\"650\"", PALETTE.text, title);
        self.text(PAD, 122.0, 15.0, "", PALETTE.muted, subtitle);
    }

    fn heroes(&mut self, heroes: &[Hero]) {
        let width = (WIDTH - 2.0 * PAD) / heroes.len().max(3) as f64;
        for (i, h) in heroes.iter().enumerate() {
            let x = PAD + width * i as f64;
            self.text(
                x,
                200.0,
                52.0,
                " font-weight=\"700\"",
                PALETTE.orbitar,
                &h.big,
            );
            self.text(
                x,
                228.0,
                16.0,
                " font-weight=\"600\"",
                PALETTE.text,
                &h.line,
            );
            for (j, part) in h.note.split(" · ").enumerate() {
                self.text(x, 250.0 + 18.0 * j as f64, 13.0, "", PALETTE.muted, part);
            }
        }
    }

    fn caption(&mut self, y: f64, lines: &[&str]) {
        for (i, line) in lines.iter().enumerate() {
            self.text(
                PAD,
                y + CAPTION_STEP * i as f64,
                CAPTION_SIZE,
                "",
                PALETTE.muted,
                line,
            );
        }
    }

    fn end(mut self) -> String {
        self.out.push_str("</svg>\n");
        self.out
    }
}

struct Hero {
    big: String,
    line: String,
    note: String,
}

fn wrap_caption(mut line: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        line = line.trim_start();
        if line.is_empty() {
            return None;
        }
        let end = line
            .char_indices()
            .scan(0.0, |used, (i, c)| {
                *used += match c {
                    ' ' | '.' | ',' | ':' | ';' | '!' | '\'' | 'i' | 'l' | 'I' | 'j' | 't'
                    | 'f' | 'r' | '|' => 5.0,
                    'M' | 'W' | 'm' | 'w' | '%' | '@' => CAPTION_SIZE,
                    'A'..='Z' => 10.0,
                    '0'..='9' => 9.0,
                    ' '..='~' => 8.0,
                    _ => CAPTION_SIZE,
                };
                Some((i, c, *used))
            })
            .skip(1)
            .find(|(_, _, used)| *used > CAPTION_WIDTH)
            .map_or(line.len(), |(i, c, _)| {
                if c.is_whitespace() {
                    i
                } else {
                    line[..i].rfind(char::is_whitespace).unwrap_or(i)
                }
            });
        let (part, rest) = line.split_at(end);
        line = rest;
        Some(part.trim_end())
    })
}

#[derive(Deserialize)]
struct RecordedSpeed {
    speed: Vec<BlockRecord>,
}

fn recorded_speed(row: &Row, records: &BTreeMap<String, String>) -> Option<Vec<BlockRecord>> {
    let line = records.get(&row.id)?;
    if row.record_sha256.as_ref()? != &sha256(line) {
        return None;
    }
    let record: RecordedSpeed = serde_json::from_str(line).ok()?;
    Some(record.speed)
}

fn mev(ha: f64) -> String {
    let mev = ha * (HARTREE_EV * 1e3);
    format!("{mev:.9}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn convergence(speed: &[BlockRecord]) -> Option<String> {
    speed.iter().find_map(|block| {
        let atoms = NonZeroUsize::new(block.atoms)?;
        Some(mev(block.delta_ha / atoms.get() as f64))
    })
}

fn caption(
    row: &Row,
    claim: &Claim,
    memory: bool,
    speed: &[BlockRecord],
    delta: Option<&str>,
) -> Vec<String> {
    let mut threads: BTreeSet<u32> = (claim.versus.iter())
        .flat_map(|v| v.pairs.iter().map(|p| p.threads))
        .collect();
    if threads.is_empty() {
        threads = (speed.iter())
            .filter_map(|block| u32::try_from(block.threads.get()).ok())
            .collect();
    }
    let node = claim.cpu().unwrap_or("");
    let list: Vec<String> = threads.iter().map(u32::to_string).collect();
    let platform = if list.is_empty() {
        node.to_owned()
    } else {
        format!("{} threads on {node}", list.join(", "))
    };
    let commit = row.commit.as_deref().map_or("", |c| &c[..7]);
    let mut lines = vec![
        format!("{platform} · one node"),
        format!("case {} · orbitaR at commit {commit}", row.number),
    ];
    if let Some(delta) = delta {
        let timing = format!("δ = {delta} meV/atom from converged energy");
        let targets = speed.iter().find_map(|block| {
            let accuracy = block.accuracy.as_ref()?;
            let energy = accuracy["target_energy_difference_ha_per_atom"].as_f64()?;
            let pressure = accuracy["target_pressure_gpa"].as_f64()?;
            Some((mev(energy), pressure))
        });
        lines.push(match targets {
            Some((energy, pressure)) => format!(
                "{timing} · accuracy targets of {energy} meV/atom on E(V₁)−E(V₂), {pressure} GPa on pressure"
            ),
            None => timing,
        });
    }
    let mut builds = Vec::new();
    for v in &claim.versus {
        if let Ok((version, build)) = claim.package(&v.rival) {
            builds.push(format!("{} {version} ({build})", named(&v.rival)));
        }
    }
    if !builds.is_empty() {
        lines.push(builds.join(" · "));
    }
    lines.extend(omitted(claim, memory));
    lines
}

fn omitted(claim: &Claim, memory: bool) -> Vec<String> {
    let mut skips = BTreeMap::<_, Vec<_>>::new();
    for s in &claim.skip {
        skips
            .entry((&s.input, s.atoms, s.kind.name(), &s.reason))
            .or_default()
            .push(named(&s.code));
    }
    let mut lines: Vec<String> = skips
        .into_iter()
        .map(|((input, atoms, kind, reason), codes)| {
            format!(
                "not timed: {} {} ({atoms} atoms), {kind}: {reason}",
                codes.join(", "),
                stem(input)
            )
        })
        .collect();
    if memory {
        for v in &claim.versus {
            for p in v.pairs.iter().filter(|p| !p.in_r) {
                lines.push(format!(
                    "not in R against {}: {}, too short to sample peak Pss",
                    named(&v.rival),
                    stem(&p.input)
                ));
            }
        }
    }
    lines
}

fn declared(claim: &Claim) -> BTreeSet<&str> {
    (claim.versus.iter())
        .flat_map(|v| v.pairs.iter().map(|p| p.input.as_str()))
        .chain(claim.skip.iter().map(|s| s.input.as_str()))
        .collect()
}

#[derive(Clone, Copy)]
enum Metric {
    Speed,
    Memory,
}

struct Bars {
    metric: Metric,
    caption: Vec<String>,
    input: String,
    heroes: Vec<Hero>,
    bars: Vec<(String, Colour, f64)>,
}

fn pair<'a>(v: &'a Versus, input: &str) -> Option<&'a Pair> {
    v.pairs.iter().find(|p| p.input == input)
}

fn bars(rows: &[Row], metric: Metric, records: &BTreeMap<String, String>) -> Option<Bars> {
    let (row, claim) = (rows.iter()).find_map(|r| Some((r, r.claim.as_ref()?)))?;
    let first = claim.versus.first()?;
    let read = |p: &Pair| match metric {
        Metric::Speed => true,
        Metric::Memory => p.in_r,
    };
    let mean = |v: &Versus| match metric {
        Metric::Speed => v.g,
        Metric::Memory => v.r,
    };
    let values = |p: &Pair| match metric {
        Metric::Speed => [p.t_delta_s_orbitar, p.t_delta_s_rival],
        Metric::Memory => [p.peak_pss_bytes_orbitar, p.peak_pss_bytes_rival],
    };
    let shared: BTreeSet<&str> = (first.pairs.iter())
        .filter(|p| read(p))
        .map(|p| p.input.as_str())
        .filter(|input| (claim.versus.iter()).all(|v| pair(v, input).is_some_and(read)))
        .collect();
    let distance = |input: &str| -> f64 {
        (claim.versus.iter())
            .map(|v| {
                let [ours, theirs] = values(pair(v, input)?);
                Some((log10(theirs / ours) - log10(mean(v))).abs())
            })
            .map(|d| d.filter(|d| d.is_finite()).unwrap_or(f64::INFINITY))
            .sum()
    };
    let input = *shared
        .iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
    let mut bars = vec![(
        "orbitaR".to_owned(),
        PALETTE.orbitar,
        values(pair(first, input)?)[0],
    )];
    let all = declared(claim).len();
    let speed = recorded_speed(row, records).unwrap_or_default();
    let delta = convergence(&speed);
    let time = delta.as_ref().map_or_else(
        || "time to δ".to_owned(),
        |d| format!("time to {d} meV/atom"),
    );
    let mut heroes = Vec::new();
    for v in &claim.versus {
        let label = match claim.package(&v.rival) {
            Ok((version, _)) => format!("{} {version}", named(&v.rival)),
            Err(_) => named(&v.rival),
        };
        bars.push((label, colour(&v.rival), values(pair(v, input)?)[1]));
        let n = v.pairs.iter().filter(|p| read(p)).count();
        let over = format!("geometric mean over {n} of {}", cells(all));
        heroes.push(match metric {
            Metric::Speed => Hero {
                big: format!("≥ {}×", lower_bound(v.g_ci[0])),
                line: time.clone(),
                note: format!(
                    "faster than {} · 95% CI lower bound (rounded down) · {over}",
                    named(&v.rival)
                ),
            },
            Metric::Memory => Hero {
                big: format!("{}×", lower_bound(v.r)),
                line: format!("less peak memory than {}", named(&v.rival)),
                note: format!(
                    "geometric mean R (rounded down) · over {n} of {} in case {}",
                    cells(all),
                    row.number
                ),
            },
        });
    }
    Some(Bars {
        metric,
        caption: caption(
            row,
            claim,
            matches!(metric, Metric::Memory),
            &speed,
            delta.as_deref(),
        ),
        input: stem(input).to_owned(),
        heroes,
        bars,
    })
}

impl Card for Bars {
    fn draw(&self, theme: usize) -> String {
        const ROW: f64 = 56.0;
        const BAR: f64 = 38.0;
        const TOP: f64 = 358.0;
        const LEFT: f64 = 240.0;
        const LENGTH: f64 = 540.0;
        let lines: Vec<&str> = self.caption.iter().flat_map(|s| wrap_caption(s)).collect();
        let bottom = TOP + ROW * self.bars.len() as f64;
        let height = bottom + 36.0 + CAPTION_STEP * lines.len() as f64;
        let mut svg = Svg::new(height, theme);
        let unit: fn(f64) -> String = match self.metric {
            Metric::Speed => seconds,
            Metric::Memory => bytes,
        };
        let (tag, title, subtitle, mean) = match self.metric {
            Metric::Speed => (
                "SPEED",
                "Time to the same accuracy",
                "T(δ): time until each code’s energy stays within δ of its converged value · median of timed runs",
                "G",
            ),
            Metric::Memory => (
                "MEMORY",
                "Peak memory at the same accuracy",
                "peak Pss: the median of timed runs · lower is better",
                "R",
            ),
        };
        svg.head(tag, title, subtitle);
        svg.heroes(&self.heroes);
        svg.text(
            PAD,
            TOP - 36.0,
            14.0,
            " font-weight=\"600\"",
            PALETTE.muted,
            &format!("one representative cell: {}", self.input),
        );
        svg.text(
            PAD,
            TOP - 16.0,
            12.0,
            "",
            PALETTE.muted,
            &format!(
                "of the cells that every rival ran, the one of least summed |log ratio − log {mean}| over the rivals; ties go to the first by name"
            ),
        );
        let top = (self.bars.iter())
            .map(|b| b.2)
            .filter(|v| v.is_finite())
            .fold(0.0, f64::max);
        for (i, (label, fill, value)) in self.bars.iter().enumerate() {
            let y = TOP + ROW * i as f64;
            let length = match value.is_finite() && top > 0.0 {
                true => value / top * LENGTH,
                false => LENGTH,
            };
            svg.text(
                LEFT - 16.0,
                y + BAR / 2.0 + 6.0,
                17.0,
                " font-weight=\"600\" text-anchor=\"end\"",
                PALETTE.text,
                label,
            );
            svg.rect(LEFT, y, LENGTH, BAR, 6.0, PALETTE.track);
            svg.rect(LEFT, y, length, BAR, 6.0, *fill);
            svg.text(
                LEFT + length + 12.0,
                y + BAR / 2.0 + 6.0,
                17.0,
                " font-weight=\"600\"",
                PALETTE.text,
                &unit(*value),
            );
        }
        svg.caption(bottom + 24.0, &lines);
        svg.end()
    }
}

struct Scaling<'a> {
    claim: &'a Claim,
    heroes: Vec<Hero>,
    caption: Vec<String>,
}

fn measured(s: &Series) -> impl Iterator<Item = (&Point, f64)> {
    s.points.iter().filter_map(|p| Some((p, p.t_delta_s?)))
}

fn at<'a>(s: &'a Series, input: &str) -> Option<&'a Point> {
    s.points.iter().find(|p| p.input == input)
}

fn domain(s: &Series) -> String {
    match (measured(s).next(), measured(s).last()) {
        (Some((a, _)), Some((b, _))) => format!("{}–{} atoms", a.atoms, b.atoms),
        _ => "no point".into(),
    }
}

fn scaling<'a>(rows: &'a [Row], records: &BTreeMap<String, String>) -> Option<Scaling<'a>> {
    let (row, claim, ours) = (rows.iter()).find_map(|r| {
        let claim = r.claim.as_ref()?;
        let ours = claim.series.iter().find(|s| s.code == ORBITAR)?;
        (claim.series.len() > 1).then_some((r, claim, ours))
    })?;
    let sizes: BTreeSet<u32> = (claim.series.iter())
        .flat_map(|s| measured(s).map(|(p, _)| p.atoms))
        .collect();
    if sizes.len() < 2 {
        return None;
    }
    let mut cells: Vec<(u32, &str)> = (ours.points.iter())
        .map(|p| (p.atoms, p.input.as_str()))
        .collect();
    cells.sort_unstable();
    let largest = cells.last().map_or(0, |c| c.0);
    let at_largest: Vec<&str> = (cells.iter())
        .filter(|c| c.0 == largest)
        .map(|c| c.1)
        .collect();
    let speed = recorded_speed(row, records).unwrap_or_default();
    let range = |input: &str, code: &str| {
        let block = speed
            .iter()
            .find(|b| b.input == input && b.code.to_string() == code)?;
        let mut range = block.timing.as_ref()?.range_t_delta_s;
        if code == ORBITAR && !block.losses.is_empty() {
            range[1] = f64::INFINITY;
        }
        Some(range)
    };
    let mut heroes = Vec::new();
    let mut alphas = Vec::new();
    for s in claim.series.iter().filter(|s| s.code != ORBITAR) {
        let name = named(&s.code);
        alphas.push(format!(
            "{name} α {} over {}",
            exponent(s.t_delta_exponent).unwrap_or_else(|| "none".into()),
            domain(s)
        ));
        let [input] = at_largest[..] else {
            heroes.push(Hero {
                big: "none".into(),
                line: format!("no {name} ratio at {largest} atoms"),
                note: format!("{} cells share the largest size", at_largest.len()),
            });
            continue;
        };
        let time = |series: &Series| at(series, input).and_then(|p| p.t_delta_s);
        let (Some(theirs), Some(mine)) = (time(s), time(ours)) else {
            continue;
        };
        let ratio = theirs / mine;
        let ranges = range(input, ORBITAR).zip(range(input, &s.code));
        let (line, qualifier) = match ranges {
            Some(([_, our_max], [their_min, _])) if our_max < their_min => {
                (format!("faster than {name} at {largest} atoms"), "")
            }
            Some(([our_min, our_max], [their_min, their_max]))
                if our_min <= their_max && their_min <= our_max =>
            {
                (
                    format!("level with {name} at {largest} atoms"),
                    "(ranges overlap) · ",
                )
            }
            _ => (format!("{name} time ÷ orbitaR time at {largest} atoms"), ""),
        };
        heroes.push(Hero {
            big: format!("{}×", lower_bound(ratio)),
            line,
            note: format!(
                "{qualifier}ratio (rounded down) · from median T(δ) of {}",
                stem(input)
            ),
        });
    }
    heroes.push(Hero {
        big: exponent(ours.t_delta_exponent).map_or_else(|| "none".into(), |a| format!("N^{a}")),
        line: "orbitaR time scaling".into(),
        note: std::iter::once(format!("least squares over {}", domain(ours)))
            .chain(alphas)
            .collect::<Vec<_>>()
            .join(" · "),
    });
    let delta = convergence(&speed);
    Some(Scaling {
        claim,
        heroes,
        caption: caption(row, claim, false, &speed, delta.as_deref()),
    })
}

fn exponent(alpha: f64) -> Option<String> {
    alpha.is_finite().then(|| format!("{alpha:.2}"))
}

fn decade(k: f64) -> String {
    match k {
        k if k >= 0.0 => format!("1{} s", "0".repeat(k as usize)),
        k => format!("0.{}1 s", "0".repeat((-k - 1.0) as usize)),
    }
}

impl Card for Scaling<'_> {
    fn draw(&self, theme: usize) -> String {
        const TOP: f64 = 350.0;
        const PLOT: f64 = 300.0;
        const LEFT: f64 = PAD + 72.0;
        const RIGHT: f64 = WIDTH - PAD - 96.0;
        const LABEL_HEIGHT: f64 = 20.0;
        let lines: Vec<&str> = self.caption.iter().flat_map(|s| wrap_caption(s)).collect();
        let bottom = TOP + PLOT;
        let height = bottom + 84.0 + CAPTION_STEP * lines.len() as f64;
        let mut svg = Svg::new(height, theme);
        svg.head(
            "SCALABILITY",
            "Time as cells grow",
            "median T(δ) per cell size · log–log axes · lower is better",
        );
        svg.heroes(&self.heroes);
        let points = || self.claim.series.iter().flat_map(measured);
        let sizes: BTreeSet<u32> = points().map(|(p, _)| p.atoms).collect();
        let (first, last) = (*sizes.first().unwrap_or(&1), *sizes.last().unwrap_or(&1));
        let (lo, hi) = (log10(f64::from(first)), log10(f64::from(last)));
        let times: Vec<f64> = points().map(|(_, t)| log10(t)).collect();
        let low = times.iter().copied().fold(f64::INFINITY, f64::min).floor();
        let high = times
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max)
            .ceil();
        let high = if high > low { high } else { low + 1.0 };
        let x = |atoms: u32| LEFT + (log10(f64::from(atoms)) - lo) / (hi - lo) * (RIGHT - LEFT);
        let y = |t: f64| bottom - (log10(t) - low) / (high - low) * PLOT;
        let mut k = low;
        while k <= high {
            let at = bottom - (k - low) / (high - low) * PLOT;
            svg.line((LEFT, at), (RIGHT, at), PALETTE.grid, 1.0);
            svg.text(
                LEFT - 12.0,
                at + 5.0,
                13.0,
                " text-anchor=\"end\"",
                PALETTE.muted,
                &decade(k),
            );
            k += 1.0;
        }
        for &atoms in &sizes {
            let at = x(atoms);
            svg.line((at, TOP), (at, bottom), PALETTE.grid, 1.0);
            svg.text(
                at,
                bottom + 22.0,
                13.0,
                " text-anchor=\"middle\"",
                PALETTE.muted,
                &atoms.to_string(),
            );
        }
        svg.text(
            (LEFT + RIGHT) / 2.0,
            bottom + 44.0,
            13.0,
            " text-anchor=\"middle\"",
            PALETTE.muted,
            "atoms per cell",
        );
        let mut endpoints: Vec<_> = self
            .claim
            .series
            .iter()
            .map(|s| {
                let (p, t) = measured(s).last()?;
                let point_y = y(t);
                Some((p.atoms, point_y, point_y))
            })
            .collect();
        let mut right_labels: Vec<_> = endpoints
            .iter_mut()
            .flatten()
            .filter_map(|(atoms, _, label_y)| (*atoms == last).then_some(label_y))
            .collect();
        right_labels.sort_by(|a, b| a.total_cmp(b));
        let mut min_y = TOP;
        let mut max_y = bottom - LABEL_HEIGHT * right_labels.len().saturating_sub(1) as f64;
        for label_y in right_labels {
            *label_y = label_y.max(min_y).min(max_y);
            min_y = *label_y + LABEL_HEIGHT;
            max_y += LABEL_HEIGHT;
        }
        for (s, endpoint) in self.claim.series.iter().zip(endpoints) {
            let fill = colour(&s.code);
            let path: Vec<String> = measured(s)
                .map(|(p, t)| format!("{},{}", px(x(p.atoms)), px(y(t))))
                .collect();
            let _ = writeln!(
                svg.out,
                "<polyline points=\"{}\" fill=\"none\" stroke=\"{}\" stroke-width=\"3\" stroke-linejoin=\"round\"/>",
                path.join(" "),
                fill[theme]
            );
            for (p, t) in measured(s) {
                let _ = writeln!(
                    svg.out,
                    "<circle cx=\"{}\" cy=\"{}\" r=\"5\" fill=\"{}\"/>",
                    px(x(p.atoms)),
                    px(y(t)),
                    fill[theme]
                );
            }
            if let Some((atoms, point_y, label_y)) = endpoint {
                let point_x = x(atoms);
                if label_y != point_y {
                    svg.line(
                        (point_x + 5.0, point_y),
                        (point_x + 10.0, label_y),
                        fill,
                        1.0,
                    );
                }
                svg.text(
                    point_x + 12.0,
                    label_y + 5.0,
                    15.0,
                    " font-weight=\"600\"",
                    fill,
                    &named(&s.code),
                );
            }
        }
        svg.caption(bottom + 72.0, &lines);
        svg.end()
    }
}

enum Tile {
    Measured {
        case: u32,
        metric: &'static str,
        label: [&'static str; 2],
    },
    Derivatives {
        cases: &'static [u32],
        metrics: [&'static str; 2],
        label: [&'static str; 2],
    },
    Identical {
        case: u32,
    },
}

const TILES: [Tile; 4] = [
    Tile::Measured {
        case: 6,
        metric: "free_energy_error_ha",
        label: ["free energy vs ABINIT", "PBE, same datasets"],
    },
    Tile::Measured {
        case: 20,
        metric: "free_energy_error_ha",
        label: ["free energy vs ABINIT", "r2SCAN, same datasets"],
    },
    Tile::Derivatives {
        cases: &[13, 15, 22],
        metrics: ["_force_difference_ha_bohr", "_stress_difference_ha_bohr3"],
        label: ["forces and stress vs", "finite differences of F"],
    },
    Tile::Identical { case: 9 },
];

struct Drawn {
    big: String,
    label: [String; 2],
    note: String,
}

struct Verification {
    tiles: Vec<Drawn>,
    commits: Vec<String>,
}

fn verification(rows: &[Row]) -> Option<Verification> {
    let passed = |case: u32| (rows.iter()).find(|r| r.number == case && r.outcome == Outcome::Pass);
    let mut commits = BTreeSet::new();
    let mut tiles = Vec::new();
    for tile in &TILES {
        let drawn = match tile {
            Tile::Measured {
                case,
                metric,
                label,
            } => {
                let row = passed(*case)?;
                commits.extend(row.commit.clone());
                let m = row.metrics.iter().find(|m| m.name == *metric)?;
                Drawn {
                    big: format!("{} {}", scientific(m.measured), row.unit),
                    label: label.map(str::to_owned),
                    note: format!("case {case} · bound {}", scientific(m.limit)),
                }
            }
            Tile::Derivatives {
                cases,
                metrics,
                label,
            } => {
                let mut worst = None::<f64>;
                for case in *cases {
                    let row = passed(*case)?;
                    commits.extend(row.commit.clone());
                    for m in (row.metrics.iter())
                        .filter(|m| metrics.iter().any(|suffix| m.name.ends_with(suffix)))
                    {
                        worst = Some(worst.map_or(m.ratio, |w| w.max(m.ratio)));
                    }
                }
                let numbers: Vec<String> = cases.iter().map(u32::to_string).collect();
                Drawn {
                    big: "dF/dx ✓".into(),
                    label: label.map(str::to_owned),
                    note: format!(
                        "cases {} · worst ≤ {:.0}% of its bound",
                        numbers.join(", "),
                        (worst? * 100.0).ceil()
                    ),
                }
            }
            Tile::Identical { case } => {
                let row = passed(*case)?;
                commits.extend(row.commit.clone());
                let zero = |v: f64| v.to_bits() == 0.0_f64.to_bits();
                if !row
                    .metrics
                    .iter()
                    .all(|m| zero(m.measured) && zero(m.limit))
                {
                    return None;
                }
                Drawn {
                    big: "All zero".into(),
                    label: [
                        format!("{} measured differences", row.metrics.len()),
                        row.what.clone(),
                    ],
                    note: format!("case {case}"),
                }
            }
        };
        tiles.push(drawn);
    }
    let commits = commits.iter().map(|c| c[..7].to_owned()).collect();
    Some(Verification { tiles, commits })
}

impl Card for Verification {
    fn draw(&self, theme: usize) -> String {
        const TOP: f64 = 152.0;
        const TILE: f64 = 168.0;
        const GAP: f64 = 16.0;
        let caption = match self.commits.as_slice() {
            [commit] => {
                format!("orbitaR at commit {commit} · verification, separate from accuracy")
            }
            commits => format!(
                "orbitaR at commits {}\nverification, separate from accuracy",
                commits.join(", ")
            ),
        };
        let lines: Vec<&str> = caption.lines().flat_map(wrap_caption).collect();
        let height = TOP + TILE + 64.0 + CAPTION_STEP * lines.len() as f64;
        let mut svg = Svg::new(height, theme);
        svg.head(
            "VERIFICATION",
            "The engine computes what it claims",
            "each number from an active case's record, against the case's own bound",
        );
        let width =
            (WIDTH - 2.0 * PAD - GAP * (self.tiles.len() as f64 - 1.0)) / self.tiles.len() as f64;
        for (i, tile) in self.tiles.iter().enumerate() {
            let x = PAD + (width + GAP) * i as f64;
            let _ = writeln!(
                svg.out,
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"12\" fill=\"none\" stroke=\"{}\"/>",
                px(x),
                px(TOP),
                px(width),
                px(TILE),
                PALETTE.border[theme]
            );
            let x = x + 16.0;
            svg.text(
                x,
                TOP + 46.0,
                24.0,
                " font-weight=\"700\"",
                PALETTE.orbitar,
                &tile.big,
            );
            svg.text(x, TOP + 80.0, 14.0, "", PALETTE.text, &tile.label[0]);
            svg.text(x, TOP + 99.0, 14.0, "", PALETTE.text, &tile.label[1]);
            for (j, part) in tile.note.split(" · ").enumerate() {
                svg.text(
                    x,
                    TOP + 128.0 + 16.0 * j as f64,
                    12.0,
                    "",
                    PALETTE.muted,
                    part,
                );
            }
        }
        svg.caption(TOP + TILE + 44.0, &lines);
        svg.end()
    }
}
