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
    let port = "see http://localhost:8080\nthen\nstop\n";
    assert_eq!(redactor.growing(port).text, port);
}
