use super::redact::*;
use super::reducer::PromptKind;
use super::ticket::{OptionRole, PromptContent, PromptOption, PromptSubject};

const HIDDEN: &str = "[REDACTED]";

/// A made-up key in a known shape, put together here so that no scanner takes this file for a leak.
fn key() -> String {
    ["sk", "-ant-", "api03-", &"Ab3dEf6hIj".repeat(9)].concat()
}

fn screen(raw: &str) -> Redacted {
    MirrorRedactor::default().screen(raw)
}

fn view(content: &PromptContent) -> PromptView {
    PromptView::of(content, &MirrorRedactor::default())
}

/// No run of `len` characters of `secret` is in `text`.
fn assert_hidden(text: &str, secret: &str, len: usize) {
    for start in 0..=secret.len() - len {
        let part = &secret[start..start + len];
        assert!(!text.contains(part), "{part:?} is in {text:?}");
    }
}

fn approval(command: Option<&str>) -> PromptContent {
    let option = |label: &str, role| PromptOption {
        label: label.into(),
        role,
    };
    PromptContent {
        kind: PromptKind::Approval,
        question: "Run this?".into(),
        subject: command.map_or(PromptSubject::Question, |text| PromptSubject::Command {
            text: text.into(),
            complete: true,
        }),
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
fn escape_sequences_go_and_links_are_kept_apart() {
    let raw = "\x1b[1;31mred\x1b[0m \x1b]8;id=1;https://x.example/a\x1b\\link\x1b]8;;\x1b\\\x1b]0;title\x07!\x1b(B gap\x1b[K\r\nnext\rover\u{200b} \x1b[38;5";
    let shown = screen(raw);
    assert_eq!(shown.text, "red link! gap\nnext\nover ");
    assert_eq!(
        MirrorRedactor::default().links(raw),
        [Redacted {
            text: "https://x.example/a".into(),
            touched: false
        }]
    );
    // Pictures keep their parts.
    assert_eq!(
        screen("ok ✔\u{fe0f} 👩\u{200d}💻").text,
        "ok ✔\u{fe0f} 👩\u{200d}💻"
    );
}

#[test]
fn a_key_with_something_unseen_inside_is_hidden() {
    let key = key();
    let (head, tail) = key.split_at(30);
    for split in [
        "\x1b[0m\x1b[33m",
        "\x1b]0;t\x07",
        // An escape that starts again in the middle of another.
        "\x1b\x1b[31m",
        "\x1b]0;t\x1b[31m",
        "\x1b[3\x1b[1m",
        "\u{200b}",
        "\u{ad}",
        "\u{34f}",
        "\u{fe0f}",
        "\u{200d}",
        "\u{206a}",
        "\u{3164}",
        "\u{e0041}",
    ] {
        let shown = screen(&format!(
            "key {head}{split}{tail} end\na much longer row {}",
            "of text ".repeat(20)
        ));
        assert!(shown.touched, "{split:?}");
        assert_hidden(&shown.text, &key[6..], 8);
        assert!(shown.text.starts_with("key ") && shown.text.contains("of text"));
    }
}

/// `text` broken after every `width` characters, each row inside a frame.
fn broken(text: &str, width: usize, open: &str, close: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let rows: Vec<String> = chars
        .chunks(width)
        .map(|row| format!("{open}{:width$}{close}", row.iter().collect::<String>()))
        .collect();
    rows.join("\n")
}

#[test]
fn a_key_broken_across_rows_is_hidden_wherever_it_breaks() {
    let key = key();
    let wide = "a row that is wider than all of the others ".repeat(4);
    // From a break after a few characters of the key to a row that just takes all of it.
    for width in 14..130 {
        for (open, close) in [("", ""), ("│ ", " │"), ("  ", "")] {
            for (above, below) in [
                ("Run this?\n\n", "\n\n1. Yes"),
                (&*format!("{wide}\n"), &*format!("\n{wide}")),
            ] {
                let rows = broken(&format!("export API={key}"), width, open, close);
                let shown = screen(&format!("{above}{rows}{below}"));
                assert!(shown.touched, "width {width}");
                assert_hidden(&shown.text, &key[6..], 8);
                assert!(shown.text.starts_with(above));
                assert!(shown.text.ends_with(&below[below.len() - 6..]));
            }
        }
    }
}

#[test]
fn a_key_broken_at_its_hyphens_is_hidden() {
    let shown = screen(&format!(
        "API={}\n{}\n{}",
        "sk-ant-", "api03-Ab3dEf6hIjAb3-", "dEf6hIjAb3dEf6hIjAb3dEf6hIj then"
    ));
    assert_eq!(shown.text, format!("API={HIDDEN} then"));
}

#[test]
fn a_token_longer_than_a_page_is_hidden() {
    let part = |n: usize| "Ab3dEf6hIj_".repeat(n);
    let token = format!("eyJ{}.eyJ{}.{}", part(60), part(200), part(8));
    for width in [40, 80, 200] {
        for (open, close) in [("", ""), ("│ ", " │")] {
            let rows = broken(&format!("jwt {token}"), width, open, close);
            let shown = screen(&format!("before it\n{rows}\n\nafter it"));
            assert!(shown.touched, "width {width}");
            assert_hidden(&shown.text, &token, 12);
            assert!(shown.text.starts_with("before it\n") && shown.text.ends_with("\n\nafter it"));
        }
    }
}

#[test]
fn a_long_token_broken_in_its_first_characters_is_hidden() {
    let part = |n: usize| "Ab3dEf6hIj_".repeat(n);
    let token = format!("eyJ{}.eyJ{}.{}", part(60), part(60), part(8));
    for before in 34..40 {
        let text = format!("{} {token}", "w".repeat(before));
        let shown = screen(&broken(&text, 40, "", ""));
        assert_hidden(&shown.text, &token, 12);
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
        ("{\"access_token\": \"one two\nthree four\nfive\"}", "two"),
        ("{\"access_token\": \"one two\nthree four\nfive\"}", "five"),
        ("password=\"one two\nthree four\nfive\" now", "two"),
        // The name is broken.
        ("the passwor\nd=\"one two\nthree four\nfive\" now", "one"),
        ("the passwor\nd=\"one two\nthree four\nfive\" now", "three"),
        ("a B\nearer abcdefg\nhijklmnopq\nrstuvw and", "hijklm"),
        // A rule takes the name for a value.
        (
            "basic\napi_key =\nplainlookingvalue\nand",
            "plainlookingvalue",
        ),
        ("basic api_key = plainlookingvalue and", "plainlookingvalue"),
        ("Yes basic\n password=\"one\ntwo three\nfour\" run", "three"),
        ("token =\npassword=\"one\ntwo three\nfour\" run", "three"),
        ("a basic token\nBearer abcde\nfghijklmno\npqrst", "fghijk"),
        (
            "basic tool\n--token\nplainlookingvalue",
            "plainlookingvalue",
        ),
        ("password=\"one two\nthree four\nfive\" now", "three"),
        ("password=\"one two\nthree four\nfive\" now", "five"),
    ] {
        let shown = screen(rows);
        assert!(shown.touched);
        assert!(!shown.text.contains(value), "{shown:?}");
    }
}

#[test]
fn what_follows_a_quoted_value_is_shown() {
    for text in [
        "password=\"one two\nthree\" and then\nmore of it",
        "password=\"one two three\" and then\nmore of it",
    ] {
        assert_eq!(
            screen(text).text,
            format!("password=\"{HIDDEN}\" and then\nmore of it")
        );
    }
}

#[test]
fn a_private_key_is_hidden_whatever_part_of_it_is_on_screen() {
    let begin = ["-----BEGIN ", "RSA PRIVATE KEY-----"].concat();
    let end = ["-----END ", "RSA PRIVATE KEY-----"].concat();
    let shown = screen(&format!(
        "a\n│ {begin} │\n│ TUlJRXZnSUJB │\n│ c2hvcnQ= │\n│ {end} │\nb"
    ));
    assert_eq!(shown.text, format!("a\n│ {HIDDEN} │\nb"));
    let shown = screen(&format!("a\n{begin}\nTUlJRXZ\n\nb"));
    assert_eq!(shown.text, format!("a\n{HIDDEN}\n\nb"));
    // The first rows have scrolled away, or the first and the last.
    let body = ["TUlJRXZnSUJBREFOQmdrcWhraUc5dzBCQVFFRkFBU0NCS2d3Z2dTa0FnRUFBb0lC"; 6].join("\n");
    let shown = screen(&format!("{body}\nc2hvcnQ=\n{end}\n$ ls"));
    assert_eq!(shown.text, format!("{HIDDEN}\n$ ls"));
    let shown = screen(&format!("{body}\nc2hvcnQ="));
    assert_eq!(shown.text, HIDDEN);

    let public = "-----BEGIN PUBLIC KEY-----\nabc\n-----END PUBLIC KEY-----\nand on";
    assert_eq!(screen(public).text, public);
}

#[test]
fn ordinary_rows_stay_unchanged() {
    let text = "╭──────────╮\n│ > fix it │\n╰──────────╯\n\n  1. Yes, and Basic is a BASIC word\n  1. Yes, and basic tokens are fine\n  2. No\n한글 문장입니다\ncommit 3f2a1b9 of feat/login\nsrc/main.rs\nCargo.toml\ncrates/goat2-host-terminal/src/terminal/service.rs\nREADME\nfn token() {\n    let session = \"open\";\n}\n";
    let shown = screen(text);
    assert_eq!(shown.text, text);
    assert!(!shown.touched);
    let shown = screen(&format!("before\nAPI={}\n\nafter", key()));
    assert_eq!(shown.text, format!("before\nAPI={HIDDEN}\n\nafter"));
}

#[test]
fn values_the_cli_was_started_with_are_hidden_in_every_form() {
    let value = "correct horse/battery\"staple!";
    let redactor = MirrorRedactor::new([value, "short"]);
    for form in [
        value.to_owned(),
        "correct horse/battery\\\"staple!".to_owned(),
        "correct%20horse%2Fbattery%22staple!".to_owned(),
        "correct+horse%2Fbattery%22staple%21".to_owned(),
    ] {
        let shown = redactor.screen(&format!("got {form} back"));
        assert_eq!(shown.text, format!("got {HIDDEN} back"));
    }
    assert!(!redactor.screen("too short to hide").touched);
    drop(redactor);
    assert!(!screen(value).touched);
}

#[test]
fn values_the_cli_was_started_with_are_hidden_however_they_are_laid_out() {
    let value = "maple+river stone lantern velvet copper meadow";
    let redactor = MirrorRedactor::new([value]);
    let wide = "a row that is wider than all of the others ".repeat(3);
    let compact = value.replace(' ', "");
    for width in 5..60 {
        for (open, close) in [("", ""), ("│ ", " │")] {
            let rows = broken(&format!("say {value} now"), width, open, close);
            let shown = redactor.screen(&format!("{wide}\n{rows}\n{wide}"));
            assert!(shown.touched, "width {width}");
            assert_hidden(&shown.text.replace([' ', '\n', '│'], ""), &compact, 5);
        }
    }
    // Cut off by the program, or by either edge of the screen.
    for (part, shown) in [
        ("say maple+river sto… more", format!("say {HIDDEN}… more")),
        ("say maple+riv", format!("say {HIDDEN}")),
        ("copper meadow\nnext", format!("{HIDDEN}\nnext")),
    ] {
        assert_eq!(redactor.screen(part).text, shown);
    }
    assert!(!redactor.screen("a maple by the river").touched);
}

#[test]
fn a_growing_block_never_shows_the_start_of_a_key() {
    let key = key();
    let (head, tail) = key.split_at(60);
    let text = format!("I will use the key\nAPI={head}\n{tail}\nand then go on\nwith the work.\n");
    let redactor = MirrorRedactor::default();
    let mut longest = 0;
    for end in 0..=text.len() {
        let shown = redactor.growing(&text[..end]);
        assert_hidden(&shown.text, &key, 6);
        longest = longest.max(shown.text.len());
    }
    assert!(longest > "I will use the key\nAPI=".len());
    assert_eq!(
        redactor.screen(&text).text,
        format!("I will use the key\nAPI={HIDDEN}\nand then go on\nwith the work.\n")
    );
}

#[test]
fn a_growing_block_holds_what_is_not_complete() {
    let redactor = MirrorRedactor::new(["first line of it\nsecond line of it"]);
    for unfinished in [
        "ok\npassword=\"one two\nthr".to_owned(),
        "ok\npassword=\"one two\nthree and\nfour and\nfiv".to_owned(),
        ["ok\n-----BEGIN ", "PRIVATE KEY-----\nTUlJRXZ\nshort\n"].concat(),
        "ok\nAuthorization: Bearer\nabc".to_owned(),
        "ok\nfirst line of it\nsecond li\n".to_owned(),
        "ok\nfirst li\n".to_owned(),
    ] {
        let shown = redactor.growing(&unfinished);
        for leaked in [
            "two", "three", "TUl", "short", "abc", "Bearer", "first", "second",
        ] {
            assert!(!shown.text.contains(leaked), "{leaked} in {shown:?}");
        }
        assert!(shown.text.starts_with("ok"), "{shown:?}");
    }
    // Prose comes row by row.
    let shown = redactor.growing("one two\nthree four\nfi");
    assert_eq!(shown.text, "one two\nthree four\n");
}

#[test]
fn links_lose_their_secrets_also_when_encoded() {
    let redactor = MirrorRedactor::default();
    let shown = redactor.link("https://x.example/cb?access_token=abcdef123456&tab=1");
    assert!(shown.touched && !shown.text.contains("abcdef123456"));
    assert!(shown.text.starts_with("https://x.example/cb?access_token="));
    // One secret in sight does not keep another one from being found.
    let inner = "redirect_uri=https%3A%2F%2Fapp.example%2Fcb%3Faccess_token%3Dqwerty987654";
    for query in [
        inner.to_owned(),
        format!("client_secret=abcdef123456&{inner}"),
        format!("next={}", inner.replace('%', "%25")),
    ] {
        let shown = redactor.link(&format!("https://x.example/authorize?{query}"));
        assert_eq!(shown.text, format!("https://x.example/authorize?{HIDDEN}"));
        assert!(shown.touched);
    }

    let key = key().replace('-', "%2D");
    assert_eq!(
        redactor.link(&format!("https://x.example/{key}")).text,
        HIDDEN
    );
    let plain = redactor.link("https://x.example/a%20b?tab=1#top");
    assert_eq!(plain.text, "https://x.example/a%20b?tab=1#top");
    assert!(!plain.touched);
}

#[test]
fn labels_are_redacted_before_they_are_cut() {
    let redactor = MirrorRedactor::default();
    let label = redactor.label(&format!("\x1b[1mUsing {}", key()), 20);
    assert_eq!(label.text, format!("Using {HIDDEN}"));
    assert!(label.touched && !label.clipped);
    let label = redactor.label("abcdefgh", 4);
    assert_eq!((label.text.as_str(), label.clipped), ("abcd…", true));
}

#[test]
fn approve_is_offered_only_for_what_was_shown_in_full() {
    use ApproveHidden as H;
    let plain = view(&approval(Some("cargo test\n  --all ✔\u{fe0f}")));
    assert_eq!(plain.approve_hidden, None);
    assert!(!plain.redaction_touched_command);
    assert_eq!(offered(&plain), [true, true, true]);
    // An edit that its question describes.
    assert_eq!(view(&approval(None)).approve_hidden, None);

    let mut unread = approval(None);
    unread.subject = PromptSubject::Unknown;
    let mut cut_short = approval(None);
    cut_short.subject = PromptSubject::Command {
        text: "cargo test".into(),
        complete: false,
    };
    let mut nothing = approval(None);
    nothing.question = " ".into();
    let mut in_question = approval(None);
    in_question.question = format!("Send {}?", key());
    let wrapped = format!("export API={}\n{}", &key()[..60], &key()[60..]);
    let with_key = format!("echo {}", key());
    let long = "a ".repeat(MAX_COMMAND_CHARS);
    let mut cases = vec![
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
        (approval(Some("  ")), H::Missing, false),
        (nothing, H::Missing, false),
        (unread, H::Missing, false),
    ];
    for unseen in "\u{2066}\u{3164}\u{115f}\u{1160}\u{ffa0}\u{2800}\u{34f}\u{206a}\u{2065}\u{e0041}\u{e0100}\u{2028}\u{180b}\u{fe0f}\u{200d}".chars() {
        let command = format!("ls a{unseen}b");
        cases.push((approval(Some(&command)), H::Disguised, false));
    }
    for (mut content, reason, touched) in cases {
        for kind in [PromptKind::Approval, PromptKind::Question] {
            content.kind = kind;
            let view = view(&content);
            assert_eq!(view.approve_hidden, Some(reason), "{view:?}");
            assert_eq!(view.redaction_touched_command, touched, "{view:?}");
            assert_eq!(offered(&view), [false, false, true]);
            assert!(!format!("{view:?}").contains(&key()[..20]));
        }
    }
}

#[test]
fn an_option_with_a_hidden_part_is_not_offered() {
    let mut content = approval(Some("ls"));
    content.options[0].label = format!("Yes, always allow {}", key());
    let view = view(&content);
    assert_eq!(offered(&view), [false, true, true]);
    assert_eq!(view.options[0].label, format!("Yes, always allow {HIDDEN}"));
}

#[test]
fn a_growing_block_takes_any_text_before_a_secret() {
    // Not the key of the other tests: known values are registered for the whole process.
    let key = ["sk", "-ant-", "api03-", &"Zq7Rk2Wm9T".repeat(9)].concat();
    let redactor = MirrorRedactor::new([key.as_str()]);
    let begin = ["-----BEGIN ", "PRIVATE KEY-----"].concat();
    for before in [
        "密钥：",
        "토큰은",
        "“",
        "• ",
        "•",
        "\u{a0}",
        "│",
        "é",
        "a ",
        "",
    ] {
        for text in [
            format!("한글\n{before}{}\n{}\n끝 부분", &key[..40], &key[40..]),
            format!("한글\n{before}{begin}\nTUlJRXZ\n끝"),
        ] {
            for end in (0..=text.len()).filter(|end| text.is_char_boundary(*end)) {
                let shown = redactor.growing(&text[..end]);
                assert_hidden(&shown.text, &key, 8);
                assert!(!shown.text.contains("TUlJRXZ"));
            }
        }
    }
}

#[test]
fn a_part_of_a_known_value_is_hidden_wherever_it_stands() {
    // The first rows have scrolled away under a row that stays.
    let value = "Qm9va21hcmtzIGFyZSBub3Qgc2VjcmV0cw-violet-harbor-lantern-0042-meadow-Copper-Kettle-9981-stone-Bridge-winter";
    let redactor = MirrorRedactor::new([value]);
    for above in [
        " Agent CLI ~/work/app main",
        "──────────",
        "… 12 more rows up",
    ] {
        for from in [10, 40, 60, value.len() - 9] {
            let shown = redactor.screen(&format!("{above}\n{}\nmore text", &value[from..]));
            assert_eq!(shown.text, format!("{above}\n{HIDDEN}\nmore text"));
        }
    }
    // Two columns: no row is followed by its own rest.
    let rows = [
        format!("│ {} │ first note  │", &value[..57]),
        format!("│ {} │ second note │", &value[57..]),
    ];
    let shown = redactor.screen(&rows.join("\n"));
    assert_hidden(&shown.text, value, 6);
    assert!(shown.text.contains("first note") && shown.text.contains("second note"));
}

#[test]
fn a_block_without_its_end_does_not_cover_the_next_one() {
    let certificate = ["-----BEGIN ", "CERTIFICATE-----"].concat();
    let begin = ["-----BEGIN ", "EC PRIVATE KEY-----"].concat();
    let end = ["-----END ", "EC PRIVATE KEY-----"].concat();
    let shown = screen(&format!(
        "1 {certificate}\n2 TUlJQ2Vy\n… +18 lines\n\n21 {begin}\n22 TUhjQ0FR\n23 RUVJTTB2\n24 {end}\n25"
    ));
    assert_eq!(
        shown.text,
        format!("1 {certificate}\n2 TUlJQ2Vy\n… +18 lines\n\n21 {HIDDEN}\n25")
    );
}

#[test]
fn the_middle_of_a_numbered_private_key_is_hidden() {
    let row = "TUlJRXZnSUJBREFOQmdrcWhraUc5dzBCQVFFRkFBU0NCS2d3Z2dTa0FnRUFBb0lC";
    for gap in [" ", " │ ", ": ", "→"] {
        let rows: Vec<String> = (11..40).map(|n| format!("  {n}{gap}{row}")).collect();
        let shown = screen(&rows.join("\n"));
        assert_eq!(shown.text, HIDDEN, "{gap:?}");
    }
}

#[test]
fn a_token_too_long_to_look_through_is_hidden_whole() {
    // No dots, so no rule finds it, and dashes, so it is no base64 either.
    let row = format!("eyJ{}", "-aB3dE".repeat(14));
    let rows = vec![row.as_str(); 400].join("\n");
    let shown = screen(&format!("the token eyJ-aB3\n{rows}\n\nand more"));
    assert!(!shown.text.contains("aB3dE"));
    assert!(shown.text.starts_with("the token") && shown.text.ends_with("\n\nand more"));
    // A short one stays what it is.
    let short = "the word eyJust\nand more";
    assert_eq!(screen(short).text, short);
}

#[test]
fn a_dot_before_a_long_token_is_not_one_of_its_dots() {
    let token = [
        "eyJ",
        &"hbGc1O".repeat(6),
        ".eyJ",
        &"zdWI1O".repeat(80),
        ".",
        &"c2lnN2".repeat(8),
    ]
    .concat();
    for before in [
        "see src/main.rs and a.b ",
        "open https://app.login.example/cb?next=1&state=",
    ] {
        let text = format!("{before}{token} for more");
        let rows: Vec<String> = text
            .as_bytes()
            .chunks(60)
            .map(|row| String::from_utf8_lossy(row).into_owned())
            .collect();
        let shown = screen(&rows.join("\n"));
        assert_hidden(&shown.text, &token, 10);
        assert!(shown.text.starts_with(before.split(' ').next().unwrap()));
    }
}

#[test]
fn a_plain_looking_row_of_a_secret_does_not_release_the_rows_above() {
    let start = ["github", "_pat_fY907Hy"].concat();
    let shown = MirrorRedactor::default().growing(&format!("check it\n{start}\ngmoohudmmwsa\n"));
    assert_eq!(shown.text, "check it\n");
    let words = "one\ntwo\nthree\n";
    assert_eq!(MirrorRedactor::default().growing(words).text, words);
}

/// Rows of base64 as in the middle of a private key, all different.
fn key_rows(count: usize) -> Vec<String> {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut seed = 7_u32;
    let mut row = || {
        (0..64)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                char::from(CHARS[(seed >> 16) as usize % CHARS.len()])
            })
            .collect::<String>()
    };
    (0..count).map(|_| row()).collect()
}

