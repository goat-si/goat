//! B-13 Part B on a live host: a bot's cache policy reaches the installed lifecycle hook when a
//! turn settles, new input ends what is armed, the card serves the hook's status, a policy turned
//! off forgets the thread, and the host port answers busy, unsupported or queues the native
//! compaction.

use std::sync::{Arc, LazyLock, Mutex};

use goat2_contracts::{
    CacheKeepWarmState, CacheKeepWarmStatus, CacheKeepWarmStopReason, CacheLifecycleAction,
    InputSource, LogEvent, ThreadId,
};
use goat2_host_ports::bot::cache_lifecycle::{
    BotCacheLifecycleHook, CacheLifecyclePort, CacheRequestError, CacheTtlClass, CacheTurnSettled,
};
use serde_json::json;

use crate::api::WsHost;

use super::fast_route_tests::{
    command, eventually, finish, host_with_catalog, member, say, turn_models,
};

#[derive(Debug, Clone, PartialEq)]
enum Seen {
    Settled(CacheTurnSettled),
    Activity(ThreadId),
    Forget(ThreadId),
}

#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<Seen>>,
    port: Mutex<Option<Arc<dyn CacheLifecyclePort>>>,
}

static RECORDER: LazyLock<Arc<Recorder>> = LazyLock::new(Default::default);

fn recorder() -> Arc<dyn BotCacheLifecycleHook> {
    RECORDER.clone()
}

impl BotCacheLifecycleHook for Recorder {
    fn start(&self, port: Arc<dyn CacheLifecyclePort>) {
        *self.port.lock().unwrap() = Some(port);
    }
    fn turn_settled(&self, settled: CacheTurnSettled) {
        self.seen.lock().unwrap().push(Seen::Settled(settled));
    }
    fn activity(&self, thread: &ThreadId) {
        self.seen
            .lock()
            .unwrap()
            .push(Seen::Activity(thread.clone()));
    }
    fn forget(&self, thread: &ThreadId) {
        self.seen.lock().unwrap().push(Seen::Forget(thread.clone()));
    }
    fn status(&self, thread: &ThreadId) -> Option<CacheKeepWarmStatus> {
        let stopped = self
            .seen
            .lock()
            .unwrap()
            .iter()
            .any(|s| matches!(s, Seen::Settled(x) if &x.thread == thread));
        stopped.then_some(CacheKeepWarmStatus {
            state: CacheKeepWarmState::Stopped,
            action: CacheLifecycleAction::Keepwarm,
            pings_sent: 1,
            window_ends_at: None,
            next_at: None,
            stopped_reason: Some(CacheKeepWarmStopReason::PingWasCold),
        })
    }
    fn shutdown(&self) {}
}

fn seen_for(thread: &ThreadId) -> Vec<Seen> {
    RECORDER
        .seen
        .lock()
        .unwrap()
        .iter()
        .filter(|s| match s {
            Seen::Settled(x) => &x.thread == thread,
            Seen::Activity(t) | Seen::Forget(t) => t == thread,
        })
        .cloned()
        .collect()
}

fn port() -> Arc<dyn CacheLifecyclePort> {
    RECORDER
        .port
        .lock()
        .unwrap()
        .clone()
        .expect("the host started the hook")
}

