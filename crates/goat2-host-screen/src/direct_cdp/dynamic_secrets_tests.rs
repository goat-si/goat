use super::{DynamicSecretRedactor, DynamicSecrets, merge};
use serde_json::json;
#[test]
fn short_sensitive_values_redact_without_shredding_words() {
    let r = DynamicSecretRedactor::new(&snap(&["x", "ab", "abc", "abcdefgh", "no"], &[])).unwrap();
    assert_eq!(
        r.redact_text("x ab abc abcdefgh no about"),
        "[REDACTED] [REDACTED] [REDACTED] [REDACTED] [REDACTED] about"
    );
    assert!(DynamicSecretRedactor::new(&snap(&[" ", "  "], &[])).is_none());
}
fn snap(values: &[&str], cookies: &[(&str, &str)]) -> DynamicSecrets {
    DynamicSecrets {
        sensitive_values: values.iter().map(|s| (*s).into()).collect(),
        cookies: cookies
            .iter()
            .map(|(a, b)| ((*a).into(), (*b).into()))
            .collect(),
    }
}
#[test]
fn forms_and_word_boundaries() {
    let r = DynamicSecretRedactor::new(&snap(&["abc", "a b/é", "123456"], &[])).unwrap();
    assert_eq!(
        r.redact_text("abc xabc abc_ (abc) 123456 x123456 1234567"),
        "[REDACTED] xabc abc_ ([REDACTED]) [REDACTED] x123456 1234567"
    );
    assert_eq!(
        r.redact_text("a%20b%2f%C3%a9 a+b%2F%C3%A9"),
        "[REDACTED] [REDACTED]"
    );
}
#[test]
fn cookie_preferences_and_secret_names() {
    let r = DynamicSecretRedactor::new(&snap(
        &[],
        &[
            ("theme", "midnight"),
            ("token", "abc"),
            ("misc", "longvalue"),
        ],
    ))
    .unwrap();
    assert_eq!(
        r.redact_text("midnight token=abc xabc longvalue"),
        "midnight [REDACTED] xabc [REDACTED]"
    );
    assert!(DynamicSecretRedactor::new(&snap(&[], &[("token", "no")])).is_none());
}
#[test]
fn structured_values_and_collisions() {
    let r = DynamicSecretRedactor::new(&snap(&["123-456", "secretvalue"], &[])).unwrap();
    let mut v = json!({"secretvalue": 123456, "prefixsecretvalue": ["secretvalue", 123, true]});
    r.redact_value(&mut v);
    assert_eq!(
        v,
        json!({"[REDACTED]":"[REDACTED]", "prefix[REDACTED]":["[REDACTED]",123,true]})
    );
    let mut v = json!({"secretvalue":1,"[REDACTED]":2});
    r.redact_value(&mut v);
    assert_eq!(v.as_object().unwrap().len(), 2);
}
#[test]
fn merge_deduplicates_and_omits_empty_values() {
    let a = snap(&["a", "", "b"], &[("x", "one"), ("z", "")]);
    let b = snap(&["b", "c"], &[("x", "one"), ("x", "two")]);
    let c = merge(&a, &b);
    assert_eq!(c.sensitive_values, ["a", "b", "c"]);
    assert_eq!(
        c.cookies,
        [("x".into(), "one".into()), ("x".into(), "two".into())]
    );
}
#[test]
fn preference_cookies_are_spared_only_for_everyday_values() {
    let r = DynamicSecretRedactor::new(&snap(
        &[],
        &[
            ("theme", "midnight"),
            ("lang", "aZ81vXw2Lk9pRt5sQq"),
            ("_ga", "GA1.1.1234567890.1700000000"),
        ],
    ))
    .unwrap();
    assert_eq!(
        r.redact_text("midnight aZ81vXw2Lk9pRt5sQq GA1.1.1234567890.1700000000"),
        "midnight [REDACTED] GA1.1.1234567890.1700000000"
    );
    assert!(r.contains("x aZ81vXw2Lk9pRt5sQq"));
    assert!(r.contains("aZ81vXw2\u{200b}Lk9pRt5sQq"));
    assert!(!r.contains("midnight"));
}
#[test]
fn secret_values_follow_the_cookie_rule() {
    let secrets = snap(
        &["hunter2"],
        &[("theme", "midnight"), ("sid", "abc"), ("seen", "yes")],
    );
    assert_eq!(*secrets.secret_values(), ["hunter2", "abc"]);
}
#[test]
fn numeric_cookies_hide_the_same_json_number() {
    let r = DynamicSecretRedactor::new(&snap(
        &[],
        &[("session_id", "84213377"), ("beta", "1"), ("view", "240")],
    ))
    .unwrap();
    let mut v = json!({"id": 84213377, "beta": 1, "view": 240});
    r.redact_value(&mut v);
    assert_eq!(v, json!({"id": "[REDACTED]", "beta": 1, "view": 240}));
}
#[test]
fn a_letter_outside_ascii_ends_an_ascii_word() {
    let r = DynamicSecretRedactor::new(&snap(&["482913"], &[("pin", "4821")])).unwrap();
    assert_eq!(
        r.redact_text("482913\u{c785}\u{b2c8}\u{b2e4} 4821\u{c740} 14829134 a4821"),
        "[REDACTED]\u{c785}\u{b2c8}\u{b2e4} [REDACTED]\u{c740} 14829134 a4821"
    );
}