#[test]
fn text_that_is_not_drawn_is_hidden_whole() {
    let redactor = MirrorRedactor::default();
    let secret = ["ghp", "_7rT2mXv9LpK4sWz8NqB6yHd1JfG3aEu5RtY0"].concat();
    let (head, tail) = secret.split_at(12);
    for change in [
        "\x1b[C",
        "\x1b[2D",
        "\x1b[15G",
        "\x1b[5;1H",
        "\x1b[A",
        "\x1b[4P",
        "\x1b[@",
        "\x1b[3b",
        "\x1b[u",
        "\x1bM",
        "\x1b8",
        "\u{9b}C",
        "\x08",
    ] {
        for raw in [
            format!("tok {head}{change}{tail} end"),
            format!("some{change}words"),
        ] {
            for shown in [
                redactor.screen(&raw),
                redactor.growing(&format!("{raw}\n")),
                redactor.link(&raw),
            ] {
                assert_eq!((shown.text.as_str(), shown.touched), (HIDDEN, true));
            }
        }
    }
    // Nothing stands beside these.
    assert_eq!(
        screen("\x1b[2J\x1b[Hall of it\n\x1b[5;1H").text,
        "all of it\n"
    );
    // The command is not read either.
    let view = view(&approval(Some("echo safe\x1b[4Drm")));
    assert_eq!(view.approve_hidden, Some(ApproveHidden::Disguised));
}

