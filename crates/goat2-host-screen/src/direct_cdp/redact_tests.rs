use super::*;
use crate::direct_cdp::dynamic_secrets::{DynamicSecretRedactor, DynamicSecrets};
use crate::direct_cdp::redact::redact_screenshot::FrameSecrets;

fn cleaned(text: &str, secrets: &DynamicSecrets) -> String {
    clean(text, DynamicSecretRedactor::strict(secrets).as_ref(), false)
}

fn matches(text: &str, secrets: &DynamicSecrets) -> bool {
    matches_secret(text, &FrameSecrets::new(secrets))
}

#[test]
fn short_secret_in_text_and_screenshot() {
    for secret in ["x", "ab", "abc", "abcdefgh"] {
        let secrets = DynamicSecrets::of_values(&[secret]);
        let text = format!("Your PIN is {secret}!");
        assert_eq!(cleaned(&text, &secrets), "Your PIN is [REDACTED]!");
        let frame = CollectedFrame {
            texts: vec![CollectedText {
                index: 1,
                text,
                at: Some((0.0, 0.0, 10.0)),
                masked_by_css: false,
            }],
            ..Default::default()
        };
        assert_eq!(decide_screenshot_frame(&frame, &secrets).mask, vec![1]);
    }
    assert_eq!(
        cleaned("about", &DynamicSecrets::of_values(&["ab"])),
        "about"
    );
    assert!(!matches("about", &DynamicSecrets::of_values(&["ab"])));
    // A blank value masks nothing: it would only shred the spacing of every text run.
    assert_eq!(
        cleaned("x . . y", &DynamicSecrets::of_values(&[" "])),
        "x . . y"
    );
    assert!(!matches("x . . y", &DynamicSecrets::of_values(&[" "])));
}
#[test]
fn sensitive_subframes_are_omitted() {
    let raw = json!({"frames":[{"frameId":"main","parentFrameId":null},{"frameId":"child","parentFrameId":"main","url":"https://login.example.org/"}],"elements":[{"frameId":"child","backendNodeId":2,"role":"text","text":"private"}]});
    let (out, _) =
        finalize_observation(&raw, &ObserveLimits::default(), &DynamicSecrets::default());
    assert_eq!(out["frames"][1]["omitted"], "cross_origin");
    assert!(out["elements"].as_array().unwrap().is_empty());
}
#[test]
fn malformed_observation_never_echoes_unvalidated_fields() {
    let raw = json!({"ref":{"threadId":"safe", "tabId":"safe", "generation":1, "extra":"raw-secret"},"surfaceGeneration":{"value":"raw-secret"},"frames":[{"frameId":"main","parentFrameId":{"value":"raw-secret"}}],"elements":[{"frameId":"main","backendNodeId":1,"role":"button","states":["raw-secret"],"bounds":{"x":"raw-secret"},"field":{"kind":"raw-secret","filled":"raw-secret"}}]});
    let (out, _) =
        finalize_observation(&raw, &ObserveLimits::default(), &DynamicSecrets::default());
    assert!(!out.to_string().contains("raw-secret"), "{out}");
}

