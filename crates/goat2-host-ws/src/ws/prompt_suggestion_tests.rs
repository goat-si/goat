use super::*;
use serde_json::{Value, json};

fn viewer(on: bool, after: Value) -> (watch::Sender<HostSettings>, Relayed) {
    let (settings, rx) = watch::channel(HostSettings {
        prompt_suggestions: on,
        ..HostSettings::default()
    });
    let frame = json!({"type": "subscribe_thread", "subId": "s", "threadId": "t", "after": after});
    (
        settings,
        Relayed::new(rx, &serde_json::from_value(frame).unwrap()),
    )
}

fn frame(text: Option<&str>) -> Value {
    let suggestion = text.map(
        |text| json!({"text": text, "sourceRunId": "r", "generatedAt": "2026-12-28T00:00:00Z"}),
    );
    json!({"type": "prompt_suggestion", "subId": "s", "threadId": "t", "suggestion": suggestion})
}

/// What the viewer gets for an owner frame: no frame, or its suggestion's text.
fn admitted(relayed: &mut Relayed, text: Option<&str>) -> Option<Option<String>> {
    let mut frame = frame(text);
    relayed
        .admit(&mut frame)
        .then(|| frame["suggestion"]["text"].as_str().map(str::to_owned))
}

#[test]
fn a_relayed_suggestion_passes_only_in_bounds_and_with_the_viewer_s_setting_on() {
    let (settings, mut relayed) = viewer(true, json!(null));
    assert_eq!(admitted(&mut relayed, None), None, "nothing to clear");
    assert_eq!(
        admitted(&mut relayed, Some("Run the tests")),
        Some(Some("Run the tests".into()))
    );
    // Another machine's text outside the contract's bounds never reaches the composer; it clears the old one.
    assert_eq!(admitted(&mut relayed, Some(&"x".repeat(161))), Some(None));
    assert_eq!(admitted(&mut relayed, Some("two\nlines")), None);
    assert!(admitted(&mut relayed, Some("Commit the fix")).is_some());
    settings.send_modify(|s| s.prompt_suggestions = false);
    assert_eq!(admitted(&mut relayed, Some("Tag it")), Some(None));
    assert_eq!(admitted(&mut relayed, Some("Tag it")), None);
}

#[tokio::test(start_paused = true)]
async fn the_viewer_is_told_to_drop_a_suggestion_once_and_only_when_it_may_show_one() {
    let gone = async |relayed: &mut Relayed, carried: bool| {
        let wait = std::time::Duration::from_secs(1);
        tokio::time::timeout(wait, relayed.withdrawn(carried))
            .await
            .is_ok()
    };
    let (settings, mut relayed) = viewer(true, json!(null));
    settings.send_modify(|s| s.prompt_suggestions = false);
    assert!(!gone(&mut relayed, true).await, "it shows none");
    settings.send_modify(|s| s.prompt_suggestions = true);
    assert!(admitted(&mut relayed, Some("Run the tests")).is_some());
    assert!(!gone(&mut relayed, true).await, "the setting is on");
    settings.send_modify(|s| s.prompt_suggestions = false);
    assert!(gone(&mut relayed, true).await);
    assert!(!gone(&mut relayed, true).await, "told once");
    // A view resumed after a cursor may still show one: an owner that sends none cannot withdraw it.
    let (_settings, mut relayed) = viewer(true, json!({"epoch": "e", "seq": 1}));
    assert!(!gone(&mut relayed, true).await);
    assert!(gone(&mut relayed, false).await);
    // Settings that can no longer change leave it as it is.
    let (settings, mut relayed) = viewer(true, json!({"epoch": "e", "seq": 1}));
    drop(settings);
    assert!(!gone(&mut relayed, true).await);
}