#[test]
fn a_marker_that_is_still_growing_or_wrapped_does_not_show_the_key() {
    let certificate = ["-----BEGIN ", "CERTIFICATE-----"].concat();
    let end = ["-----END ", "RSA PRIVATE KEY-----"].concat();
    let rows = key_rows(3);
    for gap in ["", " │ ", ": ", " + "] {
        for above in ["", "Read key.pem\n\n", &format!("{certificate}\n")] {
            for width in [14, 20, 24, 31, 90] {
                let mut text = above.to_owned();
                for (n, line) in rows.iter().chain([&end, &"done".to_owned()]).enumerate() {
                    for (at, part) in line.as_bytes().chunks(width).enumerate() {
                        let part = std::str::from_utf8(part).unwrap();
                        text += &match (gap, at) {
                            ("", _) => format!("{part}\n"),
                            (_, 0) => format!("{:4}{gap}{part}\n", n + 95),
                            _ => format!("    {:len$}{part}\n", "", len = gap.chars().count()),
                        };
                    }
                }
                for to in (0..=text.len()).filter(|to| text.is_char_boundary(*to)) {
                    let shown = MirrorRedactor::default().growing(&text[..to]).text;
                    for row in &rows {
                        assert_hidden(&shown.replace([' ', '\n', '│'], ""), row, 13);
                    }
                }
                let shown = screen(&text).text;
                assert_hidden(&shown.replace([' ', '\n', '│'], ""), &rows[1], 13);
                assert!(shown.trim_end().ends_with("done"), "{shown}");
            }
        }
    }
}