#[test]
fn encoded_filled_secret_is_masked() {
    let frame = CollectedFrame {
        texts: vec![CollectedText {
            index: 1,
            text: "hello%20world".into(),
            at: Some((0.0, 0.0, 10.0)),
            masked_by_css: false,
        }],
        ..Default::default()
    };
    assert_eq!(
        decide_screenshot_frame(&frame, &DynamicSecrets::of_values(&["hello world"])).mask,
        vec![1]
    );
}
#[test]
fn an_instruction_not_to_write_a_secret_does_not_make_an_empty_field_one() {
    let field = |placeholder: &str, value: Option<&str>| FieldDescriptor {
        type_: Some("text".into()),
        placeholder: Some(placeholder.into()),
        value: value.map(str::to_owned),
        ..Default::default()
    };
    for hint in [
        "현관 비밀번호는 여기 적지 마세요",
        "비밀번호를 입력하지 마세요",
        "패스코드는 여기 적지 마세요",
        "카드번호는 메모에 남기지 말아 주세요",
        "Do not write passwords here",
        "Please don’t enter your card number in the notes",
    ] {
        assert!(!is_sensitive_field(&field(hint, Some(""))), "{hint}");
        assert!(is_sensitive_field(&field(hint, Some("1234*"))), "{hint}");
        assert!(is_sensitive_field(&field(hint, None)), "{hint}");
        for sensitive in [
            FieldDescriptor {
                type_: Some("password".into()),
                ..field(hint, Some(""))
            },
            FieldDescriptor {
                name: Some("password".into()),
                ..field(hint, Some(""))
            },
            FieldDescriptor {
                label_texts: vec!["비밀번호".into()],
                ..field(hint, Some(""))
            },
            FieldDescriptor {
                masked_by_css: true,
                ..field(hint, Some(""))
            },
        ] {
            assert!(is_sensitive_field(&sensitive), "{hint}: {sensitive:?}");
        }
    }
    for hint in [
        "비밀번호 (공백은 입력하지 마세요)",
        "비밀번호를 타인에게 알려주지 마세요",
        "비밀번호는 생일로 입력하지 마세요",
        "Password (do not enter spaces)",
        "Never share your password",
        "비밀번호는 여기 적지 마세요. 인증번호",
    ] {
        assert!(is_sensitive_field(&field(hint, Some(""))), "{hint}");
    }
}

#[test]
fn a_word_that_holds_a_hint_is_not_one_and_a_real_one_stays() {
    let labelled = |label: &str| {
        is_sensitive_field(&FieldDescriptor {
            type_: Some("text".into()),
            label_texts: vec![label.into()],
            value: Some("x".into()),
            ..Default::default()
        })
    };
    for plain in [
        "Discard reason",
        "Wildcard pattern",
        "relationCardinality",
        "가까운 주민센터에서 수령",
        "인증샷 설명",
        "carbon footprint",
    ] {
        assert!(!labelled(plain), "{plain}");
    }
    for secret in [
        "Card number",
        "cardNumber",
        "postCardNumber",
        "creditcard",
        "discardToken",
        "wildcard password",
        "wildcardnumber",
        "주민등록번호",
        "주민센터 인증번호",
        "비밀글 비밀번호",
        "비밀글",
        "비밀댓글",
        "카드번호",
        "계좌",
        "인증번호",
        "패스코드",
        "패스워드",
        "기기 패스코드 입력",
        "Passcode",
        "One-time code",
        "CVC",
        "otp",
    ] {
        assert!(labelled(secret), "{secret}");
    }
}

#[test]
fn sensitive_fields_and_cards() {
    assert!(is_sensitive_field(&FieldDescriptor {
        type_: Some("password".into()),
        ..Default::default()
    }));
    assert!(is_sensitive_field(&FieldDescriptor {
        autocomplete: Some("cc-number".into()),
        ..Default::default()
    }));
    assert!(is_sensitive_field(&FieldDescriptor {
        autocomplete: Some("one-time-code".into()),
        ..Default::default()
    }));
    for name in ["oneTimeCode", "one_time_code", "loginOneTimeCode"] {
        let named = |name: Option<String>, id: Option<String>| {
            is_sensitive_field(&FieldDescriptor {
                type_: Some("text".into()),
                name,
                id,
                value: Some("482913".into()),
                ..Default::default()
            })
        };
        assert!(named(Some(name.into()), None), "{name}");
        assert!(named(None, Some(name.into())), "{name}");
    }
    assert!(contains_luhn_card_number("4111 1111 1111 1111"));
    assert!(!redact_url("https://example.org/?token=abcdef").contains("abcdef"));
}

