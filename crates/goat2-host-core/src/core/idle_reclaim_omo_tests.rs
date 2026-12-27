//! An omo engine that still waits for work of its own after a turn (goat2-releases#4): the real host actor and
//! the real Pi driver on a scripted --mode rpc process. The process stays while the engine says it waits, its
//! late wake runs as a turn, an engine that waits for nothing or for a person is reclaimed as before, and a
//! stop that ends the wait says so in the thread.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ClientFrame, LogEvent, NotifyKind, RunOutcome, ThreadId, TurnItemBody};
use goat2_engine_sdk::pi::{PiFactory, PiProfile};

use super::{Host, HostOptions};
use crate::api::WsHost;
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

/// Answers get_state with the fields in the file state. Each prompt runs one short turn and then reports the
/// lifecycle in the file after. The file die ends it. The file wake is its monitor firing: as omo does, it says
/// done and quiet at once and starts the wake's turn a second later.
const OMO: &str = r#"#!/bin/sh
cd "$(dirname "$0")" || exit 1
if [ "$1" = --version ]; then echo 5.1.193; exit 0; fi
# The host names the thread with a process of its own.
case " $* " in *' --no-session '*) exit 1 ;; esac
echo start >> starts
main=$$
(
    while :; do
        if [ -f die ]; then kill -9 $main; exit 0; fi
        if [ -f wake ]; then
            rm wake
            echo ',"lifecycle":{"state":"done","seq":9},"quiescence":{"quiet":true,"blockers":[]}' > state
            echo '{"type":"session_lifecycle","sessionId":"s","lifecycle":{"state":"done","seq":9}}'
            sleep 1
            echo '{"type":"agent_start"}'
            echo '{"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":"WOKE"}}'
            echo '{"type":"agent_settled"}'
        fi
        sleep 0.05
    done
) &
ok() { printf '{"type":"response","id":"%s","success":true,"data":%s}\n' "$id" "$1"; }
while IFS= read -r line; do
    id=$(printf '%s\n' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
    case "$line" in
        *'"type":"get_protocol_info"'*)
            ok '{"capabilities":["session_model_scope","set_permission_preset_v1","session_lifecycle"]}' ;;
        *'"type":"get_state"'*)
            echo read >> reads
            ok '{"sessionFile":"/s.jsonl","isStreaming":false,"pendingMessageCount":0,"model":{"provider":"p","id":"a"}'"$(cat state)"'}' ;;
        *'"type":"prompt"'*)
            ok '{"disposition":"started"}'
            echo '{"type":"agent_start"}'
            cp after state
            echo '{"type":"agent_settled"}' ;;
        *) ok '{}' ;;
    esac
done
"#;

struct T {
    host: Host,
    omo: PathBuf,
    _dir: tempfile::TempDir,
}

/// A host whose idle engines stop after 200 ms. After its turn the engine answers get_state with after.
async fn open(after: &str) -> T {
    let dir = tempfile::tempdir().unwrap();
    let omo = dir.path().join("omo-home");
    std::fs::create_dir(&omo).unwrap();
    std::fs::write(omo.join("omo"), OMO).unwrap();
    std::fs::set_permissions(omo.join("omo"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(omo.join("state"), "").unwrap();
    std::fs::write(omo.join("after"), after).unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let opts = HostOptions {
        idle_stop: Duration::from_millis(200),
        idle_stop_unfocused: Duration::from_millis(200),
        actor_idle_retention: None,
        memory_sample: Duration::from_secs(3600),
        auto_settle_after: None,
        ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
    };
    let factory = PiFactory::new(PiProfile::Omo)
        .with_binary(omo.join("omo"))
        .with_cache_dir(dir.path().join("cache"));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, Arc::new(store), Arc::new(factory), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    T {
        host,
        omo,
        _dir: dir,
    }
}

impl T {
    async fn start(&self) -> ThreadId {
        let frame: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "start_thread", "reqId": "r", "clientRequestId": "start", "kind": "user", "title": "t",
            "modelSelection": {"instanceId": "codex", "model": "p/a"}, "runtimeMode": "full-access",
            "cwd": "/tmp", "text": "start a monitor and end your turn"
        }))
        .unwrap();
        let id = self.host.command(frame).await.unwrap().thread_id.unwrap();
        until("the first run", || self.outcomes(&id).len() == 1).await;
        let events = self.events(&id);
        assert_eq!(self.outcomes(&id), [RunOutcome::Completed], "{events:?}");
        id
    }

    fn events(&self, id: &ThreadId) -> Vec<LogEvent> {
        let lines = self.host.inner.store.read_after(id, 0).unwrap();
        lines.iter().map(|line| line.event.clone()).collect()
    }

    fn outcomes(&self, id: &ThreadId) -> Vec<RunOutcome> {
        let ended = |event| match event {
            LogEvent::RunFinished(run) => Some(run.outcome),
            _ => None,
        };
        self.events(id).into_iter().filter_map(ended).collect()
    }

    fn notices(&self, id: &ThreadId) -> Vec<String> {
        let notice = |event| match event {
            LogEvent::UserNotified(n) if n.kind == NotifyKind::Notice => Some(n.text),
            _ => None,
        };
        self.events(id).into_iter().filter_map(notice).collect()
    }

    fn alive(&self, id: &ThreadId) -> bool {
        self.host.inner.sessions.lock().unwrap().contains_key(id)
    }

    fn lines(&self, file: &str) -> usize {
        let text = std::fs::read_to_string(self.omo.join(file)).unwrap_or_default();
        text.lines().count()
    }

    fn touch(&self, file: &str) {
        std::fs::write(self.omo.join(file), "").unwrap();
    }

    /// The engine was asked at three more idle checks and still runs.
    async fn stays(&self, id: &ThreadId) {
        let before = self.lines("reads");
        until("three idle checks, or the engine's end", || {
            !self.alive(id) || self.lines("reads") >= before + 3
        })
        .await;
        assert!(self.alive(id), "the engine was stopped while it waited");
    }
}

