//! GOAT's instructions as Codex additionalContext entries (src/context.rs), as GOAT v1
//! CodexDeveloperInstructions.ts @ 916b5ccc1b2 (its per-entry cap test, CodexDeveloperInstructions.test.ts:40-54).

use goat2_engine_codex::context::{VALUE_MAX_BYTES, additional_context};

fn values(text: &str) -> Vec<(String, String, String)> {
    additional_context(text)
        .unwrap_or_default()
        .into_iter()
        .map(|(k, v)| {
            (
                k,
                v["kind"].as_str().unwrap().to_owned(),
                v["value"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn no_text_sends_no_context() {
    assert!(additional_context("").is_none());
    assert!(additional_context("  \n ").is_none());
}

#[test]
fn each_section_is_its_own_application_entry_in_order() {
    let text = "## GOAT development discipline\n\nRule one.\n\n## GOAT orchestration\n\nRule two.";
    let v = values(text);
    assert_eq!(
        v,
        [
            (
                "goat_instructions_01".into(),
                "application".into(),
                "## GOAT development discipline\n\nRule one.".into()
            ),
            (
                "goat_instructions_02".into(),
                "application".into(),
                "## GOAT orchestration\n\nRule two.".into()
            ),
        ]
    );
}

#[test]
fn every_value_fits_codexs_cap_and_nothing_is_lost() {
    // A long section (many paragraphs), a paragraph of long lines, and one line longer than a
    // value, with multi-byte characters: every value fits, keys sort in authored order, and the
    // values together hold every character.
    let paragraph = |n: usize| format!("Paragraph {n}: {}", "é".repeat(300));
    let long_section = format!(
        "## Long\n\n{}",
        (0..40).map(paragraph).collect::<Vec<_>>().join("\n\n")
    );
    let lines = format!(
        "## Lines\n\n{}",
        (0..30)
            .map(|n| format!("line {n} {}", "x".repeat(250)))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let one_line = format!("## One\n\n{}", "한".repeat(5_000));
    let text = format!("{long_section}\n\n{lines}\n\n{one_line}");
    let v = values(&text);
    assert!(v.len() > 10);
    let mut keys: Vec<&str> = v.iter().map(|(k, _, _)| k.as_str()).collect();
    let unsorted = keys.clone();
    keys.sort();
    assert_eq!(keys, unsorted, "number keys keep the authored order");
    for (key, kind, value) in &v {
        assert_eq!(kind, "application");
        assert!(
            value.len() <= VALUE_MAX_BYTES,
            "{key}: {} bytes",
            value.len()
        );
        assert!(!value.is_empty());
    }
    let strip = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let joined: String = v.iter().map(|(_, _, value)| value.as_str()).collect();
    assert_eq!(strip(&joined), strip(&text));
}

#[test]
fn a_hundred_entries_widen_the_key_so_they_still_sort() {
    let text = (0..120)
        .map(|n| format!("## S{n}\n\nbody"))
        .collect::<Vec<_>>()
        .join("\n\n");
    let v = values(&text);
    assert_eq!(v.len(), 120);
    assert_eq!(v[0].0, "goat_instructions_001");
    assert_eq!(v[119].0, "goat_instructions_120");
}
