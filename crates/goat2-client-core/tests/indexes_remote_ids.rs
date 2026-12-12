//! The remote thread id codec and ECMAScript trim against values JavaScript itself produced
//! (`encodeURIComponent`, `decodeURIComponent`, `decodeRemoteMachineThreadId` and `String.prototype.trim` in Node).

use goat2_client_core::indexes::{
    RemoteThreadId, child_list_key, decode_remote_machine_thread_id, decode_uri_component,
    encode_remote_machine_thread_id, encode_uri_component, js_trim,
};

#[test]
fn encode_uri_component_matches_javascript() {
    let cases = [
        ("uuid-lidge", "uuid-lidge"),
        ("host.local", "host.local"),
        ("a_b~*'()!", "a_b~*'()!"),
        ("n \u{fc}/%:x", "n%20%C3%BC%2F%25%3Ax"),
        ("\u{1F600} \u{e9}", "%F0%9F%98%80%20%C3%A9"),
        ("\u{0}\u{7f}", "%00%7F"),
        ("A Z+=&?#", "A%20Z%2B%3D%26%3F%23"),
    ];
    for (text, encoded) in cases {
        assert_eq!(encode_uri_component(text), encoded, "{text:?}");
        assert_eq!(
            decode_uri_component(encoded).as_deref(),
            Some(text),
            "{encoded:?}"
        );
    }
}

#[test]
fn decode_uri_component_refuses_what_javascript_throws_on() {
    let cases: [(&str, Option<&str>); 18] = [
        ("uuid%2Dlidge", Some("uuid-lidge")),
        ("uuid%2dlidge", Some("uuid-lidge")),
        ("%E2%82", None),
        ("%", None),
        ("%4", None),
        ("%zz", None),
        ("%41", Some("A")),
        ("%C3%A9", Some("\u{e9}")),
        ("%c3%a9", Some("\u{e9}")),
        ("%C0%AF", None),
        ("%ED%A0%80", None),
        ("%F4%90%80%80", None),
        ("%F0%9F%98%80", Some("\u{1F600}")),
        ("%80", None),
        ("\u{e9}%", None),
        ("raw \u{e9}", Some("raw \u{e9}")),
        ("%C3\u{e9}", None),
        ("100%25", Some("100%")),
    ];
    for (text, decoded) in cases {
        assert_eq!(decode_uri_component(text).as_deref(), decoded, "{text:?}");
    }
}

#[test]
fn remote_ids_decode_like_threadidentity_ts() {
    let pair = |node: &str, thread: &str| {
        Some(RemoteThreadId {
            node_id: node.to_owned(),
            thread_id: thread.to_owned(),
        })
    };
    assert_eq!(
        decode_remote_machine_thread_id("goat2-remote:a:b"),
        pair("a", "b")
    );
    assert_eq!(
        decode_remote_machine_thread_id("goat2-remote:%41:t:x"),
        pair("A", "t:x")
    );
    assert_eq!(
        decode_remote_machine_thread_id("goat2-remote:%25:t"),
        pair("%", "t")
    );
    for malformed in [
        "goat2-remote::b",
        "goat2-remote:a:",
        "goat2-remote:%E2%82:t",
        "goat2-remote:a",
        "local",
    ] {
        assert_eq!(
            decode_remote_machine_thread_id(malformed),
            None,
            "{malformed:?}"
        );
    }
    assert_eq!(
        encode_remote_machine_thread_id("n \u{fc}/%:x", "t"),
        "goat2-remote:n%20%C3%BC%2F%25%3Ax:t"
    );
    // Every encoding of one remote id reads the same list; anything else is its own key.
    assert_eq!(
        child_list_key("goat2-remote:host%2elocal:t"),
        "goat2-remote:host.local:t"
    );
    assert_eq!(
        child_list_key("goat2-remote:%E2%82:t"),
        "goat2-remote:%E2%82:t"
    );
    assert_eq!(child_list_key("thr_local"), "thr_local");
}

#[test]
fn trim_is_ecmascript_trim() {
    assert_eq!(js_trim("\u{a0}uuid-a\u{feff}"), "uuid-a");
    assert_eq!(js_trim("\u{3000}uuid-a\u{2028}"), "uuid-a");
    assert_eq!(js_trim("\t\u{b}\u{c}uuid-a\r\n\u{2029}"), "uuid-a");
    assert_eq!(js_trim("\u{1680}\u{2000}\u{200a}\u{202f}\u{205f}x"), "x");
    // Not JavaScript white space, though U+0085 is Rust white space.
    assert_eq!(js_trim("\u{85}uuid-a"), "\u{85}uuid-a");
    assert_eq!(js_trim("\u{180e}uuid-a"), "\u{180e}uuid-a");
    assert_eq!(js_trim("\u{200b}uuid-a"), "\u{200b}uuid-a");
}