#[test]
fn a_shortened_certificate_does_not_show_the_end_of_a_key() {
    let certificate = ["-----BEGIN ", "CERTIFICATE-----"].concat();
    let end = ["-----END ", "PRIVATE KEY-----"].concat();
    let rows = key_rows(4);
    for count in 1..=3 {
        let text = format!(
            "{certificate}\n{}\n… +60 lines\n{}\n{end}\nmore",
            rows[3],
            rows[..count].join("\n")
        );
        let shown = screen(&text);
        assert!(shown.touched);
        for row in &rows[..count] {
            assert_hidden(&shown.text, row, 8);
        }
        assert!(shown.text.ends_with("\nmore"));
    }
    let whole = format!(
        "{certificate}\n{}\n{}",
        rows[0],
        certificate.replace("BEGIN", "END")
    );
    assert_eq!(screen(&whole).text, whole);
}

#[test]
fn growing_numbered_key_rows_are_held_back() {
    let rows = key_rows(6);
    for gap in [" ", " │ ", ": ", "→", " +", " - "] {
        let mut text = String::from("Read key.pem\n");
        for (n, row) in rows.iter().enumerate() {
            text += &format!("  {}{gap}{row}\n", n + 11);
            let shown = MirrorRedactor::default().growing(&text);
            for row in &rows {
                assert_hidden(&shown.text, row, 8);
            }
        }
        assert_hidden(&screen(&text).text, &rows[2], 8);
    }
}

