use std::ffi::OsStr;

use super::*;

fn select(v: Option<&str>) -> ImplSelection {
    ImplSelection::from_value(v.map(OsStr::new))
}

/// The resolver table of the blueprint: unset, empty and go keep today's names; rust (exact) selects the Rust ones;
/// anything else is Go with a warning naming the value.
#[test]
fn resolver_table() {
    let exe = std::env::consts::EXE_SUFFIX;
    for (value, release, dev, ignored) in [
        (None, "goat2-pen", "goat2-dev-pen", None),
        (Some(""), "goat2-pen", "goat2-dev-pen", None),
        (Some("go"), "goat2-pen", "goat2-dev-pen", None),
        (Some("rust"), "goat2-pen-rust", "goat2-dev-pen-rust", None),
        (Some("Rust"), "goat2-pen", "goat2-dev-pen", Some("Rust")),
        (Some("RUST"), "goat2-pen", "goat2-dev-pen", Some("RUST")),
        (Some(" rust"), "goat2-pen", "goat2-dev-pen", Some(" rust")),
        (
            Some("goat2-pen-rs"),
            "goat2-pen",
            "goat2-dev-pen",
            Some("goat2-pen-rs"),
        ),
    ] {
        let s = select(value);
        assert_eq!(
            s.binary_name(PenChannel::Release),
            format!("{release}{exe}"),
            "{value:?}"
        );
        assert_eq!(
            s.binary_name(PenChannel::Dev),
            format!("{dev}{exe}"),
            "{value:?}"
        );
        assert_eq!(s.ignored.as_deref(), ignored, "{value:?}");
        assert_eq!(s.is_rust(), value == Some("rust"), "{value:?}");
        assert_eq!(s.warning().is_some(), ignored.is_some(), "{value:?}");
    }
    assert_eq!(select(None), ImplSelection::GO);
    assert_eq!(select(Some("rust")), ImplSelection::RUST);
}

#[cfg(unix)]
#[test]
fn a_value_that_is_not_utf8_is_ignored_and_named() {
    use std::os::unix::ffi::OsStrExt as _;
    let s = ImplSelection::from_value(Some(OsStr::from_bytes(b"ru\xffst")));
    assert_eq!(s.requested, PenImpl::Go);
    assert_eq!(s.ignored.as_deref(), Some("ru\u{fffd}st"));
}

#[test]
fn warning_and_missing_texts() {
    assert_eq!(
        select(Some("ruts")).warning().as_deref(),
        Some("GOAT_PEN_IMPL=\"ruts\" is neither go nor rust; the host runs Go goat2-pen")
    );
    let exe = std::env::consts::EXE_SUFFIX;
    assert_eq!(
        rust_binary_missing(PenChannel::Release),
        format!("pen impl rust requested, goat2-pen-rust{exe} not found")
    );
    assert_eq!(
        rust_binary_missing(PenChannel::Dev),
        format!("pen impl rust requested, goat2-dev-pen-rust{exe} not found")
    );
}

#[test]
fn the_marker_is_any_impl_but_go() {
    use serde_json::json;
    assert!(!marked_rust(&json!({"nodeId": "x", "version": "1.2.3"})));
    assert!(!marked_rust(&json!({"impl": "go"})));
    assert!(marked_rust(&json!({"impl": "rust"})));
    assert!(marked_rust(&json!({"impl": "zig"})));
    assert!(marked_rust(&json!({"impl": null})));
    assert!(refused_unverified(
        &json!({"error": "pen impl: unverified client", "code": "impl_unverified"})
    ));
    assert!(!refused_unverified(&json!({"error": "unknown op \"x\""})));
}

#[test]
fn rust_daemon_reports_are_kept_per_folder() {
    let a = std::path::Path::new("/tmp/impl-select-test-a/pen");
    let b = std::path::Path::new("/tmp/impl-select-test-b/pen");
    report_rust_daemon(a, true);
    assert!(rust_daemon_reported(a));
    assert!(!rust_daemon_reported(b));
    report_rust_daemon(a, false);
    assert!(!rust_daemon_reported(a));
}

#[test]
fn wire_lines_are_exact() {
    assert_eq!(IMPL_CHECK_LINE, b"{\"op\":\"status\",\"continue\":true}\n");
    assert_eq!(IMPL_YIELD_LINE, b"{\"op\":\"impl.yield\"}\n");
    let v: serde_json::Value = serde_json::from_slice(IMPL_CHECK_LINE).unwrap();
    assert_eq!(v["op"], "status");
    assert_eq!(v["continue"], true);
}
