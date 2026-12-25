//! B-13 Part B on the host: the bot prompt-cache lifecycle ([goat2_host_ports::bot::cache_lifecycle]).
//! The bot services own the hook (a [super::cache_keepwarm::BotCacheLifecycleManager] by default):
//! a completed bot turn arms its bot's cache policy, new input on the thread ends what is armed,
//! the card serves the hook's status (`ThreadCard.cacheKeepWarm`), and the hook's requests go
//! through [HostCachePort] to the thread's engine factory, never as a message in the thread.
//! Host-core only forwards (`BotRuntime::cache_keepwarm_status`, `cache_policy_changed`,
//! `cache_keepwarm_supported`) and never depends on this crate.
//!
//! Only opted-in, open and recently active threads are ever served. A turn arms only when its
//! run was started by a person's own message ([person_turn]: never a routine, webhook, board
//! wake, agent, child or usage-limit retry), and only on an open thread ([thread_open]: neither
//! the thread nor its bot archived, a chat tab not closed). Dispatch checks openness again. The
//! armed window (at most [goat2_host_ports::bot::cache_lifecycle::MAX_WINDOW_MINUTES]) counts
//! from that person's turn, so an idle or background thread is never pinged. Threads without an
//! opt-in source (every non-bot thread today) are never armed.

use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use goat2_contracts::{
    BotProfile, CacheKeepWarmStatus, LogEvent, ProviderAuthSource, RunId, RunOutcome, ThreadCard,
    ThreadId, ThreadKind,
};
use goat2_host_ports::bot::cache_lifecycle::{
    BotCacheLifecycleHook, CACHE_TTL_MS, CacheLifecyclePort, CachePingUsage, CacheRequestError,
    CacheTtlClass, CacheTurnSettled,
};
use goat2_host_ports::core::queue_policy::is_person_authored;
use goat2_host_ports::core::usage_limit::retry_origin_run_of_input;

use super::HostBots;
use crate::core::{Host, WeakHost};
use crate::engine::{EngineError, EngineFactory};

/// The 5-minute cache of a metered API key.
const METERED_CACHE_TTL_MS: u64 = 5 * 60_000;
/// The provider driver whose subscription sign-in gets the 1-hour prompt cache.
pub const ONE_HOUR_CACHE_DRIVER: &str = "claudeAgent";
/// How many of the newest log lines [person_turn] reads for the run's start and its inputs.
const PERSON_TURN_PAGE: usize = 400;

/// The bot services' cache lifecycle hook; tests swap it ([set_hook]) before host start.
pub struct HookSlot(RwLock<Arc<dyn BotCacheLifecycleHook>>);

impl Default for HookSlot {
    fn default() -> Self {
        Self(RwLock::new(Arc::new(
            super::cache_keepwarm::BotCacheLifecycleManager::new(),
        )))
    }
}

impl std::fmt::Debug for HookSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HookSlot")
    }
}

