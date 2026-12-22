//! Memory file items and bullets: parsing, rendering, pins and provenance comments.

use super::*;

pub(super) fn parse_file_items(content: &str) -> Vec<FileItem> {
    let lines: Vec<&str> = content.lines().collect();
    let mut items = Vec::new();
    let mut i = 0usize;

    // Preserve YAML frontmatter verbatim as RawLines.
    if lines.first().is_some_and(|l| l.trim() == "---") {
        let mut fm_end = None;
        for (idx, line) in lines.iter().enumerate().skip(1) {
            let t = line.trim();
            if t == "---" || t == "..." {
                fm_end = Some(idx);
                break;
            }
        }
        if let Some(end) = fm_end {
            for line in &lines[..=end] {
                items.push(FileItem::RawLine((*line).to_owned()));
            }
            i = end + 1;
        }
    }

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        // Structured memory block: `<!-- mem:<id> ... -->` or `<!-- dream:l1 ... -->` followed by bullet line(s).
        if (trimmed.starts_with("<!-- mem:") || trimmed.starts_with("<!-- dream:l1"))
            && trimmed.ends_with("-->")
            && i + 1 < lines.len()
            && is_bullet_line(lines[i + 1])
        {
            let comment = line.to_owned();
            let mut end = i + 2;
            while end < lines.len() {
                let next_trimmed = lines[end].trim();
                if next_trimmed.is_empty()
                    || next_trimmed.starts_with("<!--")
                    || next_trimmed.starts_with('#')
                    || is_bullet_line(lines[end])
                {
                    break;
                }
                end += 1;
            }
            let raw_lines: Vec<String> =
                lines[i + 1..end].iter().map(|s| (*s).to_owned()).collect();
            let bullet = build_parsed_bullet(Some(comment), raw_lines);
            items.push(FileItem::Bullet(bullet));
            i = end;
            continue;
        }

        // Plain markdown bullet without a `<!-- mem:... -->` header.
        if is_bullet_line(line) {
            let mut end = i + 1;
            while end < lines.len() {
                let next = lines[end];
                let next_trimmed = next.trim();
                if next_trimmed.is_empty()
                    || next_trimmed.starts_with("<!--")
                    || next_trimmed.starts_with('#')
                    || is_bullet_line(next)
                    || (!next.starts_with(' ') && !next.starts_with('\t'))
                {
                    break;
                }
                end += 1;
            }
            let raw_lines: Vec<String> = lines[i..end].iter().map(|s| (*s).to_owned()).collect();
            let bullet = build_parsed_bullet(None, raw_lines);
            items.push(FileItem::Bullet(bullet));
            i = end;
            continue;
        }

        items.push(FileItem::RawLine(line.to_owned()));
        i += 1;
    }

    items
}

pub(super) fn extract_bullets(content: &str) -> Vec<ParsedBullet> {
    parse_file_items(content)
        .into_iter()
        .filter_map(|item| match item {
            FileItem::Bullet(b) => Some(b),
            FileItem::RawLine(_) => None,
        })
        .collect()
}

