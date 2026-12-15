//! Human-readable labels for memory files (MEM-V25-P1): a title, a short subtitle and a one-line
//! summary derived from a file's own content, so the Settings tree can show names instead of
//! `projects/<uuid>.md`. The path stays the file's identity; labels are display-only and never
//! written back on read. The host overlays project names, thread titles and bot names it knows.

use crate::io::parse_frontmatter;
use crate::parts::{FamilyMember, parse_member_path};
use crate::paths::episodic_date_from_path;
use crate::search::is_boilerplate_heading;

/// Longest title kept, in characters.
pub const LABEL_TITLE_MAX_CHARS: usize = 120;
/// Longest summary kept, in characters.
pub const LABEL_SUMMARY_MAX_CHARS: usize = 160;

/// Display labels for one memory file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileLabels {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub summary: Option<String>,
}

/// Derives labels from `content` of the file at logical `path`.
///
/// Title: frontmatter `title:` or `name:` unless it only repeats the file name (dream writes
/// `title: <file stem>`), else the first `# ` heading that is not generated boilerplate.
/// Subtitle: the stored project name or the date of an episodic file. Summary: the first fact line of the body, without
/// bullet markers, metadata comments or episodic timestamps.
pub fn derive_file_labels(path: &str, content: &str) -> FileLabels {
    let fm = parse_frontmatter(content);
    let stem = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(".md");
    let member = parse_member_path(path).filter(|m| m.dir == "projects");
    let fm_title = ["title", "name"]
        .iter()
        .filter_map(|k| fm.fields.get(*k))
        .map(|v| clean_inline(v))
        .find(|v| {
            !v.is_empty()
                && !v.eq_ignore_ascii_case(stem)
                && !member
                    .as_ref()
                    .is_some_and(|m| generated_member_title(m.stem, m.member, v))
        });
    let body = content
        .get(fm.body_start_offset.min(content.len())..)
        .unwrap_or("");
    let heading_title = || {
        body.lines()
            .map(str::trim)
            .find(|l| l.starts_with("# ") && !is_boilerplate_heading(l))
            .map(|l| clean_inline(l.trim_start_matches('#')))
            .filter(|t| !t.is_empty())
    };
    let title = fm_title
        .or_else(heading_title)
        .map(|t| clip(&t, LABEL_TITLE_MAX_CHARS));
    let subtitle = if path.starts_with("projects/") {
        fm.fields
            .get("projectname")
            .map(|s| clean_inline(s))
            .filter(|s| !s.is_empty())
    } else {
        episodic_date_from_path(path).map(str::to_owned)
    };
    // Comments can span lines (`<!--\nmetadata\n-->`): strip them across the whole body first so
    // their text never becomes a summary.
    let visible_body = strip_html_comments(body);
    let summary = visible_body
        .lines()
        .filter(|line| member.is_none() || !line.trim().starts_with("Continued from: ["))
        .filter_map(summary_line)
        .next()
        .map(|s| clip(&s, LABEL_SUMMARY_MAX_CHARS));
    FileLabels {
        title,
        subtitle,
        summary,
    }
}

fn generated_member_title(key: &str, member: FamilyMember, title: &str) -> bool {
    let suffix = match member {
        FamilyMember::Part(n) => format!(" (part {n})"),
        FamilyMember::History => " (history)".to_owned(),
    };
    title == key || title.strip_suffix(&suffix) == Some(key)
}

/// Enrich a project save before validation and hashing. Keep the original body and every
/// unrelated frontmatter line. Never copy fact text into metadata (forget must erase it).
pub fn name_project_page(path: &str, content: &mut String, catalog: Option<&str>) {
    let Some(rest) = path.strip_prefix("projects/") else {
        return;
    };
    let fm = parse_frontmatter(content);
    let member = parse_member_path(path);
    let key = member
        .as_ref()
        .map_or(rest.trim_end_matches(".md"), |m| m.stem);
    let stored = fm.fields.get("projectname").map(String::as_str);
    let Some(name) = catalog
        .or(stored)
        .map(clean_inline)
        .filter(|name| !name.is_empty() && uuid::Uuid::try_parse(name).is_err())
    else {
        return;
    };
    let stem = rest
        .rsplit('/')
        .next()
        .unwrap_or(rest)
        .trim_end_matches(".md");
    let replace_title = fm.title().is_none_or(|t| {
        t == stem
            || member
                .as_ref()
                .is_some_and(|m| generated_member_title(key, m.member, t))
    });
    if stored == Some(name.as_str()) && !replace_title {
        return;
    }

    // Only touch these two top-level keys. Preserve custom metadata, comments, the
    // closing delimiter and the body, including when an existing file uses CRLF.
    let mut insert = String::new();
    if stored != Some(name.as_str()) {
        insert.push_str(&format!("projectName: {name}\n"));
    }
    if replace_title {
        let title = derive_file_labels(path, content).title.unwrap_or_else(|| {
            match member.map(|m| m.member) {
                Some(FamilyMember::Part(n)) => format!("{name} · Part {n}"),
                Some(FamilyMember::History) => format!("{name} · History"),
                None => name.clone(),
            }
        });
        insert.push_str(&format!("title: {title}\n"));
    }
    if fm.body_start_offset == 0 {
        content.insert_str(0, &format!("---\n{insert}---\n"));
        return;
    }
    let mut header = String::new();
    for line in content[..fm.body_start_offset].split_inclusive('\n') {
        if let Some((field, _)) = line.split_once(':')
            && ((stored != Some(name.as_str())
                && field.trim_end().eq_ignore_ascii_case("projectName"))
                || (replace_title && field.trim_end().eq_ignore_ascii_case("title")))
        {
            continue;
        }
        header.push_str(line);
        if !insert.is_empty() {
            header.push_str(&insert);
            insert.clear();
        }
    }
    content.replace_range(..fm.body_start_offset, &header);
}