async fn until(what: &str, f: impl Fn() -> bool) {
    let polled = tokio::time::timeout(Duration::from_secs(20), async {
        while !f() {
            // discipline-allow: test-fixed-sleep polls a condition; the 20 s timeout is only a hang guard
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(polled.is_ok(), "timed out waiting for: {what}");
}

/// What omo 5.1.193 answers after a turn that left a monitor running (goat2-releases#4).
const MONITOR: &str = r#","lifecycle":{"state":"waiting_background","seq":4,"waitingOn":{"children":0,"background":[{"source":"terminal-monitors","activeCount":1}],"human":[]}},"quiescence":{"version":1,"quiet":false,"reason":"blocked","blockers":["session_work","background"]}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_engine_that_waits_for_a_monitor_stays_and_its_late_wake_runs() {
    let t = open(MONITOR).await;
    let id = t.start().await;
    t.stays(&id).await;
    t.touch("wake");
    until("the wake's run", || t.outcomes(&id).len() == 2).await;
    assert_eq!(t.outcomes(&id)[1], RunOutcome::Completed);
    let woke = |event: &LogEvent| {
        matches!(event, LogEvent::ItemCompleted(line)
            if matches!(&line.item.body, TurnItemBody::AssistantMessage { text, .. } if text == "WOKE"))
    };
    assert!(t.events(&id).iter().any(woke), "{:?}", t.events(&id));
    assert_eq!(t.lines("starts"), 1, "the same process ran the wake");
    // Nothing is left to wait for, so the engine goes like any other, and nothing was lost.
    until("reclaimed", || !t.alive(&id)).await;
    assert_eq!(t.notices(&id), [] as [String; 0]);
    t.host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_engine_that_waits_for_nothing_or_for_a_person_is_reclaimed() {
    for after in [
        "",
        r#","lifecycle":{"state":"done","seq":4},"quiescence":{"quiet":true,"reason":"ended","blockers":[]}"#,
        r#","lifecycle":{"state":"waiting_human","seq":4,"waitingOn":{"children":0,"background":[],"human":[{"kind":"question"}]}},"quiescence":{"quiet":false,"reason":"blocked","blockers":["question"]}"#,
    ] {
        let t = open(after).await;
        let id = t.start().await;
        until("reclaimed", || !t.alive(&id)).await;
        assert_eq!(t.notices(&id), [] as [String; 0], "{after}");
        t.host.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_that_ends_a_wait_says_so_once_in_the_thread() {
    for how in ["sign-out", "crash", "host shutdown"] {
        let t = open(MONITOR).await;
        let id = t.start().await;
        t.stays(&id).await;
        match how {
            "sign-out" => assert_eq!(t.host.stop_sessions_for_instance("codex").await, 1),
            "crash" => {
                t.touch("die");
                until("the engine's end", || !t.alive(&id)).await;
            }
            _ => {}
        }
        t.host.shutdown().await;
        let notices = t.notices(&id);
        assert_eq!(notices.len(), 1, "{how}: {notices:?}");
        assert!(
            notices[0].starts_with("OmO stopped with 1 background task still running."),
            "{how}: {notices:?}"
        );
    }
}