#[test]
fn characters_of_uncertain_width_do_not_end_a_wrapped_secret() {
    let token = [
        "eyJ",
        "hbGciOiJIUzI1NiJ9",
        ".eyJzdWIiOiJRN3JUMm1YdjlMcEs0c1d6OE5jQjZ5SGQxSmZHM2FFdTVSdFkifQ",
        ".Zk3nP8vQ1xW6mB4tR9yL2cH7dS5gJ0aF",
    ]
    .concat();
    let decomposed = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}";
    // With the cells a terminal gives them.
    for (word, cells) in [
        (decomposed, 4),
        ("e\u{301}te\u{301}", 3),
        ("👩\u{200d}💻", 2),
        ("👍🏽", 2),
        ("한글", 4),
        ("✅", 2),
    ] {
        for secret in [&token, &key()] {
            for width in [24, 30, 41] {
                let first = width - cells - 5;
                let mut rows = vec![format!("{word} key {}", &secret[..first])];
                let rest = format!("{} and go on", &secret[first..]);
                rows.extend(
                    rest.as_bytes()
                        .chunks(width)
                        .map(|row| String::from_utf8_lossy(row).into_owned()),
                );
                let text = rows.join("\n");
                assert_hidden(&screen(&text).text, secret, 10);
                assert_hidden(&MirrorRedactor::default().growing(&text).text, secret, 10);
            }
        }
    }
}