/// The fact text of a body line, or `None` for structure (blank, heading, rule, comment-only).
fn summary_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("```") {
        return None;
    }
    if trimmed
        .chars()
        .all(|c| matches!(c, '-' | '*' | '_' | '=' | ' '))
    {
        return None;
    }
    let mut text = trimmed.to_owned();
    for marker in ["- [ ] ", "- [x] ", "- ", "* ", "+ "] {
        if let Some(rest) = text.strip_prefix(marker) {
            text = rest.trim_start().to_owned();
            break;
        }
    }
    // Episodic view lines: `[2026-12-06T09:00:00Z] (device) text`.
    if text.starts_with('[')
        && let Some(end) = text.find(']')
        && text[1..end].contains('T')
    {
        text = text[end + 1..].trim_start().to_owned();
        if text.starts_with('(')
            && let Some(close) = text.find(')')
        {
            text = text[close + 1..].trim_start().to_owned();
        }
    }
    let text = clean_inline(&text);
    (!text.is_empty()).then_some(text)
}

fn strip_html_comments(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start + 4..].find("-->") {
            Some(end) => rest = &rest[start + 4 + end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Collapses whitespace, drops control characters and surrounding quotes.
fn clean_inline(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c| c == '"' || c == '\'')
        .split_whitespace()
        .map(|w| w.chars().filter(|c| !c.is_control()).collect::<String>())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn clip(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_project_name_works_offline_without_changing_authored_fields() {
        let path = "projects/stable-key/part-14.md";
        let mut text = "---\ncustom: keep\ntitle: Rollout\n---\nContinued from: [Old](../stable-key.md)\n## Current\n- Verify offline.\n".to_owned();
        name_project_page(path, &mut text, Some("Goat Desktop"));
        let saved = text.clone();
        name_project_page(path, &mut text, None);
        assert_eq!(text, saved);
        assert!(text.contains("custom: keep\ntitle: Rollout\n"));
        let labels = derive_file_labels(path, &text);
        assert_eq!(labels.title.as_deref(), Some("Rollout"));
        assert_eq!(labels.subtitle.as_deref(), Some("Goat Desktop"));
        assert_eq!(labels.summary.as_deref(), Some("Verify offline."));
        name_project_page(path, &mut text, Some("Renamed"));
        assert_eq!(text, saved.replace("Goat Desktop", "Renamed"));
    }

    #[test]
    fn frontmatter_title_wins_unless_it_repeats_the_file_name() {
        let named = "---\nid: 01J\ntitle: GOAT 2 데스크톱\n---\n\n## Current\n<!-- fact:a observed:2026-12-01 src:user -->\n- 배포는 lidge에서 실행한다.\n";
        let labels = derive_file_labels("projects/0b6f4c1e.md", named);
        assert_eq!(labels.title.as_deref(), Some("GOAT 2 데스크톱"));
        assert_eq!(
            labels.summary.as_deref(),
            Some("배포는 lidge에서 실행한다.")
        );
        assert_eq!(labels.subtitle, None);

        let stem_title = "---\ntitle: 0b6f4c1e\n---\n# Deploy notes\n- one\n";
        let labels = derive_file_labels("projects/0b6f4c1e.md", stem_title);
        assert_eq!(labels.title.as_deref(), Some("Deploy notes"));
    }

    #[test]
    fn episodic_view_gets_date_and_first_entry_without_metadata() {
        let view = "# Episodic Memory (2026-12-06)\n\n- [2026-12-06T09:00:00Z] (dev-a) <!-- mem:ep-1 src:t -->  Rotated the staging certificates.\n";
        let labels = derive_file_labels("episodic/2026-12-06.md", view);
        assert_eq!(labels.title, None, "the generated heading is not a title");
        assert_eq!(labels.subtitle.as_deref(), Some("2026-12-06"));
        assert_eq!(
            labels.summary.as_deref(),
            Some("Rotated the staging certificates.")
        );
    }

    #[test]
    fn multiline_comments_never_become_the_summary() {
        let page = "## Current\n<!--\ninternal metadata\n-->\n- actual fact\n";
        assert_eq!(
            derive_file_labels("concepts/x.md", page).summary.as_deref(),
            Some("actual fact")
        );
        let inline = "- <!-- fact:a --> first <!-- x -->fact\n";
        assert_eq!(
            derive_file_labels("concepts/x.md", inline)
                .summary
                .as_deref(),
            Some("first fact")
        );
        let unterminated = "- kept\n<!-- never closed\n- hidden\n";
        assert_eq!(
            derive_file_labels("concepts/x.md", unterminated)
                .summary
                .as_deref(),
            Some("kept")
        );
        let only_unterminated = "<!-- never closed\n- hidden\n";
        assert_eq!(
            derive_file_labels("concepts/x.md", only_unterminated).summary,
            None
        );
    }

    #[test]
    fn empty_and_structure_only_files_have_no_labels() {
        assert_eq!(
            derive_file_labels("concepts/x.md", ""),
            FileLabels::default()
        );
        let only_structure = "## Current\n<!-- fact:a -->\n---\n";
        assert_eq!(
            derive_file_labels("concepts/x.md", only_structure),
            FileLabels::default()
        );
        let long = format!("# {}\n", "가".repeat(300));
        let title = derive_file_labels("concepts/x.md", &long).title.unwrap();
        assert_eq!(title.chars().count(), LABEL_TITLE_MAX_CHARS);
        assert!(title.ends_with('…'));
    }
}
