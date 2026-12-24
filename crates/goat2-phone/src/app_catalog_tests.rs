use serde_json::json;

use super::*;

fn catalog() -> AppCatalog {
    parse_app_list(&json!({ "apps": [
        { "bundleId": "com.apple.Preferences", "name": "Settings", "isFirstParty": true, "isHidden": false },
        { "bundleId": "com.apple.mobilenotes", "name": "Notes", "isFirstParty": true },
        { "bundleId": "com.example.notebook", "name": "Notebook", "isFirstParty": false },
        { "bundleId": "com.example.noted", "name": "Noted" },
        { "bundleId": "com.apple.assistivetouchd", "name": "AssistiveTouch", "isHidden": true },
        { "bundleId": "com.iwilab.KakaoTalk", "name": "카카오톡" },
        { "bundleId": "com.example.travel", "name": "Travel.com" }
    ] }))
    .expect("a list")
}

fn matched(query: &str) -> Option<(String, &'static str)> {
    match catalog().lookup(query) {
        AppLookup::Match { app, matched_by } => Some((app.bundle_id, matched_by)),
        _ => None,
    }
}

#[test]
fn names_aliases_and_ids_select_one_app() {
    for (query, id, by) in [
        (
            "com.apple.preferences",
            "com.apple.Preferences",
            "bundle_id",
        ),
        ("settings", "com.apple.Preferences", "name"),
        ("설정", "com.apple.Preferences", "alias"),
        // Decomposed Hangul, as some tools hand it over.
        (
            "\u{1109}\u{1165}\u{11af}\u{110c}\u{1165}\u{11bc}",
            "com.apple.Preferences",
            "alias",
        ),
        ("KakaoTalk", "com.iwilab.KakaoTalk", "alias"),
        ("카카오톡", "com.iwilab.KakaoTalk", "name"),
        ("카카오", "com.iwilab.KakaoTalk", "prefix"),
        ("Travel.com", "com.example.travel", "name"),
    ] {
        assert_eq!(matched(query), Some((id.to_owned(), by)), "{query}");
    }
}

#[test]
fn an_exact_name_beats_longer_names_and_a_shared_prefix_is_ambiguous() {
    assert_eq!(
        matched("Notes").map(|m| m.0).as_deref(),
        Some("com.apple.mobilenotes")
    );
    let AppLookup::Ambiguous(apps) = catalog().lookup("note") else {
        panic!("three apps start with note");
    };
    assert_eq!(apps.len(), 3);
}

#[test]
fn partial_and_misspelled_names_are_only_suggested() {
    for (query, id) in [
        ("book", "com.example.notebook"),
        ("Setings", "com.apple.Preferences"),
    ] {
        let AppLookup::NotFound(close) = catalog().lookup(query) else {
            panic!("{query} must not select an app");
        };
        assert_eq!(
            close.first().map(|a| a.bundle_id.as_str()),
            Some(id),
            "{query}"
        );
    }
    assert_eq!(catalog().lookup("zzz"), AppLookup::NotFound(Vec::new()));
    assert_eq!(catalog().lookup("  "), AppLookup::NotFound(Vec::new()));
}

#[test]
fn a_cut_list_never_proves_a_prefix_unique() {
    let mut cut = catalog();
    cut.complete = false;
    assert!(matches!(cut.lookup("카카오"), AppLookup::NotFound(_)));
    assert!(matches!(cut.lookup("설정"), AppLookup::Match { .. }));
}

#[test]
fn hidden_helpers_open_only_by_their_exact_name() {
    assert!(matched("AssistiveTouch").is_some());
    assert_eq!(
        catalog().lookup("Assistive"),
        AppLookup::NotFound(Vec::new())
    );
}

#[test]
fn rows_are_cleaned_and_unreadable_ones_leave_the_list_incomplete() {
    let list = parse_app_list(&json!({ "apps": [
        { "bundleIdentifier": "com.example.bare" },
        { "bundleId": "com.example.odd", "name": "Odd\u{0007}\nName", "appType": "User" },
        { "bundleId": "bad id/../x", "name": "Bad" }
    ] }))
    .expect("a list");
    assert!(!list.complete);
    assert_eq!(list.apps.len(), 2);
    assert_eq!(list.apps[0].name, "com.example.bare");
    assert_eq!(list.apps[1].name, "OddName");
    assert_eq!(list.apps[1].kind, Some(AppKind::User));
    assert_eq!(parse_app_list(&json!({ "apps": "none" })), None);
}

#[test]
fn a_name_that_differs_in_punctuation_never_beats_the_exact_name_or_an_alias() {
    let list = |rows: &[(&str, &str)]| AppCatalog {
        apps: rows
            .iter()
            .filter_map(|(id, name)| parse_app(&json!({ "bundleId": id, "name": name })))
            .collect(),
        complete: true,
    };
    let picked = |catalog: &AppCatalog, query: &str| match catalog.lookup(query) {
        AppLookup::Match { app, matched_by } => Some((app.bundle_id, matched_by)),
        _ => None,
    };
    let plus = ("com.example.plus", "Calculator+");
    let korean = list(&[("com.apple.calculator", "계산기"), plus]);
    for query in ["Calculator", "calculator", "계산기"] {
        let (id, _) = picked(&korean, query).expect(query);
        assert_eq!(id, "com.apple.calculator", "{query}");
    }
    for query in ["Calculator+", "calculator +"] {
        let found = picked(&korean, query);
        assert_eq!(found, Some((plus.0.to_owned(), "name")), "{query}");
    }
    let both = list(&[("com.apple.calculator", "Calculator"), plus]);
    let found = picked(&both, "Calculator");
    assert_eq!(found, Some(("com.apple.calculator".to_owned(), "name")));

    // Without a better match punctuation does not matter, but only a whole list proves that.
    let mut dash = list(&[("com.example.todo", "To-Do")]);
    assert!(picked(&dash, "todo").is_some());
    dash.complete = false;
    assert_eq!(picked(&dash, "todo"), None);
    assert!(!same_app_name("Calculator+", "Calculator"));
    assert!(same_app_name("Voice Memos", "voicememos"));
}