#[test]
fn a_numbered_list_of_names_is_not_a_key() {
    let rows: Vec<String> = (1..=10)
        .map(|n| format!("{n}: AbstractSingletonProxyFactoryBean{n}"))
        .collect();
    let text = rows.join("\n");
    assert_eq!(screen(&text).text, text);
}

#[test]
fn a_secret_under_a_prefix_that_every_row_repeats_is_hidden() {
    let token = [
        "eyJ",
        "bHB8zwZruma5fhbGciOiJIUzI1NiJ9",
        ".eyJ",
        &"FiTLtwHmChZdq7".repeat(9),
        ".9f4Ilud6dOStcpInq3kW8vB2xR5",
    ]
    .concat();
    let known = "Tm9-harbor-Violet-0042-meadow-Copper-9981-stone-Bridge-winter-kettle";
    let redactor = MirrorRedactor::new([known]);
    for prefix in ["> ", "> > ", "# ", "+ ", "- ", "// ", "• ", "│ > "] {
        for secret in [&token, &key(), known] {
            for width in [18, 40, 78] {
                let text = format!("the key is {secret} and so on");
                let rows: Vec<String> = text
                    .as_bytes()
                    .chunks(width)
                    .map(|row| format!("{prefix}{}", String::from_utf8_lossy(row)))
                    .collect();
                let text = format!("{prefix}From the notes:\n{}\n", rows.join("\n"));
                for shown in [redactor.screen(&text), redactor.growing(&text)] {
                    let shown = shown
                        .text
                        .replace(['\n', ' ', '>', '#', '+', '-', '/', '•', '│'], "");
                    assert_hidden(&shown, &secret.replace('-', ""), 10);
                }
            }
        }
    }
    let quote = "> some words\n>\n> - and more\n# of them";
    assert_eq!(screen(quote).text, quote);
}