impl HookSlot {
    pub(crate) fn get(&self) -> Arc<dyn BotCacheLifecycleHook> {
        Arc::clone(
            &self
                .0
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }
}

/// Replaces the host's cache lifecycle hook (tests; call before `Host::start`).
pub fn set_hook(host: &Host, hook: Arc<dyn BotCacheLifecycleHook>) {
    *host
        .bot_services()
        .cache_lifecycle
        .0
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = hook;
}

fn hook(host: &Host) -> Arc<dyn BotCacheLifecycleHook> {
    host.bot_services().cache_lifecycle.get()
}

/// Host start: the hook gets its port.
pub(crate) fn start(host: &Host) {
    hook(host).start(Arc::new(HostCachePort {
        host: host.downgrade(),
    }));
}

/// Host shutdown: every armed task ends.
pub(crate) fn shutdown(host: &Host) {
    hook(host).shutdown();
}

/// New input on a bot thread: whatever is armed there ends at once.
pub(crate) fn activity(host: &Host, card: &ThreadCard) {
    if card.kind == ThreadKind::Bot {
        hook(host).activity(&card.id);
    }
}

/// The engine factory of an instance when it serves keepwarm and expiry compaction (asked without
/// preparing a start: no folders, permissions or secrets).
fn supporting_factory(host: &Host, instance: &str) -> Option<Arc<dyn EngineFactory>> {
    host.providers_service()
        .factory_of_instance(instance)
        .filter(|factory| factory.supports_cache_keepwarm())
}

/// `host_status.botCacheKeepwarm`: an engine of this host serves keepwarm and expiry compaction.
pub(crate) fn supported(host: &Host) -> bool {
    host.providers_service().current().is_some_and(|list| {
        list.iter()
            .any(|entry| supporting_factory(host, entry.instance_id.as_str()).is_some())
    })
}

/// Which cache the sign-in gets: only a Claude subscription sign-in has the 1-hour cache;
/// another provider's subscription (ChatGPT, ...) is not known to, so it is never pinged.
pub fn ttl_class_of(driver: &str, auth: Option<ProviderAuthSource>) -> CacheTtlClass {
    match auth {
        Some(ProviderAuthSource::SubscriptionOauth) if driver == ONE_HOUR_CACHE_DRIVER => {
            CacheTtlClass::OneHourSubscription
        }
        Some(ProviderAuthSource::ByokApiKey) => CacheTtlClass::FiveMinuteMetered,
        _ => CacheTtlClass::Unknown,
    }
}

fn instance_ttl_class(host: &Host, card: &ThreadCard) -> CacheTtlClass {
    let list = host.providers_service().current();
    let entry = list.as_deref().and_then(|list| {
        list.iter()
            .find(|e| e.instance_id == card.engine.provider_instance_id)
    });
    entry.map_or(CacheTtlClass::Unknown, |e| {
        ttl_class_of(
            &e.driver,
            e.capability_manifest.as_ref().and_then(|m| m.auth_source),
        )
    })
}

/// The thread is open: neither it nor its bot is archived, and it is the bot's own chat or a
/// chat tab that is not closed. Read from the bot's stored profile: the chat view
/// `bot_of_thread` returns names the tab as its `session_thread_id`.
fn thread_open(host: &Host, view: &BotProfile, card: &ThreadCard) -> bool {
    host.bot(&view.bot_id)
        .is_some_and(|bot| chat_open(&bot, &card.id, card.archived_at.is_some()))
}

/// [thread_open] by the thread's id and whether it is archived. A chat tab is open only while it
/// is not closed, whatever `session_thread_id` says.
fn chat_open(bot: &BotProfile, thread: &ThreadId, archived: bool) -> bool {
    if archived || bot.archived_at.is_some() {
        return false;
    }
    match bot.chat_tabs.iter().find(|tab| tab.thread_id == *thread) {
        Some(tab) => tab.closed_at.is_none(),
        None => bot.session_thread_id == *thread,
    }
}

/// `run` was started by a person's own message: one of the inputs its `run.started` names is
/// person-authored (a person in the app or a chat channel; never an agent, MCP tool, child, system
/// or routine input) and not a usage-limit retry. A run whose start or inputs `events` does not
/// show counts as not a person's.
pub fn person_turn<'a>(events: impl IntoIterator<Item = &'a LogEvent>, run: &RunId) -> bool {
    let events: Vec<&LogEvent> = events.into_iter().collect();
    let Some(inputs) = events.iter().find_map(|event| match event {
        LogEvent::RunStarted(started) if &started.run_id == run => Some(&started.input_ids),
        _ => None,
    }) else {
        return false;
    };
    events.iter().any(|event| {
        matches!(event, LogEvent::InputAccepted(input)
            if inputs.contains(&input.input_id)
                && is_person_authored(
                    &input.from,
                    input.created_by.as_ref(),
                    input.sender_thread_id.as_ref(),
                    input.creation_source.as_ref(),
                )
                && retry_origin_run_of_input(&input.input_id).is_none())
    })
}

fn run_was_person_turn(host: &Host, thread: &ThreadId, run: &RunId) -> bool {
    let store = host.store();
    let last = store.last_seq(thread).unwrap_or(0);
    store
        .read_page(thread, last + 1, PERSON_TURN_PAGE)
        .is_ok_and(|(lines, _)| person_turn(lines.iter().map(|l| &l.event), run))
}

/// A bot run finished: a completed person's turn on an open thread arms its bot's cache policy,
/// if it has one; anything else forgets the thread.
pub(crate) fn run_finished(host: &Host, thread: &ThreadId, run: &RunId, outcome: &RunOutcome) {
    if *outcome != RunOutcome::Completed {
        return;
    }
    let Some(bot) = super::registry::bot_of_thread(host, thread) else {
        return;
    };
    let hook = hook(host);
    let Some(policy) = bot.cache_policy.clone().filter(|p| p.any_enabled()) else {
        hook.forget(thread);
        return;
    };
    let Some(card) = host.store().card(thread) else {
        return;
    };
    // Only an open thread a person just used: never a background, routine or archived one.
    if !thread_open(host, &bot, &card) || !run_was_person_turn(host, thread, run) {
        hook.forget(thread);
        return;
    }
    // Nothing is armed for an engine that cannot send the requests.
    if supporting_factory(host, card.engine.provider_instance_id.as_str()).is_none() {
        hook.forget(thread);
        return;
    }
    let ttl_class = instance_ttl_class(host, &card);
    hook.turn_settled(CacheTurnSettled {
        thread: thread.clone(),
        provider_instance_id: card.engine.provider_instance_id.clone(),
        ttl_class,
        cache_ttl_ms: match ttl_class {
            CacheTtlClass::OneHourSubscription => CACHE_TTL_MS,
            _ => METERED_CACHE_TTL_MS,
        },
        used_tokens: card.context_usage.as_deref().map_or(0, |u| u.used_tokens),
        policy,
    });
}

