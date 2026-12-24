use std::sync::{Mutex, MutexGuard, PoisonError};

use super::redact::*;
use super::reducer::PromptKind;
use super::ticket::{OptionRole, PromptContent, PromptOption};

const HIDDEN: &str = "[REDACTED]";

/// Registered values are shared by the process and change how much of a growing text is held back.
fn alone() -> MutexGuard<'static, ()> {
    static REGISTERED: Mutex<()> = Mutex::new(());
    REGISTERED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A made-up key in a known shape, put together here so that no scanner takes this file for a leak.
fn key() -> String {
    ["sk", "-ant-", "api03-", &"Ab3dEf6hIj".repeat(9)].concat()
}

/// No run of `len` characters of `secret` is in `text`.
fn assert_hidden(text: &str, secret: &str, len: usize) {
    for start in 0..=secret.len() - len {
        let part = &secret[start..start + len];
        assert!(!text.contains(part), "{part:?} is in {text:?}");
    }
}

#[test]
fn plain_text_drops_sequences_and_keeps_links_apart() {
    let raw = "\x1b[1;31mred\x1b[0m \x1b]8;id=1;https://x.example/a\x1b\\link\x1b]8;;\x1b\\\x1b]0;title\x07!\x1b(B\x1b[3Cgap\x1b[5;1Hmoved\r\nnext\rover\u{200b}\x08 \x1b[38;5";
    let plain = plain_text(raw);
    assert_eq!(plain.text, "red link! gap\nmoved\nnext\nover ");
    assert_eq!(plain.links, ["https://x.example/a"]);
}

#[test]
fn a_key_broken_by_colours_or_invisible_characters_is_hidden() {
    let key = key();
    let (head, tail) = key.split_at(30);
    for split in ["\x1b[0m\x1b[33m", "\u{200b}", "\x1b]0;t\x07", "\u{ad}"] {
        let shown = redact_screen(&format!("key {head}{split}{tail} end"), Some(200));
        assert!(shown.touched);
        assert_eq!(shown.text, format!("key {HIDDEN} end"));
    }
}

#[test]
fn a_key_broken_across_rows_is_hidden_wherever_it_breaks() {
    let key = key();
    // From a break after a few characters of the key to a row that just takes all of it.
    for width in 14..130 {
        for (open, close) in [("", ""), ("│ ", " │"), ("  ", "")] {
            let framed = |text: &str| format!("{open}{text:width$}{close}");
            let line: Vec<char> = format!("export API={key}").chars().collect();
            let mut rows = vec![framed("Run this?"), String::new()];
            rows.extend(
                line.chunks(width)
                    .map(|row| framed(&row.iter().collect::<String>())),
            );
            rows.extend([String::new(), framed("1. Yes")]);
            for cols in [u16::try_from(width + 4).ok(), None] {
                let shown = redact_screen(&rows.join("\n"), cols);
                assert!(shown.touched, "width {width}");
                assert_hidden(&shown.text, &key[6..], 8);
                assert!(shown.text.contains("Run this?") && shown.text.contains("1. Yes"));
            }
        }
    }
}

#[test]
fn a_name_and_its_value_on_two_rows_are_hidden() {
    for (rows, value) in [
        (
            "curl -H 'Authorization: Bearer\nabcdefghijklmnop0123' https://x.example",
            "abcdefghijklmnop0123",
        ),
        (
            "tool --token\nplainlookingvalue --verbose",
            "plainlookingvalue",
        ),
        // The value is broken again.
        (
            "send with Bearer\nabcdefghijklmnopqrstuvwxyz\nabcdefgh and go",
            "abcdefgh",
        ),
    ] {
        let shown = redact_screen(rows, None);
        assert!(shown.touched);
        assert!(!shown.text.contains(value), "{shown:?}");
    }
}

