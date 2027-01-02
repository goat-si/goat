// discipline-allow: test-no-duplicate-sibling-file goat_apps.rs had no tests of its own, and the live host tests cannot write a run's log
// discipline-allow: test-bloat-ratio each kind of sender and lineage, and each late or archived run, is its own way around an authorization check
use goat2_contracts::{LogEvent, RunId, ThreadKind};
use serde_json::json;

use super::*;
use crate::core::commands::{NewThread, create_thread};
use crate::mcp::extra_dispatch::test_support::{codex_engine, make_host};

const HUB: &str = "node-of-the-hub";

struct Rig {
    host: Host,
    _dir: tempfile::TempDir,
}

impl Rig {
    async fn open() -> Self {
        let (host, _codex, _dir) = make_host().await;
        Self { host, _dir }
    }

    fn thread(&self, mode: RuntimeMode, patch: impl FnOnce(&mut NewThread)) -> ThreadId {
        let mut new = NewThread {
            kind: ThreadKind::User,
            title: "apps".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            project_id: None,
            engine: codex_engine("m", mode, self._dir.path().display().to_string()),
        };
        patch(&mut new);
        create_thread(&self.host, None, new).unwrap().id
    }

    /// A run that the first of `inputs` started and the others were steered into.
    fn run(&self, thread: &ThreadId, inputs: &[Value]) -> Caller {
        let run = RunId::new(format!(
            "run-of-{thread}-{}",
            self.host.store().last_seq(thread).unwrap()
        ));
        let mut events = Vec::new();
        if let Some(last) = self.host.runtime_of(thread).and_then(|rt| rt.active_run) {
            events.push(json!({"type": "run.finished", "runId": last, "outcome": "completed"}));
        }
        for (n, from) in inputs.iter().enumerate() {
            let id = format!("{run}-{n}");
            let mut input = json!({
                "type": "input.accepted", "inputId": id, "clientRequestId": id, "mode": "steer", "text": "go on"
            });
            for (key, value) in from.as_object().unwrap() {
                input[key] = value.clone();
            }
            events.push(input);
            events.push(match n {
                0 => {
                    json!({"type": "run.started", "runId": run, "inputIds": [id], "generation": 1})
                }
                _ => json!({"type": "input.steering", "inputId": id, "runId": run}),
            });
            if n > 0 {
                events.push(json!({"type": "input.delivered", "inputId": id, "runId": run, "as": "steer", "outcome": "accepted"}));
            }
        }
        let events: Vec<LogEvent> = serde_json::from_value(json!(events)).unwrap();
        self.host.append(thread, events).unwrap();
        self.host.runtime_update(thread, |rt| {
            rt.active_run = Some(run.clone());
            rt.process_generation = 1;
        });
        Caller {
            thread_id: thread.clone(),
            run_id: run,
            process_generation: 1,
            kind: self.host.store().card(thread).unwrap().kind,
        }
    }
}

fn person() -> Value {
    json!({"from": {"kind": "user"}})
}

/// Everything that reaches a run without the person typing it in a GOAT window.
fn from_outside() -> Vec<(&'static str, Value)> {
    let slack = json!({
        "kind": "slack", "connectionId": "c", "teamId": "t", "channelId": "ch", "userId": "u",
        "messageTs": "1.0", "replyAddress": {"connectionId": "c", "teamId": "t", "channelId": "ch"}
    });
    let discord = json!({
        "kind": "discord", "connectionId": "c", "channelId": "ch", "userId": "u", "messageId": "m"
    });
    let telegram = json!({
        "kind": "telegram", "connectionId": "c", "chatId": "ch", "userId": "u", "messageId": "m"
    });
    let agent = json!({"from": {"kind": "user"}, "createdBy": "agent", "creationSource": "mcp"});
    vec![
        ("a schedule or webhook", json!({"from": {"kind": "system"}})),
        (
            "a report of another machine",
            json!({"from": {"kind": "child", "threadId": "thr_far_away"}}),
        ),
        ("a message of an agent elsewhere", agent),
        ("Slack", json!({"from": slack})),
        ("Discord", json!({"from": discord})),
        ("Telegram", json!({"from": telegram})),
    ]
}