/// `ThreadCard.cacheKeepWarm` of a bot thread.
pub(crate) fn status(state: &super::BotState, thread: &ThreadId) -> Option<CacheKeepWarmStatus> {
    state.cache_lifecycle.get().status(thread)
}

/// `update_bot.cachePolicy` changed (shorter, partly off or off): every chat of the bot forgets
/// what was armed under the old policy; the next completed turn arms the new one.
pub(crate) fn policy_changed(host: &Host, bot: &BotProfile) {
    let hook = hook(host);
    let tabs = bot.chat_tabs.iter().map(|t| &t.thread_id);
    for thread in std::iter::once(&bot.session_thread_id).chain(tabs) {
        hook.forget(thread);
    }
}

/// What the hook's requests go through. It holds the host weakly: it never keeps it alive.
pub struct HostCachePort {
    host: WeakHost,
}

const NOT_SENT: CacheRequestError = CacheRequestError::Failed {
    dispatched: false,
    usage: None,
};

impl HostCachePort {
    /// The thread's engine factory and conversation, checked again at dispatch: the thread is
    /// idle and still open, its bot still has this part of the policy on, and its instance still
    /// has the 1-hour cache. Busy while a run is active or input waits; never sent otherwise.
    fn authorized(
        &self,
        thread: &ThreadId,
        compact: bool,
    ) -> Result<(Arc<dyn EngineFactory>, goat2_contracts::EngineRef), CacheRequestError> {
        let host = self.host.upgrade().ok_or(NOT_SENT)?;
        if host.runtime_of(thread).is_some_and(|rt| rt.busy) {
            return Err(CacheRequestError::Busy);
        }
        let card = host.store().card(thread).ok_or(NOT_SENT)?;
        let bot = super::registry::bot_of_thread(&host, thread).ok_or(NOT_SENT)?;
        if !thread_open(&host, &bot, &card) {
            return Err(NOT_SENT);
        }
        let policy = bot.cache_policy;
        let on = policy.is_some_and(|p| {
            if compact {
                p.expiry_compaction_enabled
            } else {
                p.keepwarm_window_minutes.is_some()
            }
        });
        if !on || instance_ttl_class(&host, &card) != CacheTtlClass::OneHourSubscription {
            return Err(NOT_SENT);
        }
        if !host.may_send_thread_to(thread, &card.engine.model_selection) {
            return Err(NOT_SENT);
        }
        let engine_ref = card.engine_ref.clone().ok_or(NOT_SENT)?;
        let factory = supporting_factory(&host, card.engine.provider_instance_id.as_str())
            .ok_or(CacheRequestError::Unsupported)?;
        Ok((factory, engine_ref))
    }
}

fn dispatched(thread: &ThreadId, err: EngineError) -> CacheRequestError {
    match err {
        EngineError::Unsupported(_) => CacheRequestError::Unsupported,
        err => {
            tracing::info!(target: "goat2_host_core::bot", %thread, %err, "bot cache request failed");
            CacheRequestError::Failed {
                dispatched: true,
                usage: None,
            }
        }
    }
}

#[async_trait]
impl CacheLifecyclePort for HostCachePort {
    /// One cache-only request on the thread's conversation: the cached prefix with zero user
    /// text and zero tools, never in the transcript ([EngineFactory::cache_keepwarm_ping]).
    async fn keepwarm_ping(&self, thread: &ThreadId) -> Result<CachePingUsage, CacheRequestError> {
        let (factory, engine_ref) = self.authorized(thread, false)?;
        let u = factory
            .cache_keepwarm_ping(&engine_ref)
            .await
            .map_err(|err| dispatched(thread, err))?;
        Ok(CachePingUsage {
            cache_read_tokens: u.cache_read_tokens,
            cache_write_tokens: u.cache_write_tokens,
            input_tokens: u.input_tokens,
            output_tokens: u.output_tokens,
        })
    }

    /// The conversation's compaction, outside any turn and without a message in the thread
    /// ([EngineFactory::cache_expiry_compact]).
    async fn expiry_compact(&self, thread: &ThreadId) -> Result<(), CacheRequestError> {
        let (factory, engine_ref) = self.authorized(thread, true)?;
        factory
            .cache_expiry_compact(&engine_ref)
            .await
            .map_err(|err| dispatched(thread, err))
    }

