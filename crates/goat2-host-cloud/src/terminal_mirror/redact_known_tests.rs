//! Values the CLI was started with beside other secrets, and private key markers that the terminal breaks.

use super::redact::*;
use super::redact_tests::*;

#[test]
fn a_known_value_does_not_take_the_start_of_another_secret() {
    let pat = |rest: &str| ["github", "_pat_11", rest].concat();
    let jwt = |rest: &str| ["eyJ", "hbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3", rest].concat();
    let url = |rest: &str| ["postgres://postgres:", rest, ":5432/app"].concat();
    let ant = |rest: &str| ["sk", "-ant-api03-", rest].concat();
    let google = |rest: &str| ["AI", "zaSy4tR9yL2c", rest].concat();
    for (known, other, rest) in [
        (
            pat("MADEUPAA0aaaaBBBBcc_1111122222333334444455555"),
            pat("OTHERUPB0zzzzYYYYxx_9999988888777776666644444"),
            "OTHERUPB0zzzzYYYYxx_99999",
        ),
        (
            jwt("ODkwIn0.OldSignatureAAAAbbbbCCCCddddEEEE"),
            jwt("M2MDB9.NewSignatureZZZZyyyyXXXXwwwwVVVV"),
            "NewSignatureZZZZyyyy",
        ),
        (
            url("firstMadeUp1@db.example.com"),
            url("otherMadeUp2@db2.example.com"),
            "otherMadeUp2",
        ),
        (
            ant("Tm9harborViolet0042meadowCopper9981stone"),
            ant("Qk7lanternMaple5513riverSilver2207cedar"),
            "Qk7lanternMaple5513",
        ),
        (
            google("Harbor42Violet77MeadowQ55Kettle"),
            google("Lantern13Maple55RiverZW88Bridge"),
            "Lantern13Maple55",
        ),
    ] {
        let redactor = MirrorRedactor::new([known.as_str()]);
        for text in [
            format!("it is {other} ok"),
            format!("old {known} new {other} ok"),
            format!("old {known}\nnew {other}\nok"),
        ] {
            for width in [14, 23, 40, 80] {
                for prefix in ["", "> ", "+"] {
                    let rows = broken(&text.replace('\n', " "), width, prefix, "");
                    for text in [text.clone(), rows] {
                        for shown in [redactor.screen(&text), redactor.growing(&text)] {
                            let shown = shown.text.replace(['\n', ' ', '>', '+'], "");
                            assert_hidden(&shown, rest, 8);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_known_value_that_wraps_does_not_make_its_row_look_wider() {
    let known = "xgul9OFW2DvTMqvwTSO84Aey";
    let google = ["AI", "zat8\n* XoAGnkTanqdW5GQ\n* s0QzDtXnK281cv4\n* l1m"].concat();
    let shown = MirrorRedactor::new([known]).screen(&format!(
        "* --password \"xgu\n* l9OFW2DvTMqvwTS\n* O84Aey\"; {google}"
    ));
    for part in ["XoAGnk", "s0QzDt", "l1m", "9OFW2D"] {
        assert!(!shown.text.contains(part), "{}", shown.text);
    }
    let known = "Kc7harborViolet0042meadowCopper9981stoneBridge55winterKettle31";
    let token = [
        "eyJ",
        "hbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0",
        ".CCCDDDDEEEEFFFFGGGGHHHHIIIIJJJJKKKKLLLLMMMM",
    ]
    .concat();
    let command = format!(
        "docker run --rm --name web-preview -e NODE_ENV=dev -e CLOUD_API_KEY={known} -e DEPLOY_JWT={token} image:latest"
    );
    let redactor = MirrorRedactor::new([known]);
    for width in 30..100 {
        let shown = redactor.screen(&broken(&command, width, "", "")).text;
        let shown = shown.replace(['\n', ' '], "");
        assert_hidden(&shown, &token, 10);
        assert_hidden(&shown, known, 8);
    }
}

#[test]
fn a_known_value_that_is_a_plain_word_leaves_the_other_rules_alone() {
    // Words that no other test has: known values are registered for the whole process.
    let redactor = MirrorRedactor::new(["mariadbx", "kiwi_password"]);
    let shown = redactor.screen(
        "open mariadbx://admin:Pf5Jv0XeHs3Dq6Yc1@db.example/app\nkiwi_password=Zt4Rb8WnKq7Lm2Vx9 now",
    );
    assert!(
        !shown.text.contains("Pf5Jv0") && !shown.text.contains("Zt4Rb8"),
        "{}",
        shown.text
    );
}

#[test]
fn a_command_with_a_broken_marker_is_shown_as_it_is() {
    for command in ["echo a -\n----END; touch b", "echo -----BEG\nIN x"] {
        let shown = view(&approval(Some(command)));
        assert_eq!(shown.command.as_deref(), Some(command));
        assert_eq!(shown.approve_hidden, None);
    }
}

#[test]
fn the_fields_after_a_header_are_shown() {
    let value = "Zt4Rb8WnKq7Lm2Vx9Pf5Jv0XeHs3Dq6Yc1";
    for (mark, header) in [
        ("> ", format!("Authorization: Bearer {value}")),
        ("< ", format!("set-cookie: sid={value}; Path=/")),
        ("", format!("Cookie: a=1; sid={value}")),
        ("+", format!("Authorization: Bearer {value}")),
    ] {
        let text =
            format!("{mark}{header}\n{mark}Content-Type: application/json\n{mark}Accept: */*");
        let shown = screen(&text).text;
        assert!(!shown.contains(&value[..8]), "{shown}");
        assert!(
            shown.ends_with(&format!(
                "\n{mark}Content-Type: application/json\n{mark}Accept: */*"
            )),
            "{shown}"
        );
    }
}

#[test]
fn a_growing_address_waits_for_the_end_of_its_password() {
    let redactor = MirrorRedactor::default();
    for text in [
        "go to\n- postgres://admin:\nhorsehorsestapleb\natterysecretcorre\nct@db.example/app\nand more of it\n",
        "go to\n- postgres:\n//admin:horse\nhorsestapleb\natterysecretcorre\nct@db.example/app\nand more of it\n",
    ] {
        for end in 0..=text.len() {
            let shown = redactor.growing(&text[..end]).text;
            assert!(
                !shown.contains("horse") && !shown.contains("attery"),
                "{shown}"
            );
        }
        let shown = redactor.growing(text).text;
        assert!(shown.contains("more of it"), "{shown}");
    }
    let digits =
        "go to\npostgres://admin:2024\nhorsehorses\ntaplebatter\nysecretcorr\nect@db.example/app\n";
    for end in 0..=digits.len() {
        let shown = redactor.growing(&digits[..end]).text;
        assert!(
            !shown.contains("horse") && !shown.contains("2024"),
            "{shown}"
        );
    }
    let port = "see http://localhost:8080\nand then stop\n";
    assert_eq!(redactor.growing(port).text, port);
}

#[test]
fn what_is_held_back_still_tells_what_is_hidden() {
    let value = "Pf5Jv0XeHs3Dq6Yc1Zt4Rb8";
    let redactor = MirrorRedactor::default();
    for text in [
        format!(
            "$ mysqldump --password \"{value}\" app > /tmp/out.sql && curl -s http://localhost:8080/health 2>&1"
        ),
        format!(
            "DATABASE_URL=postgres://app:{value}@db.example/app\nAPP_URL=http://localhost:3000\nready\nnow"
        ),
        format!(
            "the key is {} see http://localhost:3000",
            ["gh", "p_", value, value].concat()
        ),
        format!("curl -H 'Authorization: Bearer {value}' https://app.example:8443"),
    ] {
        for width in [16, 17, 19, 22, 26, 32, 41] {
            let rows: Vec<String> = text
                .split('\n')
                .map(|line| broken(line, width, "", "").replace(" \n", "\n"))
                .collect();
            let rows = rows.join("\n") + "\n";
            for end in 0..=rows.len() {
                let shown = redactor.growing(&rows[..end]).text;
                assert_hidden(&shown.replace(['\n', ' '], ""), value, 8);
            }
        }
    }
}

#[test]
fn a_plain_word_that_another_mirror_was_started_with_leaves_the_rules_alone() {
    // Known values are registered for the whole process.
    let _other = MirrorRedactor::new(["cockroachx"]);
    let text = "connecting to cockroachx://app:Pf5Jv0XeHs3Dq6Yc1@db.example/app";
    for redactor in [
        MirrorRedactor::default(),
        MirrorRedactor::new(["plumkettleorchard"]),
    ] {
        for shown in [
            redactor.screen(text),
            redactor.growing(&format!("{text}\n")),
        ] {
            assert!(!shown.text.contains("Pf5Jv0"), "{}", shown.text);
        }
    }
}

#[test]
fn a_request_with_its_first_line_shows_the_fields_after_its_header() {
    let value = "Zt4Rb8WnKq7Lm2Vx9Pf5Jv0XeHs3Dq6Yc1";
    let text = format!(
        "> GET /v1 HTTP/1.1\n> Authorization: Bearer {value}\n> Host: api.example.com\n> Accept: */*"
    );
    assert_eq!(
        screen(&text).text,
        text.replace(&format!("Bearer {value}"), HIDDEN)
    );
}

#[test]
fn a_live_value_in_a_name_leaves_every_rule_its_context() {
    // Words that no other test has: known values are registered for the whole process.
    let _other = MirrorRedactor::new(["mango-password", "mango_token", "mangodb"]);
    let value = "Pf5Jv0XeHs3Dq6Yc1Zt4Rb8";
    let options = "Options=x-".repeat(14);
    for text in [
        format!("login --user app --auth basic --mango-password {value} https://registry.example"),
        format!("auth=basic mango_token={value}"),
        format!("basic mango_token = {value}"),
        format!("Bearer mango_token={value}"),
        format!("{{\"mango_token\":\"Server=db.example;mango_token=ab1;{options};Key={value}\"}}"),
        format!("{} mango_token=ab12cd34.{value}.xy", "x".repeat(109)),
    ] {
        for redactor in [
            MirrorRedactor::default(),
            MirrorRedactor::new(["mango_token", "mango-password"]),
        ] {
            let command = PromptView::of(&approval(Some(&text)), &redactor).command;
            for shown in [
                redactor.screen(&text).text,
                redactor.growing(&format!("{text}\n")).text,
                redactor.label(&text, 1000).text,
                command.unwrap(),
            ] {
                assert_hidden(&shown, value, 8);
            }
        }
    }
    for query in [
        format!("dsn=mangodb%3A%2F%2Fmangodb%3A{value}%40db.example%2Fapp"),
        format!("next=%2Fcb%3Fuser%3Da%26mango_token%3D{value}"),
    ] {
        let link = format!("https://console.example/sql?{query}");
        let shown = MirrorRedactor::default().link(&link);
        assert_eq!(shown.text, format!("https://console.example/sql?{HIDDEN}"));
    }
}

#[test]
fn a_growing_address_that_breaks_between_its_slashes_waits_too() {
    let redactor = MirrorRedactor::default();
    // A path below an empty row is no address.
    assert_eq!(redactor.growing("\n/usr and\n").text, "\n/usr and\n");
    for prefix in ["", "> ", "+", "│ "] {
        let rows = [
            "go to",
            "- postgres:/",
            "/admin:horse",
            "horsestapleb",
            "atterysecretcorre",
            "ct@db.example/app",
            "and more of it",
        ];
        let text: String = rows.iter().map(|row| format!("{prefix}{row}\n")).collect();
        for end in (0..=text.len()).filter(|end| text.is_char_boundary(*end)) {
            let shown = redactor.growing(&text[..end]).text;
            assert!(
                !shown.contains("horse") && !shown.contains("attery"),
                "{shown}"
            );
        }
        let shown = redactor.growing(&text).text;
        assert!(shown.contains("more of it"), "{shown}");
    }
}