#[test]
fn screenshot_masks_secrets_and_overflow() {
    let frame = CollectedFrame {
        fields: vec![
            CollectedField {
                index: 1,
                type_: Some("password".into()),
                ..Default::default()
            },
            CollectedField {
                index: 2,
                value: "safe".into(),
                ..Default::default()
            },
        ],
        texts: vec![CollectedText {
            index: 3,
            text: "my secret value".into(),
            at: Some((0.0, 0.0, 10.0)),
            masked_by_css: false,
        }],
        overflow: true,
    };
    let decision = decide_screenshot_frame(&frame, &DynamicSecrets::of_values(&["secret"]));
    assert_eq!(decision.show, vec![2]);
    assert_eq!(decision.mask, vec![3]);
    assert!(decision.mask_all_text);
}

#[test]
fn observation_hides_sensitive_and_applies_limits() {
    let raw = serde_json::json!({"url":"https://example.org/?token=abc", "title":"Title", "ref":{"tabId":"t"}, "surfaceGeneration":1, "frames":[{"frameId":"main","parentFrameId":null}], "elements":[{"frameId":"main", "backendNodeId":1,"parentBackendNodeId":null,"role":"textbox","name":"secretvalue", "sensitive":true,"field":{"kind":"password","filled":true,"selected":["secretvalue"]}}, {"frameId":"main","backendNodeId":2,"parentBackendNodeId":null,"role":"text","text":"hello"}]});
    let limits = ObserveLimits {
        max_elements: 1,
        ..Default::default()
    };
    let (out, cut) = finalize_observation(&raw, &limits, &DynamicSecrets::default());
    assert!(cut);
    assert_eq!(out["elements"][0]["omitted"], "sensitive");
    assert!(!out.to_string().contains("secretvalue"));
    assert!(!out.to_string().contains("token=abc"));
    assert_eq!(out["omitted"]["byReason"]["cap"], 1);
}

#[test]
fn fragments_side_by_side_on_screen_mask_all_text() {
    let run = |index: usize, text: &str, x: f64, y: f64| CollectedText {
        index,
        text: text.into(),
        at: Some((x, y, 20.0)),
        masked_by_css: false,
    };
    // DOM order: "Visu", an unrelated label far below, "alSecret77" placed right after "Visu".
    let frame = CollectedFrame {
        texts: vec![
            run(0, "Visu", 10.0, 100.0),
            run(1, "footer", 10.0, 800.0),
            run(2, "alSecret77", 58.0, 101.0),
        ],
        ..Default::default()
    };
    let secrets = DynamicSecrets::of_values(&["VisualSecret77"]);
    assert!(decide_screenshot_frame(&frame, &secrets).mask_all_text);
    // Unrelated runs alone stay shown.
    let calm = CollectedFrame {
        texts: vec![run(0, "Hello", 10.0, 100.0), run(1, "world", 70.0, 100.0)],
        ..Default::default()
    };
    assert!(!decide_screenshot_frame(&calm, &secrets).mask_all_text);
}

/// Observed text, URLs and names hide a value in every form the other operations hide it in.
#[test]
fn observations_hide_encoded_escaped_and_named_forms() {
    let secrets = DynamicSecrets {
        cookies: vec![
            ("sid".to_owned(), "q/7\"x:zz9".to_owned()),
            ("theme".to_owned(), "dark".to_owned()),
        ],
        sensitive_values: vec!["p\u{e9}ss w/rd".to_owned()],
    };
    for text in [
        "a q/7\"x:zz9 b",
        "a q%2F7%22x%3Azz9 b",
        "a q%2f7%22x%3azz9 b",
        "a q/7\\\"x:zz9 b",
        "a sid=q%2F7%22x%3Azz9 b",
        "a p%c3%a9ss%20w%2frd b",
        "a p%C3%A9ss+w%2Frd b",
    ] {
        assert_eq!(cleaned(text, &secrets), "a [REDACTED] b", "{text}");
    }
    assert_eq!(cleaned("a dark page", &secrets), "a dark page");
}

