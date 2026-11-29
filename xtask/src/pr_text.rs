use crate::{Findings, commits};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Parser, Tag, TagEnd};
use std::path::Path;

const MARKS: [&str; 5] = [
    "🤖",
    "claude.com/claude-code",
    "Claude Code",
    "chatgpt.com/codex",
    "openai.com/codex",
];
const TOOLS: [&str; 6] = ["Claude", "Codex", "ChatGPT", "OpenAI", "GPT", "AI"];
const GENERATED: [&str; 2] = ["Generated ", "generated "];
const CO_AUTHOR: &str = "co-authored-by:";
const MAX_PROSE_LINES: usize = 30;
const MAX_KEY_LINES: usize = 5;
const MAX_CODE_LINES: usize = 12;
const SUMMARY: &str = "## Summary";
const KEY_CHANGE: &str = "## Key change";
const TESTING: &str = "## Testing";
const REVIEWERS: &str = "## Notes for reviewers";
const REVIEWS: &str = "Reviews:";

fn generated(rest: &str) -> bool {
    let Some(rest) = GENERATED.iter().find_map(|g| rest.strip_prefix(g)) else {
        return false;
    };
    let Some(rest) = ["with ", "by "].iter().find_map(|w| rest.strip_prefix(w)) else {
        return false;
    };
    let rest = rest.strip_prefix('[').unwrap_or(rest);
    TOOLS.iter().any(|tool| rest.starts_with(tool))
}

fn co_author(rest: &str) -> bool {
    (rest.get(..CO_AUTHOR.len())).is_some_and(|w| w.eq_ignore_ascii_case(CO_AUTHOR))
}

fn generated_by(line: &str) -> Option<&'static str> {
    if let Some(mark) = MARKS.iter().find(|m| line.contains(*m)) {
        return Some(mark);
    }
    (line.char_indices().map(|(i, _)| &line[i..])).find_map(|rest| {
        if generated(rest) {
            Some("Generated with|by <tool>")
        } else if co_author(rest) {
            Some("a co-author trailer")
        } else {
            None
        }
    })
}

fn lines(what: &str, text: &str) -> Findings {
    (text.lines().enumerate())
        .filter_map(|(k, line)| {
            generated_by(line).map(|form| {
                format!(
                    "pr-text: {what}:{}: `{}` holds a generated-by line ({form}); drop it",
                    k + 1,
                    line.trim()
                )
            })
        })
        .collect()
}

#[derive(Clone, Copy)]
enum MarkdownLine {
    Prose,
    Heading,
    Item(usize),
    Code,
    CodeBlock { kind: CodeKind, content_end: usize },
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum CodeKind {
    Indented,
    Fence,
    Diff,
    Picture,
}

fn markdown(text: &str) -> (Vec<MarkdownLine>, String) {
    let starts: Vec<_> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(at, _)| at + 1))
        .collect();
    let line_at = |at| starts.partition_point(|&start| start <= at) - 1;
    let lines_before = |at| starts.partition_point(|&start| start < at);
    let mut kinds = vec![MarkdownLine::Prose; starts.len()];
    let mut visible = String::with_capacity(text.len());
    let mut copied = 0;
    let mut nesting = 0;
    let mut events = Parser::new(text).into_offset_iter();
    while let Some((event, span)) = events.next() {
        let index = line_at(span.start);
        match event {
            Event::Start(Tag::Heading {
                level: HeadingLevel::H1 | HeadingLevel::H2,
                ..
            }) if nesting == 0 => {
                kinds[index] = MarkdownLine::Heading;
            }
            Event::Start(Tag::BlockQuote(_)) => nesting += 1,
            Event::Start(Tag::Item) => {
                nesting += 1;
                kinds[index] = MarkdownLine::Item(lines_before(span.end));
            }
            Event::End(TagEnd::BlockQuote(_) | TagEnd::Item) => nesting -= 1,
            Event::Start(Tag::CodeBlock(kind)) => {
                kinds[index..lines_before(span.end)].fill(MarkdownLine::Code);
                let kind = match kind {
                    CodeBlockKind::Indented => CodeKind::Indented,
                    CodeBlockKind::Fenced(info) => match info.split_whitespace().next() {
                        Some("diff") => CodeKind::Diff,
                        Some("text" | "mermaid") => CodeKind::Picture,
                        _ => CodeKind::Fence,
                    },
                };
                let content_end = events
                    .by_ref()
                    .take_while(|(event, _)| *event != Event::End(TagEnd::CodeBlock))
                    .map(|(_, payload)| payload.end)
                    .max()
                    .unwrap_or(span.start);
                kinds[index] = MarkdownLine::CodeBlock {
                    kind,
                    content_end: lines_before(content_end),
                };
            }
            Event::Start(Tag::HtmlBlock) | Event::InlineHtml(_) => {
                let mut start = span.start;
                for part in text[span].split_inclusive("-->") {
                    if !part.trim_start().starts_with("<!--") {
                        break;
                    }
                    visible.push_str(&text[copied..start]);
                    visible.extend(part.chars().filter(|&ch| ch == '\n'));
                    start += part.len();
                    copied = start;
                }
            }
            _ => {}
        }
    }
    visible.push_str(&text[copied..]);
    (kinds, visible)
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Section {
    Summary,
    KeyChange,
    Testing,
    Reviewers,
}

fn bullet(line: &str) -> Option<&str> {
    let text = line.strip_prefix(['-', '*', '+'])?;
    text.starts_with([' ', '\t']).then(|| text.trim_start())
}

