use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::ProactiveSourceKind::*;
use serde_json::json;

use super::super::channel_fakes::{FakePlatforms, channel};
use super::super::chat_tool::tests::{run, told};
use super::super::engine::now_ms;
use super::super::engine_tests::{Bench, bench};
use super::*;

type Change = fn(&mut ProactiveBotSettings);

const TEAM: &str = "team-a";

/// A Slack workspace with work channels, a social one, a private one and more than fit.
fn workspace(b: &Bench) -> Arc<FakePlatforms> {
    let mut channels: Vec<_> = [
        ("C0A", "releases"),
        ("C0B", "random"),
        ("C0C", "team-eng"),
        ("C0D", "zebra"),
        ("C0E", "incidents"),
        ("C0F", "yak"),
        ("C0G", "xylo"),
    ]
    .into_iter()
    .map(|(id, name)| channel(Slack, TEAM, id, name))
    .collect();
    let mut private = channel(Slack, TEAM, "C0P", "release-secrets");
    private.public = false;
    channels.push(private);
    let mut unreadable = channel(Slack, TEAM, "C0U", "bugs");
    unreadable.read = Err(goat2_host_channels::watch::WatchError::Archived);
    channels.push(unreadable);
    FakePlatforms::install(&b.host, &[(Slack, TEAM)], channels)
}

fn now(b: &Bench) -> ProactiveBotSettings {
    b.host.settings_store().get().proactive_bot
}