#[test]
fn card_numbers_are_masked_without_the_text_around_them() {
    for (text, expected) in [
        (
            "Paid with 4111 1111 1111 1111 on May 3, thanks",
            "Paid with [REDACTED] on May 3, thanks",
        ),
        (
            "4111-1111-1111-1111, 5555555555554444.",
            "[REDACTED], [REDACTED].",
        ),
        ("order 1234567890123456", "order 1234567890123456"),
        (
            "\u{ce74}\u{b4dc} 4111111111111111\u{c785}\u{b2c8}\u{b2e4}",
            "\u{ce74}\u{b4dc} [REDACTED]\u{c785}\u{b2c8}\u{b2e4}",
        ),
        // Its first 13 digits pass the check on their own; the whole number is hidden.
        ("n 4000000000006900!", "n [REDACTED]!"),
    ] {
        assert_eq!(redact_observed_text(text), expected);
    }
    assert!(contains_luhn_card_number("4000000000006"));
}

#[test]
fn one_list_names_sensitive_hosts() {
    use crate::direct_cdp::pierce::is_sensitive_origin;
    for host in ["login", "accounts", "id", "idp", "PG", "cert"] {
        let url = format!("https://{host}.example/");
        assert!(is_sensitive_subframe_url(&url), "{url}");
        assert!(is_sensitive_origin(&url, &[]), "{url}");
    }
    assert!(!is_sensitive_subframe_url("https://www.example/login"));
    assert!(!is_sensitive_origin("https://www.example/login", &[]));
}

/// A token may hold digits that pass the card check: it is hidden whole, whether it is known or not.
#[test]
fn a_card_number_inside_a_secret_never_exposes_the_rest_of_it() {
    let token = "u4532015112830366x9fKq2LmZpWv7";
    let known = DynamicSecrets::of_cookies(&[("session_id", token)]);
    for secrets in [&known, &DynamicSecrets::default()] {
        assert_eq!(
            cleaned(&format!("id {token} end"), secrets),
            "id [REDACTED] end"
        );
        let redactor = DynamicSecretRedactor::new(secrets);
        let mut value = json!({"id": token, "list": [token]});
        redact_unknown_value(&mut value, redactor.as_ref());
        assert_eq!(value, json!({"id": "[REDACTED]", "list": ["[REDACTED]"]}));
    }
    let url = format!("https://a.example/s/{token}/x");
    assert_eq!(
        redact_url_with(&url, DynamicSecretRedactor::new(&known).as_ref()),
        "https://a.example/s/[REDACTED]/x"
    );
    // A value the tab knows is matched before the digits inside it are cut out.
    let dashed = DynamicSecrets::of_values(&["ab-4532015112830366-cd"]);
    assert_eq!(
        cleaned("x ab-4532015112830366-cd y", &dashed),
        "x [REDACTED] y"
    );
    let github = "ghp_4532015112830366abcdefghijklmnopqrstuv";
    assert_eq!(redact_observed_text(github), "[REDACTED]");
}

/// Codes stay hidden with a particle or a label attached, as Korean and compact interfaces write them.
#[test]
fn observations_hide_short_codes_attached_to_other_text() {
    let secrets = DynamicSecrets {
        cookies: vec![("sid".to_owned(), "48213".to_owned())],
        sensitive_values: vec!["482913".to_owned()],
    };
    for (text, expected) in [
        (
            "\u{c778}\u{c99d}\u{bc88}\u{d638}\u{b294} 482913\u{c785}\u{b2c8}\u{b2e4}",
            "\u{c778}\u{c99d}\u{bc88}\u{d638}\u{b294} [REDACTED]\u{c785}\u{b2c8}\u{b2e4}",
        ),
        ("OTP482913", "OTP[REDACTED]"),
        (
            "48213\u{c785}\u{b2c8}\u{b2e4}",
            "[REDACTED]\u{c785}\u{b2c8}\u{b2e4}",
        ),
    ] {
        assert_eq!(cleaned(text, &secrets), expected);
        assert!(matches(text, &secrets), "{text}");
    }
}