/// One test (the recorder is process-wide): arming, activity, card status, the port's answers
/// and forgetting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cache_policy_drives_the_installed_lifecycle_hook() {
    let dir = tempfile::tempdir().unwrap();
    let (host, codex) = host_with_catalog(dir.path(), |h| {
        crate::bot::cache_lifecycle::set_hook(h, recorder())
    })
    .await;
    let bot = member(&host);
    let tid = bot.session_thread_id.clone();
    // Without a policy a settled turn arms nothing and the card carries no status.
    say(&host, &tid, "c-0", "hello").await;
    eventually("first turn", || turn_models(&codex, &tid).len() == 1).await;
    finish(&host, &codex, &tid, "Hi.").await;
    assert!(
        !seen_for(&tid).iter().any(|s| matches!(s, Seen::Settled(_))),
        "{:?}",
        seen_for(&tid)
    );
    let card = host.with_fence(host.store().card(&tid).unwrap());
    assert_eq!(card.cache_keep_warm, None);
    command(
        &host,
        json!({
            "type": "update_bot", "reqId": "cp", "clientRequestId": "cp", "botId": bot.bot_id,
            "cachePolicy": {"keepwarmWindowMinutes": 180, "expiryCompactionEnabled": true}
        }),
    )
    .await
    .unwrap();
    // No engine serves the cache requests yet: a settled turn arms nothing.
    assert!(!crate::api::WsHost::serves_bot_cache_keepwarm(&host));
    codex.set_cache_keepwarm(true);
    assert!(crate::api::WsHost::serves_bot_cache_keepwarm(&host));
    say(&host, &tid, "c-1", "how are you?").await;
    eventually("second turn", || turn_models(&codex, &tid).len() == 2).await;
    assert!(
        seen_for(&tid).contains(&Seen::Activity(tid.clone())),
        "new input is activity"
    );
    // A running turn: the port answers busy for both requests.
    assert_eq!(
        port().keepwarm_ping(&tid).await,
        Err(CacheRequestError::Busy)
    );
    assert_eq!(
        port().expiry_compact(&tid).await,
        Err(CacheRequestError::Busy)
    );
    finish(&host, &codex, &tid, "Fine.").await;
    eventually("the settled turn reached the hook", || {
        seen_for(&tid).iter().any(|s| matches!(s, Seen::Settled(_)))
    })
    .await;
    eventually("the runtime is idle", || {
        !host.runtime_of(&tid).is_some_and(|rt| rt.busy)
    })
    .await;
    let settled = seen_for(&tid)
        .into_iter()
        .find_map(|s| match s {
            Seen::Settled(x) => Some(x),
            _ => None,
        })
        .expect("the settled turn armed the policy");
    assert_eq!(settled.used_tokens, 10_000);
    assert_eq!(settled.policy.keepwarm_window_minutes, Some(180));
    assert!(settled.policy.expiry_compaction_enabled);
    // A Codex subscription is not known to keep a 1-hour cache: never the 1-hour class, so the
    // manager never pings or compacts it on that schedule.
    assert_eq!(settled.ttl_class, CacheTtlClass::Unknown);
    assert_eq!(settled.cache_ttl_ms, 5 * 60_000);
    // The card serves the hook's status.
    let card = host.with_fence(host.store().card(&tid).unwrap());
    assert_eq!(
        card.cache_keep_warm.and_then(|s| s.stopped_reason),
        Some(CacheKeepWarmStopReason::PingWasCold)
    );
    // Idle, but rechecked at dispatch: a Codex sign-in is not the 1-hour class, so neither
    // request is sent, and nothing is ever written to the thread for them.
    let not_sent = Err(CacheRequestError::Failed {
        dispatched: false,
        usage: None,
    });
    assert_eq!(port().keepwarm_ping(&tid).await, not_sent);
    assert_eq!(port().expiry_compact(&tid).await, not_sent.map(|_| ()));
    assert_eq!(turn_models(&codex, &tid).len(), 2, "no compaction turn");
    assert!(
        !host
            .store()
            .read_after(&tid, 0)
            .unwrap()
            .iter()
            .any(|l| matches!(
                &l.event,
                LogEvent::InputAccepted(i) if matches!(i.from, InputSource::System)
            ))
    );
    assert_eq!(codex.cache_requests(), (0, 0));
    // A chat tab a person uses arms; once the tab is closed, its next turn forgets instead of
    // arming (the chat view of a tab names the tab as its session thread, so openness is read
    // from the stored tabs).
    let tab_frame = |key: &str, action| goat2_contracts::ClientFrame::BotChatTab {
        machine: None,
        expected_pool_owner: None,
        req_id: format!("r-{key}"),
        client_request_id: format!("c-{key}"),
        bot_id: bot.bot_id.clone(),
        action,
    };
    let tab = host
        .command(tab_frame(
            "tab-open",
            goat2_contracts::BotChatTabAction::Open {
                title: None,
                model_selection: None,
            },
        ))
        .await
        .expect("open a chat tab")
        .thread_id
        .expect("the tab's thread");
    let settled_on = |t: &ThreadId| {
        seen_for(t)
            .iter()
            .filter(|s| matches!(s, Seen::Settled(_)))
            .count()
    };
    say(&host, &tab, "t-1", "hello from the tab").await;
    eventually("tab turn", || turn_models(&codex, &tab).len() == 1).await;
    finish(&host, &codex, &tab, "Hi.").await;
    eventually("the open tab armed", || settled_on(&tab) == 1).await;
    host.command(tab_frame(
        "tab-close",
        goat2_contracts::BotChatTabAction::Close {
            thread_id: tab.clone(),
        },
    ))
    .await
    .expect("close the chat tab");
    say(&host, &tab, "t-2", "one more").await;
    eventually("closed tab turn", || turn_models(&codex, &tab).len() == 2).await;
    finish(&host, &codex, &tab, "Sure.").await;
    eventually("the closed tab forgot", || {
        seen_for(&tab).contains(&Seen::Forget(tab.clone()))
    })
    .await;
    assert_eq!(
        settled_on(&tab),
        1,
        "a closed tab never arms: {:?}",
        seen_for(&tab)
    );
    // Turning the policy off forgets the thread.
    command(
        &host,
        json!({
            "type": "update_bot", "reqId": "cp-off", "clientRequestId": "cp-off", "botId": bot.bot_id,
            "cachePolicy": {}
        }),
    )
    .await
    .unwrap();
    assert!(seen_for(&tid).contains(&Seen::Forget(tid.clone())));
    host.shutdown().await;
}
