//! Tolerant YAML frontmatter parser for `<dataDir>/skills/<folder>/SKILL.md`.
//!
//! Port of GOAT v1 `apps/server/src/skills/SkillFrontmatter.ts` @ `916b5ccc1b2`:
//! - Matches leading `---` ... `---` frontmatter block (CRLF or LF).
//! - Parses `name`, `description`, `disable-model-invocation` -> `user_invocation_only`,
//!   and `user-invocable` -> `user_invocable`.
//! - Accepts YAML 1.1 booleans (`true`/`yes`/`on`/`y`/`1`, `false`/`no`/`off`/`n`/`0`).
//! - Tolerates unquoted `: ` inside scalar values (Claude-style skill descriptions) as well as
//!   quoted strings and YAML block scalars (`|`, `>`).

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillFrontmatter {
    Missing,
    Malformed,
    Parsed {
        name: Option<String>,
        description: Option<String>,
        user_invocation_only: Option<bool>,
        user_invocable: Option<bool>,
    },
}

/// Extract the body between leading `---` fences (`/^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/`).
pub(super) fn extract_frontmatter(contents: &str) -> Option<&str> {
    let rest = contents
        .strip_prefix("---\r\n")
        .or_else(|| contents.strip_prefix("---\n"))?;

    // Walk line-by-line to find the first closing `---` fence on its own line.
    let mut offset = 0usize;
    for line in rest.split_inclusive('\n') {
        let stripped = line.trim_end_matches(['\r', '\n']);
        if stripped == "---" {
            let body = &rest[..offset];
            // Strip the single trailing newline immediately preceding the closing fence.
            let body = body
                .strip_suffix("\r\n")
                .or_else(|| body.strip_suffix('\n'))
                .unwrap_or(body);
            return Some(body);
        }
        offset += line.len();
    }
    // Check final line without trailing newline.
    if rest[offset..].trim_end_matches('\r') == "---" {
        let body = &rest[..offset];
        let body = body
            .strip_suffix("\r\n")
            .or_else(|| body.strip_suffix('\n'))
            .unwrap_or(body);
        return Some(body);
    }
    None
}

fn parse_frontmatter_boolean(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "y" | "1" => Some(true),
        "false" | "no" | "off" | "n" | "0" => Some(false),
        _ => None,
    }
}

fn strip_inline_comment(value: &str) -> &str {
    // Only strip `#` preceded by ASCII space or tab.
    let bytes = value.as_bytes();
    for i in 1..bytes.len() {
        if bytes[i] == b'#' && matches!(bytes[i - 1], b' ' | b'\t') {
            return value[..i].trim_end_matches([' ', '\t']);
        }
    }
    value.trim_end_matches([' ', '\t'])
}

fn parse_double_quoted(raw: &str) -> Result<String, ()> {
    let mut chars = raw.chars();
    if chars.next() != Some('"') {
        return Err(());
    }
    let mut out = String::new();
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if escaped {
            match c {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '/' => out.push('/'),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '"' => {
                // Remaining characters on the line may only be whitespace or an inline comment.
                let tail = chars.as_str().trim();
                if tail.is_empty() || tail.starts_with('#') {
                    return Ok(out);
                }
                return Err(());
            }
            other => out.push(other),
        }
    }
    Err(())
}

fn parse_single_quoted(raw: &str) -> Result<String, ()> {
    let mut chars = raw.chars().peekable();
    if chars.next() != Some('\'') {
        return Err(());
    }
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c == '\'' {
            if chars.peek() == Some(&'\'') {
                chars.next();
                out.push('\'');
            } else {
                let tail: String = chars.collect();
                let tail = tail.trim();
                if tail.is_empty() || tail.starts_with('#') {
                    return Ok(out);
                }
                return Err(());
            }
        } else {
            out.push(c);
        }
    }
    Err(())
}

fn is_valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Parses YAML frontmatter from the head of a `SKILL.md` file.
pub fn parse_skill_frontmatter(contents: &str) -> SkillFrontmatter {
    match parse_fields(contents) {
        Ok(fields) => skill_fields(&fields),
        Err(why) => why,
    }
}

