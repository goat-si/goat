use super::*;
use goat2_contracts::{BrowserEngine, EngineDiagnosis, EngineDiagnosisState};

fn diag(state: EngineDiagnosisState, next: Option<&str>) -> EngineDiagnosis {
    EngineDiagnosis {
        device: "mac".into(),
        engine: BrowserEngine::Aside,
        state,
        next_step: next.map(str::to_owned),
        checked_at: "2026-12-09T00:00:00Z".into(),
    }
}

#[test]
fn selection_parses_the_switch_and_defaults_to_goat_browser() {
    assert_eq!(EngineSelection::parse(None), Ok(EngineSelection::Default));
    assert_eq!(
        EngineSelection::parse(Some("  ")),
        Ok(EngineSelection::Default)
    );
    assert_eq!(
        EngineSelection::parse(Some("AUTO")),
        Ok(EngineSelection::Auto)
    );
    assert_eq!(
        EngineSelection::parse(Some("aside")),
        Ok(EngineSelection::Explicit(BrowserEngine::Aside))
    );
    assert_eq!(
        EngineSelection::parse(Some("ego")),
        Ok(EngineSelection::Explicit(BrowserEngine::Ego))
    );
    assert_eq!(
        EngineSelection::parse(Some("builtin")),
        Ok(EngineSelection::Explicit(BrowserEngine::Builtin))
    );
    assert_eq!(
        EngineSelection::parse(Some("chrome")),
        Ok(EngineSelection::Explicit(BrowserEngine::Chrome))
    );
    assert_eq!(
        EngineSelection::parse(Some("firefox")),
        Err("firefox".to_owned())
    );
    assert!(!EngineSelection::Default.uses_external_engines());
    assert!(!EngineSelection::Explicit(BrowserEngine::Builtin).uses_external_engines());
    assert!(EngineSelection::Auto.uses_external_engines());
    assert!(EngineSelection::Explicit(BrowserEngine::Aside).uses_external_engines());
    assert!(EngineSelection::Explicit(BrowserEngine::Chrome).uses_external_engines());
}

#[test]
fn local_development_pages_are_recognised() {
    for url in [
        "http://localhost:3000/",
        "http://LOCALHOST/",
        "http://app.localhost:5173/x",
        "http://127.0.0.1:8080/",
        "http://127.4.5.6/",
        "http://[::1]:3000/",
        "http://0.0.0.0:8000/",
        "https://shop.test/cart",
        "http://printer.local/",
        "http://printer.local./",
        "file:///Users/me/index.html",
        "localhost:3000",
        "127.0.0.1:8080/api",
        "app.test",
        "http://[::ffff:127.0.0.1]:3000/",
    ] {
        assert!(is_local_dev_url(url), "{url} is local development");
    }
    for url in [
        "https://example.com/",
        "https://localhost.example.com/",
        "https://test.example.com/",
        "https://mytest/",
        "http://10.0.0.5/",
        "http://192.168.1.2/",
        "not a url",
        "about:blank",
        "example.com",
        "http://[::ffff:10.0.0.5]/",
    ] {
        assert!(!is_local_dev_url(url), "{url} is not local development");
    }
}

#[test]
fn default_selection_uses_only_goat_browser() {
    let p = plan(&EngineSelection::Default, "https://example.com/");
    assert_eq!(p.order, vec![BrowserEngine::Builtin]);
    assert_eq!(p.why, PlanWhy::Default);
}

#[test]
fn automatic_order_is_aside_then_chrome_then_ego_then_goat_browser() {
    let p = plan(&EngineSelection::Auto, "https://example.com/");
    assert_eq!(
        p.order,
        vec![
            BrowserEngine::Aside,
            BrowserEngine::Chrome,
            BrowserEngine::Ego,
            BrowserEngine::Builtin
        ]
    );
    assert_eq!(p.why, PlanWhy::Automatic);
}