/// The second number starts inside the first one's token and runs past it; and a token of many numbers is
/// read once, not once per number.
#[test]
fn card_numbers_glued_together_are_masked_in_one_pass() {
    let text = "a x4111111111111111b4242 4242 4242 4242 z";
    assert_eq!(card_number_spans(text), [(2, text.len() - 2)]);
    let masked = redact_observed_text(text);
    assert!(!masked.contains(|c: char| c.is_ascii_digit()), "{masked}");
    let token = "x9000000000001".repeat(1_000);
    let spans = card_number_spans(&token);
    assert_eq!(spans, [(0, token.len())]);
}

/// A long number that is no card (a timestamp) does not change how the text around it is read.
#[test]
fn timestamps_do_not_switch_the_order_of_the_rules() {
    let secrets = DynamicSecrets::of_values(&["hunter22", "2026"]);
    let text = "at 1766430000000 sk-proj-hunter22-AbCdEfGhIjKlMnOpQrStUvWx0123";
    assert_eq!(cleaned(text, &secrets), "at 1766430000000 [REDACTED]");
    assert_eq!(
        cleaned("1766430000000 report2026final", &secrets),
        "1766430000000 report[REDACTED]final"
    );
}

/// The static rules cut a long number out of a value only where its neighbors allow it, and rewriting a URL
/// spells a raw query value anew: the known value is matched as written before either happens.
#[test]
fn known_values_are_matched_before_a_rule_can_change_them() {
    let digits = "hG8-6065208982410637991:CW6kRWS3UBJm8Z";
    let base64 = "ab/cdEFgh+ijKLmn12==";
    let secrets = DynamicSecrets::of_cookies(&[("sid", digits), ("auth", base64)]);
    let redactor = DynamicSecretRedactor::new(&secrets);
    assert_eq!(
        cleaned(&format!("id {digits} end"), &secrets),
        "id [REDACTED] end"
    );
    let url = format!("https://a.example/p?q={base64}&page=2");
    let expected = "https://a.example/p?q=%5BREDACTED%5D&page=2";
    assert_eq!(redact_url_with(&url, redactor.as_ref()), expected);
    assert_eq!(
        cleaned(&format!("open {url} now"), &secrets),
        format!("open {expected} now")
    );
    // The host stays readable, and so does a URL without known values.
    let named = DynamicSecrets::of_values(&["example"]);
    assert_eq!(
        redact_url_with(
            "https://a.example/example?b=1",
            DynamicSecretRedactor::new(&named).as_ref()
        ),
        "https://a.[REDACTED]/[REDACTED]?b=1"
    );
    // A token a static rule knows goes whole, also beside a card number and with a known value inside it.
    let inner = DynamicSecrets::of_values(&["hunter22"]);
    let text = "4242424242424242 sk-proj-hunter22-AbCdEfGhIjKlMnOpQrStUvWx0123 on 2026-01-02";
    assert_eq!(cleaned(text, &inner), "[REDACTED] [REDACTED] on 2026-01-02");
}

/// A known value that is part of a parameter's name never hides the name before it marks the value as secret.
#[test]
fn a_known_value_in_a_parameter_name_keeps_its_value_hidden() {
    let secrets = DynamicSecrets {
        cookies: vec![
            ("auth_mode".to_owned(), "session".to_owned()),
            ("login_type".to_owned(), "password".to_owned()),
        ],
        sensitive_values: vec!["access".to_owned()],
    };
    for url in [
        "https://shop.example/done?session_id=cs_9fKq2LmZpWv7&x=1",
        "https://shop.example/reset?password_reset_token=ABCDwxyz9",
        "https://shop.example/done?session_id=cs_9fKq2LmZpWv7&n=4111111111111111",
        "https://shop.example/reset#password=ABCDwxyz9",
        "https://shop.example/cb#access_token=ABCDwxyz9",
    ] {
        for redactor in [
            DynamicSecretRedactor::new(&secrets),
            DynamicSecretRedactor::strict(&secrets),
        ] {
            let alone = redact_url_with(url, redactor.as_ref());
            let inside = redact_observed_with(&format!("see {url} now"), redactor.as_ref());
            for shown in [alone, inside] {
                assert!(
                    !shown.contains("cs_9fKq2LmZpWv7") && !shown.contains("ABCDwxyz9"),
                    "{url} -> {shown}"
                );
            }
        }
    }
    // The static rule hides a whole token that a known value is only part of.
    let inner = DynamicSecrets::of_values(&["hunter22"]);
    let shown = redact_url_with(
        "https://a.example/?q=sk-proj-hunter22-AbCdEfGhIjKlMnOpQrStUvWxYz",
        DynamicSecretRedactor::new(&inner).as_ref(),
    );
    assert!(!shown.contains("AbCdEf"), "{shown}");
}

