//! Outlines for text sources without a parsed grammar: Markdown headings, and a keyword outline
//! (`class`, `struct`, `interface`, `def`, `func`, ...) for other code. Neither yields references.

use std::sync::OnceLock;

use regex::Regex;

use crate::extract::{Def, DefKind, FileTags, fold_signature};

/// Most definitions an outline keeps.
const MAX_OUTLINE_DEFS: usize = 2_000;

/// ATX headings outside fenced code blocks, nested by level.
pub(crate) fn markdown(source: &[u8]) -> FileTags {
    let text = String::from_utf8_lossy(source);
    let lines: Vec<&str> = text.lines().collect();
    let mut defs: Vec<Def> = Vec::new();
    // (level, index) of the open headings, outermost first.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut fence: Option<&str> = None;
    for (row, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if let Some(marker) = ["~~~", "```"].into_iter().find(|m| trimmed.starts_with(m)) {
            fence = match fence {
                Some(open_marker) if open_marker == marker => None,
                Some(other) => Some(other),
                None => Some(marker),
            };
            continue;
        }
        if fence.is_some() || defs.len() >= MAX_OUTLINE_DEFS {
            continue;
        }
        let level = trimmed.bytes().take_while(|b| *b == b'#').count();
        if !(1..=6).contains(&level) || !trimmed[level..].starts_with([' ', '\t']) {
            continue;
        }
        let title = trimmed[level..].trim().trim_end_matches('#').trim();
        if title.is_empty() {
            continue;
        }
        let line_no = u32::try_from(row + 1).unwrap_or(u32::MAX);
        while let Some(&(open_level, index)) = open.last() {
            if open_level < level {
                break;
            }
            defs[index].end_line = line_no.saturating_sub(1).max(defs[index].line);
            open.pop();
        }
        defs.push(Def {
            name: fold_signature(title),
            kind: DefKind::Heading,
            line: line_no,
            end_line: line_no,
            signature: fold_signature(&format!("{} {title}", "#".repeat(level))),
            parent: open.last().and_then(|(_, i)| u32::try_from(*i).ok()),
            graph: false,
        });
        open.push((level, defs.len() - 1));
    }
    let last = u32::try_from(lines.len()).unwrap_or(u32::MAX);
    for (_, index) in open {
        defs[index].end_line = last.max(defs[index].line);
    }
    FileTags {
        defs,
        ..FileTags::default()
    }
}

/// The keyword line pattern (a constant; `None` only if it failed to compile, which no build ships).
fn keyword_line() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?:(?:public|private|protected|internal|static|final|abstract|sealed|open|export|async|inline|extern|virtual|override|partial|data|pub|default)\s+)*(class|struct|interface|enum|trait|record|protocol|module|namespace|def|func|fn|function|sub|message|service|object|impl|@interface|@protocol)\s+([A-Za-z_][A-Za-z0-9_]*)",
        )
        .ok()
    })
    .as_ref()
}

/// Lines (indented at most two levels) that start a class, struct, interface, function, ...
pub(crate) fn keywords(source: &[u8]) -> FileTags {
    let Some(pattern) = keyword_line() else {
        return FileTags::default();
    };
    let text = String::from_utf8_lossy(source);
    let mut defs = Vec::new();
    for (row, line) in text.lines().enumerate() {
        if defs.len() >= MAX_OUTLINE_DEFS {
            break;
        }
        let indent: usize = line
            .chars()
            .take_while(|c| c.is_whitespace())
            .map(|c| if c == '\t' { 4 } else { 1 })
            .sum();
        if indent > 8 {
            continue;
        }
        let Some(caps) = pattern.captures(line.trim_start()) else {
            continue;
        };
        let (Some(keyword), Some(name)) = (caps.get(1), caps.get(2)) else {
            continue;
        };
        let kind = match keyword.as_str().trim_start_matches('@') {
            "class" | "record" | "object" => DefKind::Class,
            "struct" | "message" => DefKind::Struct,
            "interface" | "service" => DefKind::Interface,
            "enum" => DefKind::Enum,
            "trait" => DefKind::Trait,
            "protocol" => DefKind::Protocol,
            "module" | "namespace" => DefKind::Module,
            "impl" => DefKind::Impl,
            _ => DefKind::Function,
        };
        let line_no = u32::try_from(row + 1).unwrap_or(u32::MAX);
        defs.push(Def {
            name: name.as_str().to_owned(),
            kind,
            line: line_no,
            end_line: line_no,
            // Modifiers, keyword and name only: the rest of the line can hold a value.
            signature: fold_signature(caps.get(0).map_or(name.as_str(), |m| m.as_str())),
            parent: None,
            graph: true,
        });
    }
    FileTags {
        defs,
        ..FileTags::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_headings_nest_and_end_before_the_next_peer() {
        let md = "# A\ntext\n## B\nmore\n## C\n# D\n";
        let tags = markdown(md.as_bytes());
        let spans: Vec<(&str, u32, u32, Option<u32>)> = tags
            .defs
            .iter()
            .map(|d| (d.name.as_str(), d.line, d.end_line, d.parent))
            .collect();
        assert_eq!(
            spans,
            vec![
                ("A", 1, 5, None),
                ("B", 3, 4, Some(0)),
                ("C", 5, 5, Some(0)),
                ("D", 6, 6, None)
            ]
        );
    }

    #[test]
    fn keyword_outline_reads_modifiers() {
        let tags = keywords(
            b"public final class App {\n  private static func run() {}\n          def too_deep\n",
        );
        let names: Vec<&str> = tags.defs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, vec!["App", "run"]);
        assert_eq!(tags.defs[0].signature, "public final class App");
    }
}