/// Nothing that a person or anybody else writes into a full-access run takes the apps away from it, as its first message
/// or in the middle of it. In the other modes the run is still judged by who wrote to it.
#[tokio::test]
async fn no_input_takes_the_apps_from_a_full_access_run() {
    let r = Rig::open().await;
    let full = r.thread(RuntimeMode::FullAccess, |_| {});
    let asks = r.thread(RuntimeMode::ApprovalRequired, |_| {});
    for thread in [&full, &asks] {
        let steered = r.run(thread, &[person(), person()]);
        assert_eq!(
            who(&r.host, &steered).await,
            GoatAppCaller::LocalAgent,
            "{thread}"
        );
    }
    for (name, input) in from_outside() {
        for inputs in [
            vec![input.clone()],
            vec![person(), input.clone()],
            vec![input.clone(), person()],
        ] {
            let run = r.run(&full, &inputs);
            assert_eq!(
                who(&r.host, &run).await,
                GoatAppCaller::LocalAgent,
                "{name}"
            );
            // Changing what is installed is another matter than using it.
            assert!(
                owner_only(&r.host, &run, Some("open")).await.is_ok(),
                "{name}"
            );
        }
        let run = r.run(&full, &[person(), input.clone()]);
        let change = owner_only(&r.host, &run, Some("install_github")).await;
        assert_eq!(change.unwrap_err().reason, "not_allowed", "{name}");
        let run = r.run(&asks, &[person(), input]);
        assert_eq!(
            who(&r.host, &run).await,
            GoatAppCaller::ExternalAcp,
            "{name}"
        );
    }
}

/// The owner's bots and the work they start keep the apps too, until the bot is archived.
#[tokio::test]
async fn an_active_bot_of_the_owner_keeps_its_apps() {
    let r = Rig::open().await;
    let bot = r.host.bots_snapshot().remove(0);
    let work = r.thread(RuntimeMode::FullAccess, |new| {
        new.bot_id = Some(bot.bot_id.clone())
    });
    let run = r.run(&work, &[json!({"from": {"kind": "system"}})]);
    assert_eq!(who(&r.host, &run).await, GoatAppCaller::Bot);

    // A thread of its own, which a schedule may begin.
    let own = r.thread(RuntimeMode::FullAccess, |new| {
        new.kind = ThreadKind::Bot;
        new.bot_id = Some(bot.bot_id.clone());
    });
    let own = r.run(&own, &[json!({"from": {"kind": "system"}})]);
    assert_eq!(who(&r.host, &own).await, GoatAppCaller::Bot);
    for spoil in [
        (|bot| bot.archived_at = Some("2027-01-01T00:00:00Z".into()))
            as fn(&mut goat2_contracts::bot::BotProfile),
        |bot| (bot.archived_at, bot.trust_origin) = (None, BotTrustOrigin::Organization),
    ] {
        crate::bot::registry::update_bot(&r.host, &bot.bot_id, spoil).unwrap();
        for run in [&run, &own] {
            assert_eq!(who(&r.host, run).await, GoatAppCaller::ExternalAcp);
        }
    }
}

/// A thread without a link to the agent that began it is no better than that agent, also once the owner writes there.
#[tokio::test]
async fn a_thread_without_a_link_still_has_its_starter() {
    let r = Rig::open().await;
    let full = |r: &Rig| r.thread(RuntimeMode::FullAccess, |_| {});
    let mine = full(&r);
    r.run(&mine, &[person()]);
    let begun_by = |sender: Option<&ThreadId>| {
        let mut input =
            json!({"from": {"kind": "user"}, "createdBy": "agent", "creationSource": "mcp"});
        if let Some(sender) = sender {
            input["senderThreadId"] = json!(sender);
        }
        input
    };
    let elsewhere = full(&r);
    r.run(&elsewhere, &[begun_by(None)]);
    let woken = full(&r);
    let run = r.run(&woken, &[json!({"from": {"kind": "system"}})]);
    assert_eq!(who(&r.host, &run).await, GoatAppCaller::ExternalAcp);
    for (sender, expected) in [
        (Some(&mine), GoatAppCaller::LocalAgent),
        (Some(&elsewhere), GoatAppCaller::ExternalAcp),
        (None, GoatAppCaller::ExternalAcp),
    ] {
        let thread = full(&r);
        r.run(&thread, &[begun_by(sender)]);
        let run = r.run(&thread, &[person(), json!({"from": {"kind": "system"}})]);
        assert_eq!(who(&r.host, &run).await, expected, "{sender:?}");
    }
}