/// What the page draws as dots says itself that it is a secret, whatever its words are.
#[test]
fn text_drawn_as_dots_is_masked_without_any_rule() {
    let text = |index: usize, masked_by_css: bool| CollectedText {
        index,
        text: "plain words".to_owned(),
        at: Some((0.0, 30.0 * index as f64, 20.0)),
        masked_by_css,
    };
    let frame = CollectedFrame {
        texts: vec![text(0, false), text(1, true)],
        ..Default::default()
    };
    let decision = decide_screenshot_frame(&frame, &DynamicSecrets::default());
    assert_eq!((decision.mask, decision.mask_all_text), (vec![1], false));
}

/// Cutting afterwards says the same as reading with the lower limits from the start.
#[test]
fn cutting_an_observation_equals_finalizing_it_with_those_limits() {
    let element = |id: u64, extra: Value| {
        let mut e = json!({"frameId": "main", "backendNodeId": id, "role": "link", "name": "long name here", "text": "some words", "href": "https://a.example/page"});
        e.as_object_mut()
            .unwrap()
            .extend(extra.as_object().cloned().unwrap());
        e
    };
    let raw = json!({
        "url": "https://a.example/", "title": "A title", "omittedCap": 2,
        "frames": [{"frameId": "main", "parentFrameId": null, "url": "https://a.example/"}],
        "elements": [
            element(1, json!({})),
            element(2, json!({"sensitive": true, "field": {"kind": "password", "filled": true}})),
            element(3, json!({"field": {"kind": "select", "filled": true, "selected": ["One", "Two"]}})),
            element(4, json!({"field": {"kind": "number", "filled": true, "value": "12345"}})),
            element(5, json!({"omitted": "closed_shadow"})),
        ],
    });
    let none = DynamicSecrets::default();
    for (max_elements, max_text_chars) in [
        (4096, 100_000),
        (1, 100_000),
        (2, 60),
        (4, 150),
        (5, 0),
        (0, 10),
    ] {
        let limits = ObserveLimits {
            max_elements,
            max_text_chars,
            ..Default::default()
        };
        let (expected, expected_cut) = finalize_observation(&raw, &limits, &none);
        let (mut cut, _) = finalize_observation(&raw, &ObserveLimits::default(), &none);
        let was_cut = limits.cut(&mut cut);
        assert!(
            cut.as_object_mut()
                .unwrap()
                .remove("wholeElements")
                .is_some()
        );
        assert_eq!(cut, expected, "{max_elements} {max_text_chars}");
        assert_eq!(was_cut, expected_cut);
    }
}

#[test]
fn the_shared_label_cases_hold_for_the_host() {
    let cases: std::collections::HashMap<String, Vec<String>> = serde_json::from_str(include_str!(
        "../../../../packages/secret-redaction/test/fieldLabelCases.json"
    ))
    .unwrap();
    for (kind, expected) in [("secret", true), ("namePart", true), ("plain", false)] {
        for label in &cases[kind] {
            let field = FieldDescriptor {
                label_texts: vec![label.clone()],
                ..Default::default()
            };
            assert_eq!(is_sensitive_field(&field), expected, "{label}");
        }
    }
}
