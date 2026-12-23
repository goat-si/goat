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

/// GOAT_PEN_IMPL (set and non-empty) always wins over the Labs setting, an unknown value too (Go with its warning); unset
/// or empty, the setting decides; neither is Rust, the default since Phase 4b. An explicit "rust" is that default.
#[test]
fn the_variable_wins_over_the_setting_and_the_setting_over_the_default() {
    use goat2_contracts::{PenImplChoice as C, PenImplSource as S};
    let rust = Some(C::Rust);
    let go = Some(C::Go);
    for (env, setting, requested, source, ignored) in [
        (None, None, PenImpl::Rust, S::Default, None),
        (None, go, PenImpl::Go, S::Setting, None),
        (None, rust, PenImpl::Rust, S::Default, None),
        (Some(""), rust, PenImpl::Rust, S::Default, None),
        (Some(""), go, PenImpl::Go, S::Setting, None),
        (Some("go"), rust, PenImpl::Go, S::Env, None),
        (Some("rust"), go, PenImpl::Rust, S::Env, None),
        (Some("rust"), None, PenImpl::Rust, S::Env, None),
        (Some("Rust"), rust, PenImpl::Go, S::Env, Some("Rust")),
    ] {
        let r = ResolvedImpl::resolve(env.map(OsStr::new), setting);
        assert_eq!(r.selection.requested, requested, "{env:?} {setting:?}");
        assert_eq!(r.source, source, "{env:?} {setting:?}");
        assert_eq!(
            r.selection.ignored.as_deref(),
            ignored,
            "{env:?} {setting:?}"
        );
        let status = r.status();
        assert_eq!(status.source, source);
        assert_eq!(status.active == C::Rust, requested == PenImpl::Rust);
    }
    // the setting's Rust is the same selection as the variable's (names, checks)
    assert_eq!(
        ResolvedImpl::resolve(None, rust).selection,
        ImplSelection::RUST
    );
    assert_eq!(
        ResolvedImpl::resolve(None, None).selection,
        ImplSelection::RUST
    );
}

/// Phase 4a-2: a Rust selection reports `blocked` until a healthy Rust daemon runs, and a missing executable first;
/// Go never reports it, whatever was recorded.
#[test]
fn status_reports_a_rust_selection_that_is_not_running() {
    use goat2_contracts::PenImplBlocked as B;
    let rust = ResolvedImpl::resolve(None, Some(PenImplChoice::Rust));
    let env_rust = ResolvedImpl::resolve(Some(OsStr::new("rust")), None);
    let go = ResolvedImpl::resolve(None, Some(PenImplChoice::Go));
    for (missing, running, want) in [
        (false, true, None),
        (false, false, Some(B::NotRunning)),
        (true, false, Some(B::BinaryMissing)),
        (true, true, Some(B::BinaryMissing)),
    ] {
        assert_eq!(
            rust.status_with(missing, running).blocked,
            want,
            "{missing} {running}"
        );
        assert_eq!(
            env_rust.status_with(missing, running).blocked,
            want,
            "{missing} {running}"
        );
        assert_eq!(
            go.status_with(missing, running).blocked,
            None,
            "{missing} {running}"
        );
    }
    let s = rust.status_with(false, false);
    assert_eq!(
        (s.active, s.source),
        (PenImplChoice::Rust, PenImplSource::Default)
    );
    // on the wire: omitted while running, camelCase otherwise
    let json = |s: &PenImplStatus| serde_json::to_value(s).unwrap();
    assert_eq!(
        json(&rust.status_with(false, true)),
        serde_json::json!({"active": "rust", "source": "default"})
    );
    assert_eq!(
        json(&rust.status_with(true, false))["blocked"],
        serde_json::json!("binaryMissing")
    );
    assert_eq!(
        json(&rust.status_with(false, false))["blocked"],
        serde_json::json!("notRunning")
    );
}

/// Phase 4b: only a default Rust gives way to Go; GOAT_PEN_IMPL=rust fails closed and Go has nothing to give way to.
#[test]
fn only_a_default_rust_may_fall_back() {
    let resolve = |env: Option<&str>, setting| ResolvedImpl::resolve(env.map(OsStr::new), setting);
    assert!(resolve(None, None).may_fall_back());
    assert!(resolve(None, Some(PenImplChoice::Rust)).may_fall_back());
    assert!(!resolve(Some("rust"), None).may_fall_back());
    assert!(!resolve(Some("rust"), Some(PenImplChoice::Rust)).may_fall_back());
    assert!(!resolve(None, Some(PenImplChoice::Go)).may_fall_back());
    assert!(!resolve(Some("go"), None).may_fall_back());
}

/// A fallback reports Go as what runs, what had selected Rust, the reason and the host's words.
#[test]
fn a_fallback_is_reported_with_its_reason() {
    let fallback = ImplFallback::new(PenImplFallbackReason::StartFailed, "it exited 3 times");
    let status = ResolvedImpl::resolve(None, None).status_fallen_back(&fallback);
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        serde_json::json!({
            "active": "go",
            "source": "default",
            "fallbackReason": "startFailed",
            "fallbackDetail": "it exited 3 times"
        })
    );
    assert!(fallback.problem().contains("fell back to Go goat2-pen"));
    assert!(fallback.problem().ends_with("it exited 3 times"));
}

/// A process that is no host (the goat2 CLI, tools) does not know the host's choice: only the variable selects Rust.
#[test]
fn a_process_without_a_setting_keeps_the_variable_only_rule() {
    let of = |v: Option<&str>| ResolvedImpl::variable_only(v.map(OsStr::new));
    assert_eq!(of(None).selection, ImplSelection::GO);
    assert_eq!(of(Some("")).selection, ImplSelection::GO);
    assert_eq!(of(Some("rust")).selection, ImplSelection::RUST);
    assert_eq!(of(Some("rust")).source, PenImplSource::Env);
}
