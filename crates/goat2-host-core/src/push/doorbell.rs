//! Host-wired [OutputGate] for the push doorbell; the host-free doorbell engine lives in
//! `goat2-host-ports::push::doorbell` (re-exported here so callers keep their paths).

use super::sign::PushKind;
use crate::core::{Host, Inner};
use futures_util::future::BoxFuture;
use goat2_contracts::{AgentNotificationScope, GoatBotAlerts, HostNotificationSettings, ThreadId};
use std::sync::Weak;

pub use goat2_host_ports::push::doorbell::{
    CredentialSource, Doorbell, DoorbellEvent, DoorbellStats, MAX_BADGE_HINT, OutputGate,
    PenCredentials, Timeouts,
};

pub struct HostOutputGate(pub Weak<Inner>);

/// "Only my agents": the thread's whole lineage is the local owner's (the capability walk crosses no
/// boundary) and no thread in it is an external channel, a remote launch or an archived or non-owner bot.
fn owned(inner: &std::sync::Arc<Inner>, thread: &ThreadId) -> bool {
    let host = Host {
        inner: inner.clone(),
    };
    !crate::bot::capabilities::walk_capabilities(&host, thread, false, None).1
        && goat2_host_ports::push::doorbell::owned_lineage(
            thread,
            |id| inner.store.card(id),
            |card| match &card.bot_id {
                Some(id) => host.bot(id),
                None => crate::bot::registry::bot_of_thread(&host, &card.id),
            },
        )
}

impl OutputGate for HostOutputGate {
    fn allowed<'a>(&'a self, thread: &'a ThreadId) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            match self.0.upgrade() {
                Some(inner)
                    if inner.settings.get().notifications.agent_scope()
                        == AgentNotificationScope::OwnedAgentsOnly
                        && !owned(&inner, thread) =>
                {
                    false
                }
                Some(inner) => crate::bot::output_allowed(&Host { inner }, thread)
                    .await
                    .is_ok(),
                None => false,
            }
        })
    }

    fn badge_hint(&self, kind: PushKind) -> Option<u32> {
        let inner = self.0.upgrade()?;
        let owned_only = inner.settings.get().notifications.agent_scope()
            == AgentNotificationScope::OwnedAgentsOnly;
        let newest = inner.store.card_head();
        let route_gen = *inner.bot.state().inbox_gen.borrow();
        let feed = inner.bot.inbox_feed();
        let from_feed = feed
            .settled(newest, route_gen)
            .then(|| {
                feed.watch().and_then(|rx| match &*rx.borrow() {
                    Ok(list) => Some(
                        u32::try_from(
                            list.items
                                .iter()
                                .filter(|item| {
                                    item.counted
                                        && (!owned_only
                                            || item.machine.is_none()
                                                && item.dock.as_ref().is_some_and(|dock| {
                                                    owned(&inner, &dock.thread_id)
                                                }))
                                })
                                .count(),
                        )
                        .unwrap_or(MAX_BADGE_HINT),
                    ),
                    Err(_) => None,
                })
            })
            .flatten();
        let raw = from_feed.unwrap_or_else(|| {
            if owned_only {
                0
            } else {
                inner.store.local_open_asks_count()
            }
        });
        let count = match kind {
            PushKind::NeedsYou if !owned_only => raw.max(1),
            _ => raw,
        };
        Some(count.min(MAX_BADGE_HINT))
    }

    fn notification_settings(&self) -> HostNotificationSettings {
        self.0
            .upgrade()
            .map(|inner| inner.settings.get().notifications)
            .unwrap_or_default()
    }

    fn thread_title(&self, thread: &ThreadId) -> Option<String> {
        self.0.upgrade()?.store.card(thread).map(|card| card.title)
    }

    fn bot_alerts_enabled(&self) -> bool {
        self.0
            .upgrade()
            .is_none_or(|inner| inner.settings.get().goat_bot_alerts != GoatBotAlerts::Off)
    }

    fn has_active_desktop(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|inner| inner.bot.presence().has_active_desktop())
    }

    fn is_viewing_thread(&self, thread: &ThreadId) -> bool {
        self.0.upgrade().is_some_and(|inner| {
            inner
                .bot
                .presence()
                .is_viewing_thread_on_desktop_at(thread.as_str(), std::time::Instant::now())
        })
    }
}
