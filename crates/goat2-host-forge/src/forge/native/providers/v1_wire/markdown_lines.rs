//! `markdownTextLines` (`apps/forge-helper/src/markdown-text-lines.ts`): the prose lines a reader sees in
//! GitHub-flavored Markdown (paragraphs and headings at any depth of block quotes and lists), with
//! code, raw HTML and Markdown syntax left out, so a line can be tested for what it starts with.
//!
//! Interim line scanner; the differential corpus in this lane replaces it with an exact port.

/// The prose lines of `markdown`, each trimmed.
pub(super) fn markdown_text_lines(markdown: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut fence: Option<String> = None;
    for raw in markdown.lines() {
        let line = raw.trim_start_matches(['>', ' ']);
        let trimmed = line.trim();
        if let Some(open) = &fence {
            if trimmed.starts_with(open.as_str()) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = Some(trimmed[..3].to_owned());
            continue;
        }
        if trimmed.starts_with('<') || raw.starts_with("    ") {
            continue;
        }
        let text = trimmed
            .trim_start_matches(['#', '-', '*', '+'])
            .trim_start();
        lines.push(text.replace(['*', '_', '`'], "").trim().to_owned());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::markdown_text_lines;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Case {
        input: String,
        expected: Vec<String>,
    }

    #[test]
    fn helper_corpus() {
        let cases: Vec<Case> = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/forge-contract/v1-wire/markdown-lines.json"
        ))
        .unwrap();
        let mut failures = Vec::new();
        for case in &cases {
            let actual = markdown_text_lines(&case.input);
            if actual != case.expected {
                failures.push(format!(
                    "input: {:?}\nexpected: {:?}\nactual: {:?}",
                    case.input, case.expected, actual
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "{} of {} cases differ:\n{}",
            failures.len(),
            cases.len(),
            failures.join("\n")
        );
    }
}
