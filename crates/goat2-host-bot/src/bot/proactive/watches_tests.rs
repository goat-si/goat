use serde_json::json;

use super::super::engine::handle_action;
use super::super::engine_tests::bench;
use super::*;

const NOW: i64 = 1_800_000_000_000;

fn words(terms: &[&str]) -> ProactiveWatchRule {
    let draft = Draft {
        terms: terms.iter().map(|t| (*t).to_owned()).collect(),
        ..Default::default()
    };
    normalized(&NetGuard::strict(), draft, NOW).unwrap()
}

#[test]
fn a_word_is_a_whole_word_and_a_korean_one_takes_particles() {
    for (text, term, found) in [
        ("The API is down", "api", true),
        ("rapid growth", "api", false),
        ("therapist", "api", false),
        ("장애가 났어요", "장애", true),
        ("API가 느려요", "api", true),
        ("release-2 is out", "release", true),
        ("price drop today", "price drop", true),
    ] {
        assert_eq!(contains_term(text, term), found, "{term} in {text}");
    }
}

#[test]
fn a_match_is_told_and_never_asks_for_a_reply() {
    let rule = words(&["zebra"]);
    let found = signal("the zebra has landed", std::slice::from_ref(&rule)).unwrap();
    assert!(!found.needs_draft);
    assert_eq!(found.watch.unwrap().rule_id, rule.id);
    assert!(signal("the zebra has landed", &[]).is_none());
}

#[test]
fn a_rule_looks_only_where_and_while_it_should() {
    let mut settings = ProactiveBotSettings::default();
    settings.sources.slack_channel_ids = vec!["C1".into(), "C2".into()];
    let mut rule = words(&["zebra"]);
    rule.channels = vec!["slack:C1".into()];
    apply(&mut settings, &Change::Add(rule.clone()), NOW).unwrap();
    let count = |s: &ProactiveBotSettings, key: &str| rules_for(s, key, NOW).len();
    assert_eq!(
        (count(&settings, "slack:C1"), count(&settings, "slack:C2")),
        (1, 0)
    );

    // Each change and its reverse.
    let id = rule.id.clone();
    let mute = |muted| Change::Mute {
        id: id.clone(),
        muted,
    };
    apply(&mut settings, &mute(true), NOW).unwrap();
    assert_eq!(count(&settings, "slack:C1"), 0);
    apply(&mut settings, &mute(false), NOW).unwrap();
    assert_eq!(count(&settings, "slack:C1"), 1);
    let end = |at_ms| Change::End {
        id: id.clone(),
        at_ms,
    };
    assert!(apply(&mut settings, &end(Some(NOW)), NOW).is_err());
    apply(&mut settings, &end(Some(NOW + 1)), NOW).unwrap();
    assert_eq!(rules_for(&settings, "slack:C1", NOW + 1).len(), 0, "ended");
    apply(&mut settings, &end(None), NOW).unwrap();
    assert_eq!(count(&settings, "slack:C1"), 1);
    apply(&mut settings, &Change::Remove { id: id.clone() }, NOW).unwrap();
    assert!(settings.sources.watches.is_empty());
    let gone = apply(&mut settings, &Change::Remove { id }, NOW).unwrap_err();
    assert_eq!(gone.reason, "watch_not_found");
}

#[test]
fn rules_are_few_and_not_doubled() {
    let mut settings = ProactiveBotSettings::default();
    for n in 0..MAX_PROACTIVE_WATCHES {
        apply(
            &mut settings,
            &Change::Add(words(&[&format!("word{n}")])),
            NOW,
        )
        .unwrap();
    }
    let more = apply(&mut settings, &Change::Add(words(&["one more"])), NOW).unwrap_err();
    assert_eq!(more.reason, "too_many_watches");
    let again = apply(&mut settings, &Change::Add(words(&["word1"])), NOW).unwrap_err();
    assert_eq!(again.reason, "already_watched");
    let mut elsewhere = words(&["other"]);
    elsewhere.channels = vec!["slack:C9".into()];
    assert!(apply(&mut settings, &Change::Add(elsewhere), NOW).is_err());
}

#[tokio::test]
async fn settings_adds_mutes_and_removes_a_rule() {
    let b = bench("codex").await;
    let act = |action: serde_json::Value| {
        let action: ProactiveAction = serde_json::from_value(action).unwrap();
        let host = b.host.clone();
        async move { handle_action(&host, action).await }
    };
    let rules = || b.host.settings_store().get().proactive_bot.sources.watches;
    assert!(
        act(json!({ "action": "add_watch", "terms": ["outage"] }))
            .await
            .is_ok()
    );
    let id = rules()[0].id.clone();
    assert!(
        act(json!({ "action": "set_watch_muted", "watchId": id, "muted": true }))
            .await
            .is_ok()
    );
    assert!(rules()[0].muted);
    // The card of a web match only knows it as a source to mute.
    for muted in [false, true] {
        let mute =
            json!({ "action": "mute_source", "kind": "threads", "sourceId": id, "muted": muted });
        assert!(act(mute).await.is_ok());
        assert_eq!(rules()[0].muted, muted);
    }
    let settings = b.host.settings_store().get().proactive_bot;
    assert!(settings.muted_projects.is_empty());
    assert!(
        act(json!({ "action": "add_watch", "url": "https://127.0.0.1/" }))
            .await
            .is_err()
    );
    assert!(
        act(json!({ "action": "remove_watch", "watchId": id }))
            .await
            .is_ok()
    );
    assert!(rules().is_empty());
}
