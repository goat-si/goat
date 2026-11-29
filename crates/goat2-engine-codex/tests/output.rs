//! Live command output never shows GOAT's secrets, also split across chunks, and stays bounded
//! (src/output.rs).

use goat2_engine_codex::output::{
    CommandOutput, LIMIT_NOTICE, LIVE_OUTPUT_LIMIT, OutputRedaction, REDACTED_CREDENTIAL,
};

const TOKEN: &str = "goat-mcp-token-0123456789abcdefghij";
const HOME: &str = "/Users/someone/Library/Application Support/goat2/provider-homes/codex-2";

fn redaction() -> OutputRedaction {
    OutputRedaction::new(TOKEN, &[HOME.to_string()])
}

/// Stream `chunks`, then complete: everything shown, in order.
fn stream(chunks: &[&str]) -> String {
    let r = redaction();
    let mut out = CommandOutput::default();
    let mut shown = String::new();
    for chunk in chunks {
        shown.extend(out.push(&r, chunk));
    }
    shown.extend(out.finish(&r));
    shown
}

#[test]
fn a_token_split_anywhere_is_never_shown() {
    let line = format!("GOAT_TOKEN={TOKEN} done\n");
    for a in 1..line.len() {
        for b in a + 1..line.len() {
            let shown = stream(&[&line[..a], &line[a..b], &line[b..]]);
            assert_eq!(
                shown,
                format!("GOAT_TOKEN={REDACTED_CREDENTIAL} done\n"),
                "cut at {a},{b}"
            );
        }
    }
}

#[test]
fn a_private_home_split_across_chunks_is_never_shown() {
    let line = format!("ls {HOME}/sessions\n");
    for a in 1..line.len() {
        let shown = stream(&[&line[..a], &line[a..]]);
        assert_eq!(shown, "ls <instance home>/sessions\n", "cut at {a}");
        assert!(!shown.contains("provider-homes"));
    }
}

#[test]
fn ordinary_output_streams_at_once() {
    let r = redaction();
    let mut out = CommandOutput::default();
    assert_eq!(
        out.push(&r, "compiling 3 crates\n").as_deref(),
        Some("compiling 3 crates\n")
    );
    assert_eq!(
        out.push(&r, "héllo wörld ✓\n").as_deref(),
        Some("héllo wörld ✓\n")
    );
    // Nothing to hide: no needles, nothing held.
    let mut plain = CommandOutput::default();
    let none = OutputRedaction::new("", &[]);
    assert_eq!(plain.push(&none, "/").as_deref(), Some("/"));
}

#[test]
fn what_could_still_be_a_secret_waits_and_completes_safely() {
    let r = redaction();
    let mut out = CommandOutput::default();
    // "/" could start the private home: held until more arrives.
    assert_eq!(out.push(&r, "cd /").as_deref(), Some("cd "));
    assert_eq!(out.push(&r, "tmp\n").as_deref(), Some("/tmp\n"));
    // A short tail at completion is shown; a long one (most of the token) is not.
    assert_eq!(out.push(&r, "path /U"), Some(String::from("path ")));
    assert_eq!(out.finish(&r).as_deref(), Some("/U"));
    let mut out = CommandOutput::default();
    assert_eq!(
        out.push(&r, &format!("x {}", &TOKEN[..20])).as_deref(),
        Some("x ")
    );
    assert_eq!(out.finish(&r).as_deref(), Some(REDACTED_CREDENTIAL));
}

#[test]
fn the_live_stream_stops_after_its_limit_and_says_so() {
    let r = redaction();
    let mut out = CommandOutput::default();
    let line = "y".repeat(1000) + "\n";
    let mut shown = 0;
    let mut last = String::new();
    while let Some(text) = out.push(&r, &line) {
        shown += text.len();
        last = text;
        assert!(shown <= LIVE_OUTPUT_LIMIT + LIMIT_NOTICE.len());
    }
    assert!(last.ends_with(LIMIT_NOTICE));
    assert_eq!(shown, LIVE_OUTPUT_LIMIT + LIMIT_NOTICE.len());
    assert_eq!(out.push(&r, "more\n"), None);
    assert_eq!(out.finish(&r), None);
}

#[test]
fn the_limit_never_cuts_a_character() {
    let r = OutputRedaction::new("", &[]);
    let mut out = CommandOutput::default();
    let filler = "a".repeat(LIVE_OUTPUT_LIMIT - 1);
    assert!(out.push(&r, &filler).is_some());
    let last = out.push(&r, "✓✓").unwrap();
    assert_eq!(last, LIMIT_NOTICE);
}

#[test]
fn a_secret_that_starts_another_is_replaced_the_same_however_chunks_fall() {
    // The private home is a prefix of the token here: each is replaced whole at every split.
    let r = OutputRedaction::new("abcdefgh12", &["abcdef".to_string()]);
    for (line, want) in [
        ("x abcdefgh12 y\n", "x [redacted] y\n"),
        ("x abcdef y\n", "x <instance home> y\n"),
    ] {
        for a in 1..line.len() {
            let mut out = CommandOutput::default();
            let mut shown = String::new();
            shown.extend(out.push(&r, &line[..a]));
            shown.extend(out.push(&r, &line[a..]));
            shown.extend(out.finish(&r));
            assert_eq!(shown, want, "{line:?} cut at {a}");
        }
    }
}

#[test]
fn a_complete_short_secret_held_at_completion_is_still_replaced() {
    // "abc" could still grow into the token when the command completes: held, then replaced.
    let r = OutputRedaction::new("abcxyz-token", &["abc".to_string()]);
    let mut out = CommandOutput::default();
    assert_eq!(out.push(&r, "q abc").as_deref(), Some("q "));
    assert_eq!(out.finish(&r).as_deref(), Some("<instance home>"));
}

/// A tool output re-read whole (get_turn_item) obeys the same rule in every string and key.
#[test]
fn a_reread_value_hides_the_token_and_home_everywhere() {
    let mut value = serde_json::json!({
        "output": format!("token={TOKEN} at {HOME}/x"),
        "nested": [format!("{HOME}"), 3, null],
        format!("{HOME}/key"): TOKEN,
    });
    redaction().value_in_place(&mut value);
    let text = value.to_string();
    assert!(!text.contains(TOKEN), "{text}");
    assert!(!text.contains(HOME), "{text}");
    assert!(text.contains(REDACTED_CREDENTIAL), "{text}");
    assert_eq!(value["nested"][1], 3);
}
