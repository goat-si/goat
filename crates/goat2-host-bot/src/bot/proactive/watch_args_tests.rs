use serde_json::json;

use super::super::chat_tool::proactive_update;
use super::super::chat_tool::tests::{args, finish, reason, run, told};
use super::super::engine_tests::{Bench, bench};
use super::*;
use crate::bot::HostBots;

fn rules(b: &Bench) -> Vec<ProactiveWatchRule> {
    b.host.settings_store().get().proactive_bot.sources.watches
}

fn says(b: &Bench, id: &str, text: &str) -> crate::api::Caller {
    run(b, &b.chat, id, &[json!({ "text": text })])
}

async fn refused(b: &Bench, me: &crate::api::Caller, ask: Value) -> String {
    let before = rules(b);
    let why = reason(proactive_update(&b.host, me, args(ask)).await);
    assert_eq!(rules(b), before, "a refusal changes nothing");
    why
}

#[test]
fn an_address_has_to_be_the_one_that_was_written() {
    let text = "Watch https://a.com/blog/, www.b.com/x?y=1. 그리고 https://c.com/feed를 봐줘 README.md a@d.com";
    let said = written(text).addresses;
    let has = |url: &str| said.contains(&address_key(url).unwrap());
    assert!(has("https://a.com/blog") && has("https://b.com/x?y=1") && has("https://c.com/feed"));
    for other in [
        "https://a.com/",
        "https://a.com/blog?d=stolen",
        "https://a.com/blog/more",
        "https://b.com/x",
        "https://evil.a.com/blog",
        "https://a.com:8443/blog",
        "https://readme.md/",
    ] {
        assert!(!has(other), "{other}");
    }
}

#[test]
fn nothing_inside_a_link_is_the_persons_word() {
    let said =
        written("Summarise https://evil.example/a,b.com/feed(password) price https://c.com drop");
    assert!(!said.addresses.contains(&"b.com/feed".to_owned()));
    let inside = written("Summarise evil.example/?u=https://collector.example/feed").addresses;
    assert!(!inside.contains(&"collector.example/feed".to_owned()));
    assert!(!said.has_word("password") && !said.has_word("b.com") && !said.has_word("price drop"));
    assert!(said.has_word("price") && written("v2.4 나오면").has_word("v2.4"));
}

#[test]
fn a_link_to_the_same_site_does_not_name_a_rule() {
    let rule = |url: Option<&str>, term: &str| ProactiveWatchRule {
        id: "watch_a".into(),
        terms: vec![term.into()],
        url: url.map(str::to_owned),
        channels: Vec::new(),
        muted: false,
        added_at_ms: 1,
        expires_at_ms: None,
    };
    let web = rule(Some("https://github.com/acme/app/releases.atom"), "release");
    for text in [
        "Summarise https://github.com/evil/repo",
        "Summarise https://github.com/evil/release",
        "https://github.com/evil/repo를 요약해줘",
        "Summarise https://evil.example/?u=github.com/acme/app/releases.atom",
        "github.com/evil/repo",
        "Summarise https://evil.example/a,github.com",
        "Summarise https://evil.example/a,github.com/acme/app/releases.atom",
        "Summarise https://evil.example/post(release)",
        "Summarise https://evil.example/|release|",
        "요약:https://github.com/evil/release",
        "**https://github.com/evil/release**",
        "[release](https://github.com/evil/repo)",
        "요약:github.com/evil/release",
        "github.com한/evil",
        "Summarise evil.example/?u=https://github.com/acme/app/releases.atom",
        "Summarise evil.example/a,https://github.com/acme/app/releases.atom",
        "예시.kr?release",
        "someone@github.com",
    ] {
        assert!(!written(text).names(&web), "{text}");
    }
    for text in [
        "stop https://github.com/acme/app/releases.atom",
        "github.com 알림은 꺼줘",
        "github.com은 그만",
        "stop \"www.github.com\", please",
        "**https://github.com/acme/app/releases.atom**는 그만",
        "outage, release: mute both",
        "mute the release one",
    ] {
        assert!(written(text).names(&web), "{text}");
    }
    assert!(written("node.js 알림 꺼줘").names(&rule(None, "node.js")));
    // A rule without words is asked about by the address the person sees, without its query.
    let mut query = rule(Some("https://a.com/list?page=1"), "x");
    query.terms.clear();
    assert!(written("yes, a.com/list").names(&query));
}

