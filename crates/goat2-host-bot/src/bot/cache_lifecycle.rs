//! B-13 Part B on the host: the bot prompt-cache lifecycle ([goat2_host_ports::bot::cache_lifecycle]).
//! The bot services own the hook (a [super::cache_keepwarm::BotCacheLifecycleManager] by default):
//! a completed bot turn arms its bot's cache policy, new input on the thread ends what is armed,
//! the card serves the hook's status (`ThreadCard.cacheKeepWarm`), and the hook's requests go
//! through [HostCachePort] to the thread's engine factory, never as a message in the thread.
//! Host-core only forwards (`BotRuntime::cache_keepwarm_status`, `cache_policy_changed`,
//! `cache_keepwarm_supported`) and never depends on this crate.

use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use goat2_contracts::{
    BotProfile, CacheKeepWarmStatus, ProviderAuthSource, RunOutcome, ThreadCard, ThreadId,
    ThreadKind,
};
use goat2_host_ports::bot::cache_lifecycle::{
    BotCacheLifecycleHook, CACHE_TTL_MS, CacheLifecyclePort, CachePingUsage, CacheRequestError,
    CacheTtlClass, CacheTurnSettled,
};

use super::HostBots;
use crate::core::{Host, WeakHost};
use crate::engine::{EngineError, EngineFactory};

/// The 5-minute cache of a metered API key.
const METERED_CACHE_TTL_MS: u64 = 5 * 60_000;
/// The provider driver whose subscription sign-in gets the 1-hour prompt cache.
pub const ONE_HOUR_CACHE_DRIVER: &str = "claudeAgent";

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

/// A bot run finished: a completed turn arms its bot's cache policy, if it has one; a bot without
/// one is forgotten.
pub(crate) fn run_finished(host: &Host, thread: &ThreadId, outcome: &RunOutcome) {
    if *outcome != RunOutcome::Completed {
        return;
    }
    let Some(bot) = super::registry::bot_of_thread(host, thread) else {
        return;
    };
    let hook = hook(host);
    let Some(policy) = bot.cache_policy.filter(|p| p.any_enabled()) else {
        hook.forget(thread);
        return;
    };
    let Some(card) = host.store().card(thread) else {
        return;
    };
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
    /// idle, its bot still has this part of the policy on, and its instance still has the 1-hour
    /// cache. Busy while a run is active or input waits; never sent otherwise.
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
        let policy = super::registry::bot_of_thread(&host, thread).and_then(|b| b.cache_policy);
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