#[test]
fn automatic_order_sends_local_pages_to_goat_browser() {
    for url in [
        "http://localhost:3000/",
        "http://127.0.0.1/",
        "http://[::1]/",
        "https://a.test/",
        "http://b.local/",
    ] {
        let p = plan(&EngineSelection::Auto, url);
        assert_eq!(p.order, vec![BrowserEngine::Builtin], "{url}");
        assert_eq!(p.why, PlanWhy::LocalDevPage, "{url}");
    }
}

#[test]
fn a_named_engine_wins_over_the_local_rule_and_keeps_goat_browser_last() {
    let p = plan(
        &EngineSelection::Explicit(BrowserEngine::Aside),
        "http://localhost:3000/",
    );
    assert_eq!(p.order, vec![BrowserEngine::Aside, BrowserEngine::Builtin]);
    assert_eq!(
        p.why,
        PlanWhy::Requested {
            local_dev_page: true
        }
    );
    let p = plan(
        &EngineSelection::Explicit(BrowserEngine::Ego),
        "https://example.com/",
    );
    assert_eq!(p.order, vec![BrowserEngine::Ego, BrowserEngine::Builtin]);
    let p = plan(
        &EngineSelection::Explicit(BrowserEngine::Builtin),
        "https://example.com/",
    );
    assert_eq!(p.order, vec![BrowserEngine::Builtin]);
}

#[test]
fn reasons_name_the_choice_the_fallback_and_a_thread_switch() {
    let url = "https://secret.example.com/account?token=abc";
    let auto = plan(&EngineSelection::Auto, url);
    let first = choice_reason(&auto, &BrowserEngine::Aside, None);
    assert!(
        first.starts_with("Aside is the first ready engine"),
        "{first}"
    );
    let fell = choice_reason(&auto, &BrowserEngine::Builtin, None);
    assert!(
        fell.contains("No engine before GOAT browser was ready"),
        "{fell}"
    );
    let switched = choice_reason(&auto, &BrowserEngine::Builtin, Some(&BrowserEngine::Aside));
    assert!(
        switched.ends_with("; this thread used Aside before"),
        "{switched}"
    );
    let same = choice_reason(&auto, &BrowserEngine::Aside, Some(&BrowserEngine::Aside));
    assert!(!same.contains("used"), "{same}");

    let requested = plan(
        &EngineSelection::Explicit(BrowserEngine::Aside),
        "http://localhost:1/",
    );
    let named = choice_reason(&requested, &BrowserEngine::Aside, None);
    assert!(
        named.contains("requested with GOAT2_BROWSER_ENGINE"),
        "{named}"
    );
    assert!(
        named.contains("console and network logs are only in GOAT browser"),
        "{named}"
    );
    let refused = choice_reason(&requested, &BrowserEngine::Builtin, None);
    assert!(
        refused.starts_with("Aside was requested but is not ready"),
        "{refused}"
    );

    let default = choice_reason(
        &plan(&EngineSelection::Default, url),
        &BrowserEngine::Builtin,
        None,
    );
    assert!(
        default.contains("GOAT2_BROWSER_ENGINE is not set to auto"),
        "{default}"
    );
    let local = choice_reason(
        &plan(&EngineSelection::Auto, "http://localhost/"),
        &BrowserEngine::Builtin,
        None,
    );
    assert!(local.starts_with("Local development page"), "{local}");

    // The reason lands in a persisted cell row: it never carries the page address.
    for text in [first, fell, switched, named, refused, default, local] {
        assert!(
            !text.contains("secret") && !text.contains("localhost/"),
            "{text}"
        );
    }
}

#[test]
fn diagnosis_reasons_say_the_state_and_the_next_step() {
    assert_eq!(
        diagnosis_reason(&diag(
            EngineDiagnosisState::NotSignedIn,
            Some("Sign in to Aside.")
        )),
        "not signed in: Sign in to Aside."
    );
    assert_eq!(
        diagnosis_reason(&diag(EngineDiagnosisState::Busy, None)),
        "busy"
    );
    assert_eq!(
        diagnosis_reason(&diag(EngineDiagnosisState::NotInstalled, Some(""))),
        "not installed"
    );
    assert_eq!(
        diagnosis_reason(&diag(EngineDiagnosisState::NotRunning, None)),
        "not running"
    );
}
