//! The rules that say what an artifact is for when neither a person nor an agent did
//! (`docs/design/artifacts-library.md`, "Purpose").

use goat2_contracts::{ArtifactKind, ArtifactPurpose};

/// Starts every stored rule id. A new number makes the sweep run the rules again on every row.
pub(super) const VERSION: &str = "1:";

/// Title words, first match wins. A Latin word must be a whole word; a Korean one may carry an
/// ending or be part of a compound, so it matches anywhere.
const TITLES: [(ArtifactPurpose, &str, &[&str], &[&str]); 4] = [
    (
        ArtifactPurpose::Report,
        "title.report",
        &["report", "reports", "summary", "status", "audit", "review"],
        &["보고", "리포트", "요약", "현황"],
    ),
    (
        ArtifactPurpose::Plan,
        "title.plan",
        &["plan", "plans", "roadmap", "proposal"],
        &["계획", "로드맵", "제안"],
    ),
    (
        ArtifactPurpose::Design,
        "title.design",
        &["design", "architecture", "spec", "mockup", "wireframe"],
        &["설계", "디자인", "시안"],
    ),
    (
        ArtifactPurpose::Guide,
        "title.guide",
        &["guide", "manual", "tutorial", "howto", "handbook"],
        &["가이드", "매뉴얼", "안내", "사용법"],
    ),
];

/// The purpose by the rules and the id of the rule that decided. `title_key` is the normalized
/// title; `interactive` is [is_interactive] of the text or a declared storage.
pub(super) fn classify(
    title_key: &str,
    kind: &ArtifactKind,
    interactive: bool,
) -> (ArtifactPurpose, String) {
    let (purpose, rule) = by_title(title_key)
        .or_else(|| by_kind(kind))
        .unwrap_or(match kind {
            ArtifactKind::Html if interactive => (ArtifactPurpose::App, "html.app"),
            _ => (ArtifactPurpose::Other, "none"),
        });
    (purpose, format!("{VERSION}{rule}"))
}

/// Whether the rules need to look at the text of such an artifact.
pub(super) fn needs_text(title_key: &str, kind: &ArtifactKind) -> bool {
    *kind == ArtifactKind::Html && by_title(title_key).is_none()
}

fn by_title(title_key: &str) -> Option<(ArtifactPurpose, &'static str)> {
    TITLES
        .iter()
        .find(|(_, _, latin, korean)| {
            title_key
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| latin.contains(&word))
                || korean.iter().any(|word| title_key.contains(word))
        })
        .map(|(purpose, rule, _, _)| (purpose.clone(), *rule))
}

fn by_kind(kind: &ArtifactKind) -> Option<(ArtifactPurpose, &'static str)> {
    match kind {
        ArtifactKind::Code => Some((ArtifactPurpose::Code, "kind.code")),
        ArtifactKind::Svg | ArtifactKind::Mermaid | ArtifactKind::ChartJson => {
            Some((ArtifactPurpose::Visual, "kind.visual"))
        }
        _ => None,
    }
}

/// A page with a script and something to operate: a control, a form or a canvas.
pub(super) fn is_interactive(kind: &ArtifactKind, text: &str) -> bool {
    if *kind != ArtifactKind::Html {
        return false;
    }
    let text = text.to_ascii_lowercase();
    text.contains("<script")
        && [
            "<button",
            "<input",
            "<select",
            "<textarea",
            "<form",
            "<canvas",
        ]
        .iter()
        .any(|tag| text.contains(tag))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artifacts::schema_v5::title_key;

    #[test]
    fn titles_decide_first_then_the_kind_then_the_page() {
        use ArtifactKind as K;
        use ArtifactPurpose as P;
        for (title, kind, interactive, want, rule) in [
            ("Release Report", K::Html, true, P::Report, "1:title.report"),
            (
                "12월 보고서",
                K::Markdown,
                false,
                P::Report,
                "1:title.report",
            ),
            ("Q3 roadmap", K::Code, false, P::Plan, "1:title.plan"),
            ("출시계획안", K::Markdown, false, P::Plan, "1:title.plan"),
            ("API spec", K::Markdown, false, P::Design, "1:title.design"),
            ("배포 사용법", K::Markdown, false, P::Guide, "1:title.guide"),
            ("reporter.rs", K::Code, false, P::Code, "1:kind.code"),
            ("Flow", K::Mermaid, false, P::Visual, "1:kind.visual"),
            ("Timer", K::Html, true, P::App, "1:html.app"),
            ("Timer", K::Html, false, P::Other, "1:none"),
            ("planning notes", K::Markdown, true, P::Other, "1:none"),
        ] {
            let got = classify(&title_key(title), &kind, interactive);
            assert_eq!(got, (want, rule.to_owned()), "{title}");
        }
        let page = "<SCRIPT>go()</SCRIPT><Button>Go</Button>";
        assert!(is_interactive(&K::Html, page));
        assert!(!is_interactive(&K::Markdown, page));
        assert!(!is_interactive(&K::Html, "<button>Go</button>"));
    }
}