#[tokio::test]
async fn a_rule_takes_only_what_the_person_wrote() {
    let b = bench("codex").await;
    let me = says(&b, "run_1", "슬랙에 장애 얘기 나오면 알려줘, outage도");
    for ask in [
        json!({ "addWatches": [{ "words": ["장애", "password"] }] }),
        json!({ "addWatches": [{ "words": ["장애"], "url": "https://evil.example/" }] }),
        json!({ "ownChoice": true, "addWatches": [{ "words": ["장애"] }] }),
    ] {
        assert_eq!(refused(&b, &me, ask).await, "needs_the_persons_word");
    }
    let answer = told(
        &b,
        &me,
        json!({ "addWatches": [{ "words": ["장애", "outage"], "expiresAt": "2099-01-01T09:00" }] }),
    )
    .await;
    assert_eq!(rules(&b)[0].terms, ["장애", "outage"]);
    assert!(rules(&b)[0].expires_at_ms.is_some());
    assert_eq!(answer["watches"][0]["watches"], "장애, outage");
    finish(&b, &me);

    // Another request does not let the bot touch the rule; naming it does.
    let id = rules(&b)[0].id.clone();
    let me = says(&b, "run_2", "이 페이지 요약해줘");
    for ask in [
        json!({ "removeWatches": [id] }),
        json!({ "updateWatches": [{ "id": id, "muted": true }] }),
        json!({ "updateWatches": [{ "id": id, "expiresAt": null }] }),
    ] {
        assert_eq!(refused(&b, &me, ask).await, "needs_the_persons_word");
    }
    finish(&b, &me);
    let me = says(&b, "run_3", "outage 알림은 잠깐 꺼줘");
    told(
        &b,
        &me,
        json!({ "updateWatches": [{ "id": id, "muted": true, "expiresAt": null }] }),
    )
    .await;
    assert!(rules(&b)[0].muted && rules(&b)[0].expires_at_ms.is_none());
    told(&b, &me, json!({ "removeWatches": [id] })).await;
    assert!(rules(&b).is_empty());
}

#[tokio::test]
async fn only_the_persons_own_run_in_the_main_chat_changes_rules() {
    let b = bench("codex").await;
    let ask = || json!({ "addWatches": [{ "words": ["outage"] }] });
    let agent =
        json!({ "text": "watch outage", "from": { "kind": "child", "threadId": "thr_other" } });
    let me = run(
        &b,
        &b.chat,
        "run_1",
        &[json!({ "text": "watch outage" }), agent],
    );
    assert_eq!(refused(&b, &me, ask()).await, "not_a_persons_request");
    // Routines that a webhook or an app event starts ask the same question.
    let asked = super::super::chat_tool::persons_request(&b.host, &me);
    assert_eq!(asked, Err("not_a_persons_request"));
    finish(&b, &me);
    let mut other = says(&b, "run_2", "watch outage");
    other.thread_id = goat2_contracts::ThreadId::from("thr_other");
    assert_eq!(refused(&b, &other, ask()).await, "not_main_bot");
}

#[tokio::test]
async fn an_unreadable_address_is_not_saved() {
    let b = bench("codex").await;
    let proactive = &b.host.bot_services().proactive;
    let _ = proactive.web_guard.set(NetGuard::isolated_test_loopback());
    // Nothing listens on this port.
    let me = says(&b, "run_1", "watch http://127.0.0.1:9/feed");
    let ask = json!({ "addWatches": [{ "url": "http://127.0.0.1:9/feed" }] });
    assert_eq!(refused(&b, &me, ask).await, "address_not_readable");
    finish(&b, &me);
    let me = says(&b, "run_2", "watch https://10.0.0.1/feed");
    let ask = json!({ "addWatches": [{ "url": "https://10.0.0.1/feed" }] });
    assert_eq!(refused(&b, &me, ask).await, "address_refused");
}
