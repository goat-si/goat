use std::sync::LazyLock;

use chrono::NaiveDate;
use regex::Regex;

use super::text::nfc_lower;

/// Task state written into a bullet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Open,
    Done,
    Cancelled,
}

/// Visible bullet text of a task: `[ ] text (due YYYY-MM-DD)`, `[x] text (done YYYY-MM-DD)` or
/// `[-] text`. Any checkbox already in `text` is replaced.
pub fn format_task_text(text: &str, due: Option<&str>, status: TaskState, today: &str) -> String {
    let base = strip_task_markup(text);
    match status {
        TaskState::Open => match due {
            Some(d) if !base.contains(d) => format!("[ ] {base} (due {d})"),
            _ => format!("[ ] {base}"),
        },
        TaskState::Done => format!("[x] {base} (done {today})"),
        TaskState::Cancelled => format!("[-] {base}"),
    }
}

// discipline-allow: suppression-reason literal pattern; the taxonomy tests force it to compile
#[allow(
    clippy::expect_used,
    reason = "literal pattern; the taxonomy tests force it to compile"
)]
static TASK_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\s*\((?:due|done)\s+\d{4}-\d{2}-\d{2}\)\s*$").expect("valid task suffix regex")
});

/// Text of a task without its checkbox and `(due …)` / `(done …)` suffix.
pub fn strip_task_markup(text: &str) -> String {
    let t = text.trim();
    let t = ["[ ]", "[x]", "[X]", "[-]"]
        .iter()
        .find_map(|b| t.strip_prefix(b))
        .unwrap_or(t)
        .trim();
    TASK_SUFFIX.replace(t, "").trim().to_owned()
}

/// Due date and state of a task bullet (`[ ] … (due 2026-12-20)`), or `None` for a non-task line.
pub fn parse_task_bullet(text: &str) -> Option<(TaskState, Option<String>)> {
    let t = text.trim();
    let state = if t.starts_with("[ ]") {
        TaskState::Open
    } else if t.starts_with("[x]") || t.starts_with("[X]") {
        TaskState::Done
    } else if t.starts_with("[-]") {
        TaskState::Cancelled
    } else {
        return None;
    };
    let due = t
        .rfind("(due ")
        .and_then(|at| t.get(at + 5..at + 15))
        .filter(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok())
        .map(str::to_owned);
    Some((state, due))
}

/// Dedup key of a fact: lower-cased, task markup removed, punctuation and spacing collapsed.
pub fn fact_key(text: &str) -> String {
    let lower = nfc_lower(&strip_task_markup(text));
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_history_heading(line: &str) -> bool {
    line.trim()
        .strip_prefix("## ")
        .is_some_and(|h| h.trim().to_ascii_lowercase().starts_with("history"))
}

fn is_mem_comment(trimmed: &str) -> bool {
    trimmed.starts_with("<!-- mem:") && trimmed.ends_with("-->")
}

/// `(memory id, bullet text)` of the current (non-History) single-bullet `<!-- mem:<id> -->` block
/// whose [fact_key] equals `key`.
pub fn find_block_by_key(existing: &str, key: &str) -> Option<(String, String)> {
    if key.is_empty() {
        return None;
    }
    let lines: Vec<&str> = existing.lines().collect();
    let mut in_history = false;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t.starts_with("## ") {
            in_history = is_history_heading(t);
            continue;
        }
        if in_history {
            continue;
        }
        if !is_mem_comment(t) {
            continue;
        }
        let rest = &t["<!-- mem:".len()..];
        let id = rest
            .trim_end_matches("-->")
            .split_whitespace()
            .next()
            .unwrap_or("");
        let Some(bullet) = lines.get(i + 1).map(|l| l.trim()) else {
            continue;
        };
        let Some(body) = bullet.strip_prefix("- ") else {
            continue;
        };
        if !id.is_empty() && fact_key(body) == key {
            return Some((id.to_owned(), body.to_owned()));
        }
    }
    None
}

fn is_resolved_task_bullet(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("- [x]") || t.starts_with("- [X]") || t.starts_with("- [-]")
}

/// Moves resolved task items (`[x]`, `[-]`) and their `<!-- mem: -->` comment from above
/// `## History` to the top of `## History` (created when missing). Open items stay, overdue or
/// not. Returns the new text and how many items moved; a page with nothing to move is returned as is.
pub fn archive_resolved_tasks(content: &str) -> (String, usize) {
    let lines: Vec<&str> = content.lines().collect();
    let history_at = lines.iter().position(|l| is_history_heading(l));
    let head_end = history_at.unwrap_or(lines.len());
    let mut kept: Vec<&str> = Vec::new();
    let mut moved: Vec<&str> = Vec::new();
    let mut count = 0;
    let mut i = 0;
    while i < head_end {
        let line = lines[i];
        let t = line.trim();
        if is_mem_comment(t) && i + 1 < head_end && is_resolved_task_bullet(lines[i + 1]) {
            moved.push(line);
            moved.push(lines[i + 1]);
            count += 1;
            i += 2;
            continue;
        }
        if is_resolved_task_bullet(line) {
            moved.push(line);
            count += 1;
            i += 1;
            continue;
        }
        kept.push(line);
        i += 1;
    }
    if count == 0 {
        return (content.to_owned(), 0);
    }
    while kept.last().is_some_and(|l| l.trim().is_empty()) {
        kept.pop();
    }
    let mut out: Vec<String> = kept.iter().map(|l| (*l).to_owned()).collect();
    out.push(String::new());
    match history_at {
        Some(h) => {
            out.push(lines[h].to_owned());
            out.extend(moved.iter().map(|l| (*l).to_owned()));
            out.extend(lines[h + 1..].iter().map(|l| (*l).to_owned()));
        }
        None => {
            out.push("## History".to_owned());
            out.extend(moved.iter().map(|l| (*l).to_owned()));
        }
    }
    let mut text = out.join("\n");
    text.push('\n');
    (text, count)
}