    fn status_changed(&self, thread: &ThreadId) {
        if let Some(host) = self.host.upgrade() {
            host.refresh_overlay_card(thread);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn events(value: serde_json::Value) -> Vec<LogEvent> {
        serde_json::from_value(value).unwrap()
    }

    fn accepted(id: &str, extra: serde_json::Value) -> serde_json::Value {
        let mut input = json!({
            "type": "input.accepted", "inputId": id, "clientRequestId": id,
            "from": {"kind": "user"}, "mode": "followup", "text": "hi"
        });
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        input
    }

    fn started(run: &str, inputs: &[&str]) -> serde_json::Value {
        json!({"type": "run.started", "runId": run, "inputIds": inputs, "generation": 1,
               "engineRef": null})
    }

    #[test]
    fn only_a_run_a_person_started_counts_as_recent_activity() {
        let run = RunId::new("r1".to_owned());
        let person = events(json!([accepted("a", json!({})), started("r1", &["a"])]));
        assert!(person_turn(&person, &run));
        // Background and automated starts never arm: system (routines, board wakes, webhooks),
        // a child's report, an agent's or MCP tool's message, another thread's agent.
        for extra in [
            json!({"from": {"kind": "system"}}),
            json!({"from": {"kind": "child", "threadId": "t-child"}}),
            json!({"createdBy": "agent"}),
            json!({"creationSource": "mcp"}),
            json!({"senderThreadId": "t-other"}),
        ] {
            let lines = events(json!([accepted("a", extra.clone()), started("r1", &["a"])]));
            assert!(!person_turn(&lines, &run), "{extra}");
        }
        // A person's message that is not this run's input does not count.
        let other = events(json!([accepted("a", json!({})), started("r1", &["b"])]));
        assert!(!person_turn(&other, &run));
        // A run whose start the page does not show does not count.
        assert!(!person_turn(
            &events(json!([accepted("a", json!({}))])),
            &run
        ));
        // A batch with a person's message among automated ones is the person's turn.
        let mixed = events(json!([
            accepted("s", json!({"from": {"kind": "system"}})),
            accepted("a", json!({})),
            started("r1", &["s", "a"])
        ]));
        assert!(person_turn(&mixed, &run));
    }

    fn bot() -> BotProfile {
        serde_json::from_value(json!({
            "botId": "b", "name": "B", "purpose": "chat",
            "face": {"shape": "round", "color": "#000", "goat": false},
            "role": "member", "sessionThreadId": "t-main",
            "defaultModelSelection": {"instanceId": "codex", "model": "m"},
            "chatTabs": [
                {"threadId": "t-tab"},
                {"threadId": "t-closed", "closedAt": "2026-12-18T00:00:00Z"}
            ],
            "createdAt": "2026-12-18T00:00:00Z"
        }))
        .unwrap()
    }

    #[test]
    fn only_an_open_thread_is_served() {
        let mut bot = bot();
        let id = |s: &str| ThreadId::new(s.to_owned());
        assert!(chat_open(&bot, &id("t-main"), false), "the bot's own chat");
        assert!(chat_open(&bot, &id("t-tab"), false), "an open tab");
        assert!(!chat_open(&bot, &id("t-closed"), false), "a closed tab");
        assert!(
            !chat_open(&bot, &id("t-elsewhere"), false),
            "not the bot's chat"
        );
        assert!(!chat_open(&bot, &id("t-main"), true), "an archived thread");
        // The chat view of a closed tab names the tab as its session thread; still closed.
        let mut view = bot.clone();
        view.session_thread_id = id("t-closed");
        assert!(
            !chat_open(&view, &id("t-closed"), false),
            "a closed tab's chat view"
        );
        view.session_thread_id = id("t-tab");
        assert!(
            chat_open(&view, &id("t-tab"), false),
            "an open tab's chat view"
        );
        bot.archived_at = Some("2026-12-18T00:00:00Z".into());
        assert!(!chat_open(&bot, &id("t-main"), false), "an archived bot");
    }

    #[test]
    fn only_a_claude_subscription_gets_the_one_hour_class() {
        use ProviderAuthSource as A;
        assert_eq!(
            ttl_class_of("claudeAgent", Some(A::SubscriptionOauth)),
            CacheTtlClass::OneHourSubscription
        );
        assert_eq!(
            ttl_class_of("codex", Some(A::SubscriptionOauth)),
            CacheTtlClass::Unknown
        );
        assert_eq!(
            ttl_class_of("claudeAgent", Some(A::ByokApiKey)),
            CacheTtlClass::FiveMinuteMetered
        );
        for source in [A::CloudIam, A::EnterpriseGateway, A::LocalOffline] {
            assert_eq!(
                ttl_class_of("claudeAgent", Some(source)),
                CacheTtlClass::Unknown
            );
        }
        assert_eq!(ttl_class_of("claudeAgent", None), CacheTtlClass::Unknown);
    }
}