#[test]
fn a_key_with_an_empty_row_before_its_data_is_hidden_without_its_end() {
    let rows = key_rows(3);
    for (label, header) in [
        ("PGP PRIVATE KEY BLOCK", ""),
        ("PGP PRIVATE KEY BLOCK", "Version: Example 1\n"),
        (
            "RSA PRIVATE KEY",
            "Proc-Type: 4,ENCRYPTED\nDEK-Info: AES-256-CBC,00FF\n",
        ),
    ] {
        for count in 1..=3 {
            let begin = ["-----BEGIN ", label, "-----"].concat();
            let data = rows[..count].join("\n");
            let text = format!("$ head key\n{begin}\n{header}\n{data}\n\nand more");
            let shown = screen(&text);
            assert_eq!(shown.text, format!("$ head key\n{HIDDEN}\n\nand more"));
        }
    }
}

#[test]
fn key_rows_with_two_line_numbers_are_hidden() {
    let rows: Vec<String> = key_rows(6)
        .iter()
        .enumerate()
        .map(|(n, row)| format!("  {}  {} + {row}", n + 11, n + 12))
        .collect();
    let text = rows.join("\n") + "\n";
    assert_eq!(screen(&text).text.trim_end(), HIDDEN);
    assert_eq!(MirrorRedactor::default().growing(&text).text, "");
}

#[test]
fn a_command_with_a_space_that_is_none_cannot_be_approved() {
    for space in ["\u{a0}", "\u{3000}", "\u{2003}"] {
        let shown = view(&approval(Some(&format!("cp a{space}b c"))));
        assert_eq!(shown.approve_hidden, Some(ApproveHidden::Disguised));
    }
}

#[test]
fn a_second_shape_inside_a_long_token_does_not_show_its_start() {
    // The part after the hyphen looks like a token of its own, and it is broken as well.
    let token = [
        "eyJ",
        "aK6hcqfCUG8ftsrA6sOa963eFgAJDSUr",
        ".eyJ",
        &"IH0oP3FGBa".repeat(48),
        "-hf",
        "_glmXzApQO3dXFwYLBOp9wRrkDlyvX3",
        &"AMEeWK0P54".repeat(8),
        ".agxJ3eRefO5vRmfbh6NMNv8C1",
    ]
    .concat();
    for width in 40..60 {
        for prefix in ["", "- "] {
            let rows = broken(&token, width, prefix, "");
            let shown = screen(&format!("{prefix}to a cargo\n{rows}\n"));
            assert_hidden(&shown.text, &token, 10);
        }
    }
}