pub(super) fn build_parsed_bullet(
    comment_line: Option<String>,
    raw_lines: Vec<String>,
) -> ParsedBullet {
    let memory_id = comment_line.as_deref().and_then(parse_mem_id_from_comment);
    let joined = raw_lines
        .iter()
        .enumerate()
        .map(|(idx, l)| {
            let t = l.trim();
            if idx == 0 { strip_bullet_prefix(t) } else { t }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let (owned_by_dream, dream_date) = extract_dream_provenance(comment_line.as_deref());
    let clean_text = strip_leading_date_tag(&joined).trim().to_owned();
    let pinned = is_bullet_pinned(comment_line.as_deref(), &joined);
    let subject = extract_subject(&clean_text);
    let polarity_negative = detect_negative_polarity(&clean_text);

    ParsedBullet {
        comment_line,
        memory_id,
        owned_by_dream,
        pinned,
        dream_date,
        raw_lines,
        clean_text,
        subject,
        polarity_negative,
    }
}

pub(super) fn render_file_items(items: &[FileItem]) -> String {
    let keep = vec![true; items.len()];
    render_filtered_items(items, &keep)
}

pub(super) fn render_filtered_items(items: &[FileItem], keep: &[bool]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for (item, &k) in items.iter().zip(keep.iter()) {
        if !k {
            continue;
        }
        match item {
            FileItem::RawLine(l) => lines.push(l.clone()),
            FileItem::Bullet(b) => {
                if let Some(ref c) = b.comment_line {
                    lines.push(c.clone());
                }
                lines.extend(b.raw_lines.iter().cloned());
            }
        }
    }

    // Collapse consecutive blank lines cleanly.
    let mut compacted: Vec<String> = Vec::with_capacity(lines.len());
    let mut prev_blank = true;
    for line in lines {
        let blank = line.trim().is_empty();
        if !blank {
            compacted.push(line);
        } else if !prev_blank {
            compacted.push(String::new());
        }
        prev_blank = blank;
    }
    while compacted.last().is_some_and(|l| l.trim().is_empty()) {
        compacted.pop();
    }

    if compacted.is_empty() {
        String::new()
    } else {
        let mut out = compacted.join("\n");
        out.push('\n');
        out
    }
}

pub(super) fn is_bullet_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("- ") || trimmed.starts_with("* ")
}

pub(super) fn strip_bullet_prefix(trimmed: &str) -> &str {
    trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .unwrap_or(trimmed)
        .trim()
}

pub(super) fn parse_mem_id_from_comment(comment: &str) -> Option<String> {
    let pos = comment.find("mem:")?;
    let rest = &comment[pos + 4..];
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let tok = rest[..end].trim_end_matches("-->").trim();
    if tok.is_empty() {
        None
    } else {
        Some(tok.to_owned())
    }
}

pub(super) fn is_bullet_pinned(comment: Option<&str>, text: &str) -> bool {
    if let Some(c) = comment {
        let lc = c.to_ascii_lowercase();
        if lc.contains("pinned")
            || lc.contains("dream:pin")
            || lc.contains("core:true")
            || lc.contains("provenance:core")
        {
            return true;
        }
    }
    let lt = text.to_ascii_lowercase();
    lt.contains("dream:pin")
        || lt.contains("[pinned]")
        || lt.contains("[core]")
        || lt.contains("pinned:")
        || lt.contains("core preference")
        || lt.contains("core:true")
        || lt.contains("provenance:core")
}

pub(super) fn strip_leading_date_tag(text: &str) -> &str {
    let trimmed = text.trim_start();
    if trimmed.starts_with('[')
        && trimmed.len() >= 12
        && trimmed.as_bytes()[11] == b']'
        && parse_iso_date(&trimmed[1..11]).is_some()
    {
        return trimmed[12..].trim_start();
    }
    trimmed
}

/// Extracts dream ownership and provenance date exclusively from an explicit dream comment marker:
/// - `provenance:dream_verified@YYYY-MM-DD` (or `provenance:dream_verified_pinned@YYYY-MM-DD`)
/// - `<!-- dream:l1 observed:YYYY-MM-DD -->`
///
/// Plain hand-written bullets — even when dated like `- [2026-12-01] ...` — NEVER return
/// `owned_by_dream = true`.
pub(super) fn extract_dream_provenance(comment: Option<&str>) -> (bool, Option<NaiveDate>) {
    let Some(c) = comment else {
        return (false, None);
    };
    let trimmed = c.trim();
    if trimmed.starts_with("<!-- dream:l1") && trimmed.ends_with("-->") {
        let mut date = None;
        for token in trimmed.split_whitespace() {
            let clean = token.trim_end_matches("-->");
            if let Some(d) = clean.strip_prefix("observed:") {
                date = parse_iso_date(d);
            }
        }
        return (true, date);
    }
    for token in c.split_whitespace() {
        let clean = token.trim_end_matches("-->");
        let Some(rest) = clean.strip_prefix("provenance:") else {
            continue;
        };
        if let Some(date_str) = rest
            .strip_prefix("dream_verified@")
            .or_else(|| rest.strip_prefix("dream_verified_pinned@"))
        {
            return (true, parse_iso_date(date_str));
        }
    }
    (false, None)
}

/// Extracts a leading `[YYYY-MM-DD]` observation date from a bullet line if present (used only for
/// duplicate winner tie-breaking, never to establish dream ownership).
pub(super) fn extract_leading_date_tag(text: &str) -> Option<NaiveDate> {
    let trimmed = text.trim_start();
    if trimmed.starts_with('[') && trimmed.len() >= 12 && trimmed.as_bytes()[11] == b']' {
        return parse_iso_date(&trimmed[1..11]);
    }
    None
}

pub(super) fn parse_iso_date(s: &str) -> Option<NaiveDate> {
    let b = s.as_bytes();
    if b.len() != 10
        || !b[0..4].iter().all(u8::is_ascii_digit)
        || b[4] != b'-'
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || b[7] != b'-'
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let year: i32 = s[0..4].parse().ok()?;
    let month: u32 = s[5..7].parse().ok()?;
    let day: u32 = s[8..10].parse().ok()?;
    NaiveDate::from_ymd_opt(year, month, day)
}