fn recorded_verdict(review: &str) -> bool {
    let lower = review.to_ascii_lowercase();
    !lower.contains("no verdict")
        && !lower.contains("pending")
        && review
            .split(|ch: char| !ch.is_alphanumeric() && !matches!(ch, '-' | '_'))
            .any(|word| matches!(word, "PASS" | "captain-reviewed" | "captain-checked"))
}

fn body_format(text: &str) -> Findings {
    let (kinds, visible) = markdown(text);
    let visible: Vec<_> = visible.lines().collect();
    let mut findings = Vec::new();
    let mut headings = [(TESTING, false), (REVIEWERS, false)];
    let mut bullets = [("Thresholds changed:", false), (REVIEWS, false)];
    let mut first = true;
    let mut section = None;
    let mut last_section = Section::Summary;
    let mut prose_lines = 0;
    let mut picture_seen = false;
    for (index, (raw, kind)) in visible.iter().zip(kinds).enumerate() {
        let number = index + 1;
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if first && (!matches!(kind, MarkdownLine::Heading) || line != SUMMARY) {
            findings.push(format!(
                "pr-text: PR body:{number}: first non-empty line must be {SUMMARY}"
            ));
        }
        first = false;
        match kind {
            MarkdownLine::Code => continue,
            MarkdownLine::CodeBlock { kind, content_end } => {
                let (limit, prefix, name) = match (section, kind) {
                    (Some(Section::Testing), _) => (MAX_CODE_LINES, "", "Testing code block"),
                    (Some(Section::KeyChange), CodeKind::Diff) => {
                        (MAX_KEY_LINES, "Key change: ", "diff block")
                    }
                    (Some(Section::Summary), CodeKind::Fence | CodeKind::Diff)
                    | (_, CodeKind::Picture) => {
                        if picture_seen {
                            findings
                                .push(format!("pr-text: PR body:{number}: more than one picture"));
                        }
                        picture_seen = true;
                        if !matches!(section, Some(Section::Summary | Section::KeyChange)) {
                            findings.push(format!(
                                "pr-text: PR body:{number}: a picture must be under {SUMMARY} or {KEY_CHANGE}"
                            ));
                        }
                        (MAX_CODE_LINES, "", "picture")
                    }
                    _ => continue,
                };
                let excess = number + limit + usize::from(kind != CodeKind::Indented);
                if excess <= content_end {
                    findings.push(format!(
                        "pr-text: PR body:{excess}: {prefix}more than {limit} lines in the {name}"
                    ));
                }
                continue;
            }
            MarkdownLine::Heading => {
                section = match line {
                    SUMMARY => Some(Section::Summary),
                    KEY_CHANGE => Some(Section::KeyChange),
                    TESTING => Some(Section::Testing),
                    REVIEWERS => Some(Section::Reviewers),
                    _ => None,
                };
                if let Some(current) = section {
                    if current < last_section {
                        findings.push(format!(
                            "pr-text: PR body:{number}: {line} is out of template order"
                        ));
                    } else {
                        last_section = current;
                    }
                }
                for (heading, found) in &mut headings {
                    *found |= line == *heading;
                }
            }
            MarkdownLine::Item(end) if section == Some(Section::Reviewers) => {
                if let Some(text) = bullet(line) {
                    for (label, found) in &mut bullets {
                        *found |= text.starts_with(*label);
                    }
                    if let Some(review) = text.strip_prefix(REVIEWS) {
                        let review = std::iter::once(review)
                            .chain(visible.iter().copied().take(end).skip(number))
                            .flat_map(str::split_whitespace)
                            .collect::<Vec<_>>()
                            .join(" ");
                        if !recorded_verdict(&review) {
                            findings.push(format!(
                                "pr-text: PR body:{number}: {REVIEWS} needs PASS, captain-reviewed, or captain-checked, with neither No verdict nor PENDING"
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
        prose_lines += 1;
        if prose_lines == MAX_PROSE_LINES + 1 {
            findings.push(format!(
                "pr-text: PR body:{number}: more than {MAX_PROSE_LINES} non-empty lines outside code blocks"
            ));
        }
    }
    if first {
        findings.push(format!(
            "pr-text: PR body: missing {SUMMARY} as the first non-empty line"
        ));
    }
    for (heading, found) in headings {
        if !found {
            findings.push(format!("pr-text: PR body: missing {heading} heading"));
        }
    }
    for (label, found) in bullets {
        if !found {
            findings.push(format!(
                "pr-text: PR body: missing {label} bullet under {REVIEWERS}"
            ));
        }
    }
    findings
}

pub(crate) fn check(root: &Path, body: Option<&Path>, base: &str, head: &str) -> Findings {
    let mut findings = Vec::new();
    if let Some(file) = body {
        match std::fs::read_to_string(root.join(file)) {
            Ok(text) => {
                findings.extend(lines("PR body", &text));
                findings.extend(body_format(&text));
            }
            Err(e) => findings.push(format!("pr-text: {}: {e}", file.display())),
        }
    }
    let range = format!("{base}..{head}");
    match commits(root, &range) {
        Ok(commits) => {
            for commit in commits {
                let (_, message) = commit.headers_and_message();
                findings.extend(lines(&format!("commit {}", commit.short), message));
            }
        }
        Err(e) => findings.push(format!("pr-text: git log {range}: {e}")),
    }
    findings
}