#[test]
fn commands_that_name_key_markers_are_read() {
    let begin = "-----BEGIN";
    let end = ["-----END ", "PRIVATE KEY-----"].concat();
    for command in [
        format!("sed -n '/{begin}/,/{end}/p' bundle.pem > key.pem"),
        format!(
            "awk '/{begin}/,/{}/' bundle.pem",
            end.replace("KEY-----", "KEY")
        ),
        format!("sed '/{begin}/,/-----END.*PRIVATE KEY/d' bundle.pem"),
        format!("grep -v -e '{begin}' -e '{end}' key.pem | base64 -d"),
        format!("{end}{begin}{end}{begin}{begin}{end}"),
    ] {
        let _ = MirrorRedactor::default().growing(&command);
        let shown = view(&approval(Some(&command)));
        assert_eq!(shown.approve_hidden, Some(ApproveHidden::Redacted));
    }
}

#[test]
fn a_secret_in_a_diff_whose_marks_touch_the_text_is_hidden() {
    let token = [
        "eyJ",
        "t220sbHB8zwZruma5fhbGciOiJIUzI1NiJ9",
        ".eyJ",
        &"stS2JzgeFiTLtwHmChZd".repeat(7),
        ".n7yLm56Dx3A69f4Ilud6dOStcpInq",
    ]
    .concat();
    let known = "Tm9-harbor-Violet-0042-meadow-Copper-9981-stone-Bridge";
    let redactor = MirrorRedactor::new([known]);
    for (first, below) in [
        ("  2 +", "    +"),
        ("  2 -", "    -"),
        (">", ">"),
        ("-", "-"),
        ("+", "+"),
        (">>", ">>"),
    ] {
        for name in [
            "",
            "SERVICE_LINK=",
            "const db = createClient(url, \"",
            "token: ",
        ] {
            for secret in [&token, &key(), known] {
                for width in [26, 40, 75, 400] {
                    let text = format!("{name}{secret}");
                    let rows: Vec<&str> = text
                        .as_bytes()
                        .chunks(width)
                        .map(|row| std::str::from_utf8(row).unwrap())
                        .collect();
                    let text = format!("{first}{}\n", rows.join(&format!("\n{below}")));
                    for shown in [redactor.screen(&text), redactor.growing(&text)] {
                        let shown = shown.text.replace(['\n', ' ', '>', '+', '-'], "");
                        assert_hidden(&shown, &secret.replace('-', ""), 10);
                    }
                }
            }
        }
    }
    let diff = "  2 -let a = 1;\n  2 +let a = 2;\n    +let b = 3;\n-p\n-x --token";
    assert_eq!(screen(diff).text, diff);
    // The mark belongs to the flag that names the value.
    assert!(
        !screen("-token plumorchard\n-x")
            .text
            .contains("plumorchard")
    );
}

#[test]
fn a_known_value_with_marks_in_it_is_hidden_in_every_layout() {
    let value = "tulip + Zx9 + h77 + ab1";
    let shown = MirrorRedactor::new([value]).screen("say tulip + Zx9 \n+ h77 + ab1 now");
    assert_eq!(shown.text, format!("say {HIDDEN} now"));
    let value = "- plum one\n- kiwi two\n- fig three";
    let shown =
        MirrorRedactor::new([value]).screen("│ - plum one  │\n│ - kiwi two  │\n│ - fig three │\n");
    for part in ["plum", "kiwi", "three"] {
        assert!(!shown.text.contains(part), "{}", shown.text);
    }
}

#[test]
fn rows_that_start_with_a_hyphen_of_the_secret_are_not_a_gutter() {
    let tail = "Sl33LA2XiSIEtWNvq19nVo7g7BiJ8lgxyRjobYKTKiL3IkDj";
    let shown = screen(&format!("the key is {}\n-ant-api03-MH\n-{tail} and", "sk"));
    assert_hidden(&shown.text, tail, 8);
    let shown = screen(&format!(
        "2 +the key is {}\n  +-ant-api03-MH\n  +-{tail} and",
        "sk"
    ));
    assert_hidden(&shown.text, tail, 8);
    // A shell goes on after a backslash.
    let value = "plum-Zx9-orchard-h77-violet";
    let shown = MirrorRedactor::new([value]).screen("say plum-Zx9-or\\\nchard-h7\\\n7-violet now");
    assert_eq!(shown.text, format!("say {HIDDEN} now"));
}