#[test]
fn a_private_key_block_is_hidden_in_a_frame_and_without_its_end() {
    let begin = ["-----BEGIN ", "RSA PRIVATE KEY-----"].concat();
    let end = ["-----END ", "RSA PRIVATE KEY-----"].concat();
    let shown = redact_screen(
        &format!("a\n│ {begin} │\n│ TUlJRXZnSUJB │\n│ c2hvcnQ= │\n│ {end} │\nb"),
        Some(80),
    );
    assert_eq!(shown.text, format!("a\n│ {HIDDEN} │\nb"));
    let shown = redact_screen(&format!("a\n{begin}\nTUlJRXZ\n\nb"), Some(80));
    assert_eq!(shown.text, format!("a\n{HIDDEN}\n\nb"));
    let public = "-----BEGIN PUBLIC KEY-----\nabc\n-----END PUBLIC KEY-----";
    assert_eq!(redact_screen(public, Some(80)).text, public);
}

#[test]
fn ordinary_rows_stay_unchanged() {
    let screen = "╭──────────╮\n│ > fix it │\n╰──────────╯\n\n  1. Yes, and basic tokens are fine\n  2. No\n한글 문장입니다\ncommit 3f2a1b9 of feat/login\n";
    let shown = redact_screen(screen, Some(40));
    assert_eq!(shown.text, screen);
    assert!(!shown.touched);
    let shown = redact_screen(&format!("before\nAPI={}\n\nafter", key()), Some(200));
    assert_eq!(shown.text, format!("before\nAPI={HIDDEN}\n\nafter"));
}

#[test]
fn values_the_cli_was_started_with_are_hidden_in_every_form() {
    let _alone = alone();
    let value = "correct horse/battery\"staple";
    let held = MirrorSecrets::new([value, "short"]);
    for form in [
        value.to_owned(),
        "correct horse/battery\\\"staple".to_owned(),
        "correct%20horse%2Fbattery%22staple".to_owned(),
    ] {
        let shown = redact_screen(&format!("got {form} back"), Some(80));
        assert_eq!(shown.text, format!("got {HIDDEN} back"));
    }
    drop(held);
    assert!(!redact_screen(value, Some(80)).touched);
}

#[test]
fn a_growing_block_never_shows_the_start_of_a_key() {
    let _alone = alone();
    let key = key();
    let (head, tail) = key.split_at(60);
    let text = format!("I will use the key\nAPI={head}\n{tail}\nand then go on\nwith the work.\n");
    let mut longest = 0;
    for end in 0..=text.len() {
        let shown = redact_streaming(&text[..end], false, Some(64));
        assert_hidden(&shown.text, &key, 6);
        longest = longest.max(shown.text.len());
    }
    assert!(longest > "I will use the key\nAPI=".len());
    let done = redact_streaming(&text, true, Some(64));
    assert_eq!(
        done.text,
        format!("I will use the key\nAPI={HIDDEN}\nand then go on\nwith the work.\n")
    );
}

#[test]
fn a_growing_block_holds_open_quotes_key_blocks_and_registered_values() {
    let _alone = alone();
    for unfinished in [
        "ok\npassword=\"one two\nthr".to_owned(),
        ["ok\n-----BEGIN ", "PRIVATE KEY-----\nTUlJRXZ\nshort\n"].concat(),
        "ok\nAuthorization: Bearer\nabc".to_owned(),
    ] {
        let shown = redact_streaming(&unfinished, false, None);
        for leaked in ["two", "TUl", "short", "abc", "Bearer"] {
            assert!(!shown.text.contains(leaked), "{leaked} in {shown:?}");
        }
        assert!(shown.text.starts_with("ok"));
    }
    // A registered value may hold line breaks and look like prose.
    let _held = MirrorSecrets::new(["first line of it\nsecond line of it"]);
    let shown = redact_streaming("first line of it\nsecond", false, None);
    assert_eq!(shown.text, "");
}

#[test]
fn prose_streams_row_by_row() {
    let _alone = alone();
    let shown = redact_streaming("one two\nthree four\nfi", false, Some(80));
    assert_eq!(shown.text, "one two\nthree four\n");
}