/// One top-level text field of the frontmatter.
pub(crate) fn frontmatter_field(contents: &str, key: &str) -> Option<String> {
    let mut fields = parse_fields(contents).ok()?;
    let value = fields.remove(key)?.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

/// The top-level scalars. Err is why there are none: `Missing` or `Malformed`.
fn parse_fields(contents: &str) -> Result<HashMap<String, String>, SkillFrontmatter> {
    let Some(block) = extract_frontmatter(contents) else {
        return Err(SkillFrontmatter::Missing);
    };

    let lines: Vec<&str> = block.lines().collect();
    let mut fields: HashMap<String, String> = HashMap::new();
    let mut i = 0usize;

    while i < lines.len() {
        let line = lines[i].trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        // Top-level YAML list or indented stray line without a preceding key is malformed.
        if line.starts_with([' ', '\t']) || trimmed.starts_with('-') {
            return Err(SkillFrontmatter::Malformed);
        }
        let Some((raw_key, raw_rest)) = line.split_once(':') else {
            return Err(SkillFrontmatter::Malformed);
        };
        let key = raw_key.trim();
        if !is_valid_key(key) {
            return Err(SkillFrontmatter::Malformed);
        }
        // YAML requires end-of-line or whitespace after `:`.
        if !raw_rest.is_empty() && !raw_rest.starts_with([' ', '\t']) {
            return Err(SkillFrontmatter::Malformed);
        }
        let val_part = raw_rest.trim_start_matches([' ', '\t']);

        // Block scalar (`|`, `|-`, `|+`, `>`, `>-`, `>+`).
        let block_header = strip_inline_comment(val_part);
        if matches!(block_header, "|" | "|-" | "|+" | ">" | ">-" | ">+") {
            let folded = block_header.starts_with('>');
            i += 1;
            let mut body_lines: Vec<&str> = Vec::new();
            let mut base_indent: Option<usize> = None;
            while i < lines.len() {
                let next = lines[i].trim_end_matches('\r');
                if next.trim().is_empty() {
                    body_lines.push("");
                    i += 1;
                    continue;
                }
                let indent = next.bytes().take_while(|b| *b == b' ').count();
                if indent == 0 {
                    break;
                }
                let min_indent = *base_indent.get_or_insert(indent);
                let cut = indent.min(min_indent);
                body_lines.push(&next[cut..]);
                i += 1;
            }
            let joined = if folded {
                body_lines
                    .into_iter()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                body_lines.join("\n")
            };
            fields.insert(key.to_owned(), joined.trim().to_owned());
            continue;
        }

        // Empty value on the key line: either an empty scalar or a nested mapping/sequence.
        if val_part.is_empty() || val_part.starts_with('#') {
            i += 1;
            // Skip any indented nested structure for unknown keys (e.g. `metadata:`).
            while i < lines.len() {
                let next = lines[i].trim_end_matches('\r');
                if next.trim().is_empty() || next.starts_with([' ', '\t']) {
                    i += 1;
                } else {
                    break;
                }
            }
            continue;
        }

        // Quoted scalar.
        if val_part.starts_with('"') {
            let Ok(parsed) = parse_double_quoted(val_part) else {
                return Err(SkillFrontmatter::Malformed);
            };
            fields.insert(key.to_owned(), parsed);
            i += 1;
            continue;
        }
        if val_part.starts_with('\'') {
            let Ok(parsed) = parse_single_quoted(val_part) else {
                return Err(SkillFrontmatter::Malformed);
            };
            fields.insert(key.to_owned(), parsed);
            i += 1;
            continue;
        }

        // Unquoted scalar (tolerates `: ` inside value like v1 SkillFrontmatter.ts repair).
        // Also absorbs indented continuation lines for multi-line plain scalars.
        let mut scalar = strip_inline_comment(val_part).to_owned();
        i += 1;
        while i < lines.len() {
            let next = lines[i].trim_end_matches('\r');
            if next.starts_with([' ', '\t']) && !next.trim().is_empty() {
                let cont = strip_inline_comment(next.trim());
                if !cont.is_empty() {
                    if !scalar.is_empty() {
                        scalar.push(' ');
                    }
                    scalar.push_str(cont);
                }
                i += 1;
            } else {
                break;
            }
        }
        fields.insert(key.to_owned(), scalar);
    }
    Ok(fields)
}

fn skill_fields(fields: &HashMap<String, String>) -> SkillFrontmatter {
    let name = fields
        .get("name")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let description = fields
        .get("description")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let user_invocation_only = fields
        .get("disable-model-invocation")
        .and_then(|v| parse_frontmatter_boolean(v))
        .filter(|&b| b);
    let user_invocable = fields
        .get("user-invocable")
        .and_then(|v| parse_frontmatter_boolean(v))
        .filter(|&b| !b);

    SkillFrontmatter::Parsed {
        name,
        description,
        user_invocation_only,
        user_invocable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_and_tolerant_colon_frontmatter() {
        let doc = "---\nname: Code Review\ndescription: Use when: reviewing pull requests # comment\ndisable-model-invocation: yes\nuser-invocable: off\n---\n# Body\n";
        assert_eq!(
            parse_skill_frontmatter(doc),
            SkillFrontmatter::Parsed {
                name: Some("Code Review".into()),
                description: Some("Use when: reviewing pull requests".into()),
                user_invocation_only: Some(true),
                user_invocable: Some(false),
            }
        );
    }

    #[test]
    fn parses_quoted_and_multiline_scalars_and_crlf() {
        let doc = "---\r\nname: \"My: Skill\"\r\ndescription: >-\r\n  First line\r\n  second line\r\nuser-invocable: 0\r\n---\r\nBody";
        assert_eq!(
            parse_skill_frontmatter(doc),
            SkillFrontmatter::Parsed {
                name: Some("My: Skill".into()),
                description: Some("First line second line".into()),
                user_invocation_only: None,
                user_invocable: Some(false),
            }
        );
    }

    #[test]
    fn reports_missing_and_malformed_frontmatter() {
        assert_eq!(
            parse_skill_frontmatter("# No frontmatter here\n"),
            SkillFrontmatter::Missing
        );
        assert_eq!(
            parse_skill_frontmatter("---\n- not-a-mapping\n---\n"),
            SkillFrontmatter::Malformed
        );
        assert_eq!(
            parse_skill_frontmatter("---\nname: \"unterminated\n---\n"),
            SkillFrontmatter::Malformed
        );
    }
}