/// A thread the owner launched from another machine of theirs uses the apps here, and so does what it starts. One of a
/// machine that may not start work here does not.
#[tokio::test]
async fn a_launch_from_the_owners_other_machine_uses_apps() {
    let r = Rig::open().await;
    let launch = || {
        serde_json::from_value(json!({
            "kind": "launch", "threadId": "thr_hub", "environmentId": HUB,
            "environmentLabel": null, "threadTitle": null, "via": "thread_launch"
        }))
        .unwrap()
    };
    let thread = r.thread(RuntimeMode::FullAccess, |new| {
        new.launched_by = Some(launch())
    });
    let child = r.thread(RuntimeMode::FullAccess, |new| {
        new.kind = ThreadKind::Worker;
        new.parent = Some(goat2_contracts::ParentRef::new(
            thread.clone(),
            goat2_contracts::ItemId::new("item"),
        ));
    });
    let agent = json!({"from": {"kind": "user"}, "createdBy": "agent", "creationSource": "mcp"});
    let runs = [&thread, &child].map(|thread| r.run(thread, std::slice::from_ref(&agent)));
    for run in &runs {
        assert_eq!(who(&r.host, run).await, GoatAppCaller::ExternalAcp);
    }

    let binding = json!({
        "threadId": thread, "originPeerNodeId": HUB, "originPeerName": "hub", "originThreadId": "thr_hub",
        "correlationId": "corr", "notifyOnCompletion": false, "reportDelivery": "none", "workKind": "launch",
        "runtimeModeCeiling": "full-access", "nextReportSeq": 0, "createdAt": "2027-01-01T00:00:00Z",
        "personalOrigin": true
    });
    let dispatch = r.host.remote_dispatch();
    let binding = serde_json::from_value(binding).unwrap();
    {
        let mut remote = dispatch.state.lock().unwrap();
        (remote.persisted.origin_bindings).insert(thread.as_str().to_owned(), binding);
    }
    let access = goat2_host_peer::access::PeerAccess::new("node-here");
    access.set_members(["node-here", HUB].map(str::to_owned).into());
    let secrets = r.host.secrets_state().memory();
    secrets.set_peer_access(Some(access));
    for run in &runs {
        assert_eq!(who(&r.host, run).await, GoatAppCaller::LocalAgent);
    }
    // The owner takes the trust in that machine back.
    secrets.set_peer_access(None);
    assert_eq!(who(&r.host, &runs[0]).await, GoatAppCaller::ExternalAcp);
}

/// A step that a batch sent too late is not judged by the run that came after it.
#[tokio::test]
async fn the_page_of_an_app_is_open_to_the_run_of_the_batch_and_closed_with_its_thread() {
    use crate::app_page_control::caller;
    use crate::screen::claim_run::scope;
    let rig = Rig::open().await;
    let thread = rig.thread(RuntimeMode::FullAccess, |_| {});
    let older = rig.run(&thread, &[person()]).run_id;
    let now = rig.run(&thread, &[person()]).run_id;
    let asks = async |run: &RunId| {
        let found = scope(run.as_str(), async { caller(&rig.host, &thread) }).await;
        found.map(|caller| caller.run_id)
    };
    assert_eq!(asks(&now).await, Some(now.clone()));
    assert_eq!(asks(&older).await, None);
    assert!(
        caller(&rig.host, &thread).is_none(),
        "a batch without a run"
    );
    let archived = json!([{"type": "thread.changed", "archivedAt": "2027-01-01T00:00:00.000Z"}]);
    rig.host
        .append(&thread, serde_json::from_value(archived).unwrap())
        .unwrap();
    assert_eq!(asks(&now).await, None);
}