#[test]
fn links_lose_their_secrets_also_when_encoded() {
    let shown = redact_link("https://x.example/cb?access_token=abcdef123456&tab=1");
    assert!(shown.touched && !shown.text.contains("abcdef123456"));
    assert!(shown.text.starts_with("https://x.example/cb?access_token="));

    let key = key().replace('-', "%2D");
    let shown = redact_link(&format!("https://x.example/cb?next={key}"));
    assert_eq!(shown.text, format!("https://x.example/cb?{HIDDEN}"));
    assert_eq!(
        redact_link(&format!("https://x.example/{key}")).text,
        HIDDEN
    );

    let plain = redact_link("https://x.example/a%20b?tab=1#top");
    assert_eq!(plain.text, "https://x.example/a%20b?tab=1#top");
    assert!(!plain.touched);
}

#[test]
fn labels_are_redacted_before_they_are_cut() {
    let label = redact_label(&format!("\x1b[1mUsing {}", key()), 20);
    assert_eq!(label.text, format!("Using {HIDDEN}"));
    assert!(label.touched && !label.clipped);
    let label = redact_label("abcdefgh", 4);
    assert_eq!((label.text.as_str(), label.clipped), ("abcd…", true));
}

fn approval(command: Option<&str>) -> PromptContent {
    let option = |label: &str, role| PromptOption {
        label: label.into(),
        role,
    };
    PromptContent {
        kind: PromptKind::Approval,
        question: "Run this?".into(),
        command: command.map(str::to_owned),
        command_complete: true,
        options: vec![
            option("Yes", OptionRole::Approve),
            option("Tell it something else", OptionRole::Answer),
            option("No", OptionRole::Deny),
        ],
    }
}

fn offered(view: &PromptView) -> Vec<bool> {
    view.options.iter().map(|option| option.offered).collect()
}

#[test]
fn approve_is_offered_only_for_a_command_shown_in_full() {
    use ApproveHidden as H;
    let view = PromptView::of(&approval(Some("cargo test\n  --all")));
    assert_eq!(view.approve_hidden, None);
    assert!(!view.redaction_touched_command);
    assert_eq!(offered(&view), [true, true, true]);
    // An edit is described by its question.
    assert_eq!(PromptView::of(&approval(None)).approve_hidden, None);

    let mut cut_short = approval(Some("cargo test"));
    cut_short.command_complete = false;
    let mut nothing = approval(None);
    nothing.question = " ".into();
    let mut in_question = approval(None);
    in_question.question = format!("Send {}?", key());
    let wrapped = format!("export API={}\n{}", &key()[..60], &key()[60..]);
    let with_key = format!("echo {}", key());
    let long = "a ".repeat(MAX_COMMAND_CHARS);
    for (content, reason, touched) in [
        (approval(Some(&with_key)), H::Redacted, true),
        (approval(Some(&wrapped)), H::Redacted, true),
        (approval(Some("echo [REDACTED]")), H::Redacted, true),
        (in_question, H::Redacted, false),
        (cut_short, H::Clipped, false),
        (approval(Some(&long)), H::Clipped, false),
        (
            approval(Some("ls\x1b[8m; rm -r ~\x1b[0m")),
            H::Disguised,
            false,
        ),
        (approval(Some("ls \u{2066}x")), H::Disguised, false),
        (approval(Some("  ")), H::Missing, false),
        (nothing, H::Missing, false),
    ] {
        let view = PromptView::of(&content);
        assert_eq!(view.approve_hidden, Some(reason), "{view:?}");
        assert_eq!(view.redaction_touched_command, touched, "{view:?}");
        assert_eq!(offered(&view), [false, false, true]);
        assert!(!format!("{view:?}").contains(&key()[..20]));
    }
}

#[test]
fn an_option_with_a_hidden_part_is_not_offered() {
    let mut content = approval(Some("ls"));
    content.options[0].label = format!("Yes, always allow {}", key());
    let view = PromptView::of(&content);
    assert_eq!(offered(&view), [false, true, true]);
    assert_eq!(view.options[0].label, format!("Yes, always allow {HIDDEN}"));
}