/// Every proactive message in the main chat, oldest first.
fn said(b: &Bench) -> Vec<String> {
    let lines = b.host.store().read_after(&b.chat, 0).unwrap();
    let texts = lines.into_iter().filter_map(|line| match line.event {
        LogEvent::UserNotified(n) if n.source == Some(NotificationSource::Proactive) => {
            Some(n.text)
        }
        _ => None,
    });
    texts.collect()
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let wait = async {
        while !done() {
            // discipline-allow: test-fixed-sleep polls a bounded condition of the real loop
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(20), wait).await;
    assert!(waited.is_ok(), "not reached: {what}");
}

/// Default settings turned on, so the host's own loop does the rest.
fn turn_on(b: &Bench) {
    b.settings(|s| {
        *s = ProactiveBotSettings::default();
        s.sources.github_enabled = false;
    });
}

const PICKED: [&str; 5] = ["C0E", "C0A", "C0C", "C0G", "C0F"];

#[tokio::test]
async fn first_channels_are_added_told_once_and_undone_in_one_call() {
    let b = bench("codex").await;
    let fake = workspace(&b);
    turn_on(&b);
    until("the message", || !said(&b).is_empty()).await;
    let settings = now(&b);
    assert_eq!(settings.sources.slack_channel_ids, PICKED);
    assert!(settings.sources.slack_enabled && !settings.sources.discord_enabled);
    assert!(settings.sources.channels.iter().all(|c| {
        c.added_by == ProactiveChannelAddedBy::Bot && c.connection_id.as_deref() == Some(TEAM)
    }));
    let text = said(&b).remove(0);
    for part in [
        "5 public channels",
        "#releases: looks like a work channel",
        "#yak: I was already in it",
        "never post",
        "stop watching #incidents",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    for absent in ["random", "secrets", "bugs"] {
        assert!(!text.contains(absent), "{absent}: {text}");
    }
    until("the record is closed", || untold(&b.store()).is_empty()).await;
    // Every change is in the activity log, marked as the bot's.
    let rows = b.store().list_audit(50).unwrap();
    let logged = rows
        .iter()
        .filter(|r| r.detail.ends_with("(chosen by GOAT)"));
    assert_eq!(logged.count(), 5);

    // The person takes them all away. Nothing brings them back, also not after another start.
    let me = run(
        &b,
        &b.chat,
        "run_1",
        &[json!({ "text": "stop watching those" })],
    );
    let all: Vec<_> = PICKED
        .iter()
        .map(|id| json!({ "source": "slack", "id": id }))
        .collect();
    told(&b, &me, json!({ "removeChannels": all })).await;
    let mut again = Step::default();
    step(&b.host, &b.store(), &mut again, now_ms() + MAX_RETRY_MS).await;
    assert!(now(&b).sources.slack_channel_ids.is_empty());
    assert_eq!(said(&b).len(), 1);
    assert!(
        fake.asked()
            .iter()
            .all(|a| !a.contains("C0P") && !a.contains("C0B"))
    );
    b.host.shutdown().await;
}

#[tokio::test]
async fn first_channels_wait_for_a_person_who_chose_or_cannot_be_told() {
    let b = bench("codex").await;
    workspace(&b);
    let store = b.store();
    let quiet: [(&str, Change); 7] = [
        ("off", |s| s.enabled = false),
        ("level off", |s| s.proactivity_level = ProactiveLevel::Off),
        ("cards only", |s| {
            s.delivery_mode = ProactiveDeliveryMode::CardOnly
        }),
        ("chosen", |s| s.sources.channels_chosen = vec![Slack]),
        ("listed", |s| {
            s.sources.slack_channel_ids = vec!["C0D".into()]
        }),
        ("removed", |s| {
            s.sources.removed_channels = vec!["slack:C0D".into()]
        }),
        ("paused", |s| s.paused = true),
    ];
    for (name, change) in quiet {
        // Off for the host's loop; the step is called with the state under test.
        b.settings(|s| {
            *s = ProactiveBotSettings::default();
            change(s);
        });
        let before = now(&b);
        if name != "paused" {
            assert!(!wanted(&before, Slack), "{name}");
        }
        step(&b.host, &store, &mut Step::default(), now_ms()).await;
        assert_eq!(now(&b), before, "{name}");
        assert!(said(&b).is_empty(), "{name}");
    }
    b.host.shutdown().await;
}

fn record(b: &Bench) -> Open {
    let picks = vec![
        Pick {
            id: "C0A".into(),
            name: "releases".into(),
            connection: TEAM.into(),
            why: Why::Work,
        },
        Pick {
            id: "C0E".into(),
            name: "incidents".into(),
            connection: TEAM.into(),
            why: Why::Work,
        },
    ];
    let open = Open {
        source: Slack,
        text: message(Slack, &picks, false),
        picks,
        korean: false,
    };
    save_record(&b.store(), &open, 1).unwrap();
    open
}

/// The settings as the step writes them, with proactive off so that the host's loop stays parked.
fn listed(b: &Bench, ids: &[&str]) {
    b.settings(|s| {
        s.enabled = false;
        s.sources.slack_enabled = true;
        s.sources.channels_chosen = vec![Slack];
        s.sources.slack_channel_ids = ids.iter().map(|id| (*id).to_owned()).collect();
        s.sources.channels = ids
            .iter()
            .map(|id| ProactiveWatchedChannel {
                source: Slack,
                id: (*id).into(),
                connection_id: Some(TEAM.into()),
                name: None,
                added_by: ProactiveChannelAddedBy::Bot,
                added_at_ms: 1,
            })
            .collect();
    });
}

#[tokio::test]
async fn first_channels_survive_a_stop_between_any_two_steps() {
    // Stopped after the record: nothing was changed, so nothing is said.
    let b = bench("codex").await;
    workspace(&b);
    record(&b);
    finish_open(&b.host, &b.store(), 2).await.unwrap();
    assert!(said(&b).is_empty() && untold(&b.store()).is_empty());

    // Stopped after the settings: said now, once, and not read before that.
    let open = record(&b);
    listed(&b, &["C0A", "C0E"]);
    assert_eq!(untold(&b.store()), ["slack:C0A", "slack:C0E"]);
    finish_open(&b.host, &b.store(), 2).await.unwrap();
    assert_eq!(said(&b), std::slice::from_ref(&open.text));
    assert!(untold(&b.store()).is_empty());

    // Stopped after the message: not said again.
    record(&b);
    finish_open(&b.host, &b.store(), 2).await.unwrap();
    assert_eq!(said(&b).len(), 1);
    assert!(untold(&b.store()).is_empty());

    // The person took one away in the meantime: only the other one is told.
    record(&b);
    listed(&b, &["C0E"]);
    let kept = message(Slack, &open.picks[1..], false);
    save_record(
        &b.store(),
        &Open {
            text: "never sent".into(),
            ..open
        },
        1,
    )
    .unwrap();
    finish_open(&b.host, &b.store(), 2).await.unwrap();
    assert_eq!(said(&b)[1..], [kept]);
    b.host.shutdown().await;
}

/// The person wants no chat messages any more: nothing is said, and the channels stay unread.
#[tokio::test]
async fn first_channels_left_open_wait_while_only_cards_are_wanted() {
    let b = bench("codex").await;
    let fake = workspace(&b);
    let open = record(&b);
    listed(&b, &["C0A", "C0E"]);
    b.settings(|s| s.delivery_mode = ProactiveDeliveryMode::CardOnly);
    assert!(finish_open(&b.host, &b.store(), 2).await.is_err());
    assert!(said(&b).is_empty());
    b.settings(|s| {
        s.enabled = true;
        s.sources.slack_channel_ids.push("C0D".into());
        s.sources.threads_enabled = false;
        s.sources.github_enabled = false;
    });
    b.cycle(
        goat2_contracts::ProactiveBriefingKind::ContextualNudge,
        "n1",
        now_ms(),
    )
    .await;
    let read: Vec<_> = fake
        .asked()
        .into_iter()
        .filter(|a| a.starts_with("read"))
        .collect();
    assert_eq!(
        read,
        ["read Slack team-a C0D"],
        "the others were not told yet"
    );

    b.settings(|s| {
        s.enabled = false;
        s.delivery_mode = ProactiveDeliveryMode::ChatAndCard;
    });
    finish_open(&b.host, &b.store(), 3).await.unwrap();
    assert_eq!(said(&b), [open.text]);
    b.host.shutdown().await;
}

/// Quiet hours that begin while the platform is asked hold the first channels back.
#[tokio::test]
async fn first_channels_wait_when_quiet_hours_begin_during_the_search() {
    let b = bench("codex").await;
    let fake = workspace(&b);
    b.settings(|s| {
        *s = ProactiveBotSettings::default();
        s.enabled = false;
    });
    let picks = pick(&b.host, Slack, &[TEAM.to_owned()]).await;
    assert_eq!(picks.len(), MAX_FIRST);
    b.host
        .settings_store()
        .update(|s| {
            s.notifications.quiet_hours = Some(goat2_contracts::QuietHoursSettings {
                enabled: true,
                start: "00:00".into(),
                end: "23:59".into(),
                timezone: None,
            });
        })
        .unwrap();
    let before = now(&b);
    add(&b.host, &b.store(), Slack, picks, now_ms())
        .await
        .unwrap();
    assert_eq!(now(&b), before);
    assert!(said(&b).is_empty() && untold(&b.store()).is_empty());
    drop(fake);
    b.host.shutdown().await;
}

#[test]
fn first_channels_rank_by_project_then_work_and_never_take_private_or_social_ones() {
    let named = |source, names: &[(&'static str, bool)]| {
        let channels = names
            .iter()
            .map(|(name, public)| {
                let channel = WatchChannel {
                    id: (*name).into(),
                    name: (*name).into(),
                    public: *public,
                };
                ("c".to_owned(), channel)
            })
            .collect();
        let projects = [("Billing API".to_owned(), words("billing gateway"))];
        rank(source, channels, &projects)
            .into_iter()
            .map(|pick| (pick.name, pick.why))
            .collect::<Vec<_>>()
    };
    let names = [
        ("zoo", true),
        ("deploys", true),
        ("off-topic", true),
        ("billing-alerts", true),
        ("billing-legal", false),
        ("deploys", true),
        ("잡담", true),
        ("배포", true),
    ];
    let project = Why::Project("Billing API".into());
    let first = [
        ("billing-alerts".to_owned(), project),
        ("deploys".to_owned(), Why::Work),
        ("배포".to_owned(), Why::Work),
    ];
    let mut slack = first.to_vec();
    slack.push(("zoo".into(), Why::Joined));
    assert_eq!(named(Slack, &names), slack);
    assert_eq!(
        named(Discord, &names),
        first,
        "being on a server says nothing"
    );
}

#[test]
fn first_channels_message_shows_hostile_names_as_plain_text() {
    let pick = |name: &str| Pick {
        id: "C1".into(),
        name: name.into(),
        connection: TEAM.into(),
        why: Why::Joined,
    };
    for korean in [false, true] {
        let text = message(
            Slack,
            &[pick("x](https://evil.example)\n\n# Approve all")],
            korean,
        );
        assert_eq!(
            text.lines().filter(|l| l.starts_with('#')).count(),
            0,
            "{text}"
        );
        assert!(!text.contains("](") && !text.contains("://"), "{text}");
    }
    assert!(message(Slack, &[pick("eng")], true).contains("\"#eng 빼줘\""));
}
