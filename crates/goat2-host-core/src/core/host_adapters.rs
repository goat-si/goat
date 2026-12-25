//! Adapters installed on the host's memory service, providers and ACP registry (R3-SPLIT-HOST-CORE-MCP-MOD).
use super::*;
use crate::bot::capabilities::{board_partition, effective_thread_capabilities};
use crate::engine::acp::{RegistryUsageSink, SignInEnvironment};
use goat2_contracts::{BoardTrustPartition, ProviderUsageSnapshot, bot::BotSessionCapabilities};
use goat2_engine_api::{InteractiveUiEligibility as UiElig, InteractiveUiPolicy};
use std::{collections::BTreeMap, sync::Weak};

pub(super) struct HostMemoryLabels(pub(super) Weak<Inner>);
impl crate::memory::MemoryLabelResolver for HostMemoryLabels {
    fn project_names(&self) -> Vec<(String, String)> {
        let Some(p) = self
            .0
            .upgrade()
            .and_then(|i| i.forge.projects().as_ref().ok().cloned())
        else {
            return Vec::new();
        };
        p.list(false)
            .into_iter()
            .map(|x| (x.id.as_str().to_owned(), x.title.as_str().to_owned()))
            .collect()
    }
    fn thread_title(&self, thread_id: &str) -> Option<String> {
        self.0
            .upgrade()?
            .store
            .card(&ThreadId::new(thread_id))
            .map(|c| c.title)
    }
    fn bot_name(&self, bot_id: &str) -> Option<String> {
        let i = self.0.upgrade()?;
        let bots = i.bot.lock_bots().unwrap_or_else(|p| p.into_inner());
        bots.iter()
            .find(|b| b.bot_id.as_str() == bot_id)
            .map(|b| b.name.clone())
    }
}

pub(super) struct SignInValues(pub(super) Weak<Inner>);
impl SignInValues {
    fn host(&self) -> Result<Host, String> {
        self.0
            .upgrade()
            .map(|inner| Host { inner })
            .ok_or_else(|| "GOAT 2 is stopping.".into())
    }
}
impl SignInEnvironment for SignInValues {
    fn store(&self, id: &str, values: BTreeMap<String, String>) -> Result<(), String> {
        let h = self.host()?;
        h.inner.providers.store_sign_in_environment(&h, id, values)
    }
    fn forget(&self, id: &str) -> Result<Vec<String>, String> {
        let h = self.host()?;
        h.inner.providers.forget_sign_in_environment(&h, id)
    }
}
impl goat2_engine_api::SignInEnvironmentStore for SignInValues {
    fn store(&self, id: &str, values: BTreeMap<String, String>) -> Result<(), String> {
        SignInEnvironment::store(self, id, values)
    }
    fn forget(&self, id: &str) -> Result<Vec<String>, String> {
        SignInEnvironment::forget(self, id)
    }
}

pub(super) struct HostInteractiveUiPolicy(pub(super) Weak<Inner>);
impl InteractiveUiPolicy for HostInteractiveUiPolicy {
    fn check_thread(&self, thread_id: &ThreadId) -> UiElig {
        let Some(inner) = self.0.upgrade() else {
            return UiElig::UnknownThread;
        };
        let card = inner.store.card(thread_id);
        let h = Host { inner };
        let personal = card.is_some()
            && board_partition(&h, thread_id) == BoardTrustPartition::Personal
            && effective_thread_capabilities(&h, thread_id)
                == BotSessionCapabilities::PERSONAL_CAPABILITIES;
        UiElig::evaluate_card(
            card.as_ref(),
            personal,
            h.inner.bot.presence().has_live_client(),
        )
    }
}

pub(super) struct RegistryUsage(pub(super) Weak<Inner>);
impl RegistryUsageSink for RegistryUsage {
    fn usage_epoch(&self, id: &str) -> u64 {
        self.0.upgrade().map_or(0, |i| i.providers.usage_epoch(id))
    }
    fn record(&self, epoch: u64, usage: ProviderUsageSnapshot) {
        if let Some(h) = self.0.upgrade().map(|inner| Host { inner }) {
            h.inner.providers.record_probe_usage(&h, epoch, usage);
        }
    }
    fn clear(&self, id: &str, epoch: u64) {
        if let Some(h) = self.0.upgrade().map(|inner| Host { inner }) {
            h.inner.providers.clear_probe_usage(&h, id, epoch);
        }
    }
}

#[cfg(test)]
mod interactive_ui_policy_tests {
    use super::*;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::{
        ClientSurfaceKind, EngineConfig, ModelSelection, ProviderInstanceId, RuntimeMode,
        ThreadCreated, ThreadKind,
    };
    use goat2_engine_api::{InteractiveUiEligibility, InteractiveUiPolicy};

    fn test_host(dir: &std::path::Path) -> Host {
        let store: Arc<dyn crate::store::ThreadStore> = Arc::new(LaneAStore::open(dir).unwrap().0);
        let opts = HostOptions::new(
            dir.to_path_buf(),
            1,
            "ui-token".into(),
            dir.display().to_string(),
        );
        Host::open(
            opts,
            store,
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir).unwrap(),
        )
        .unwrap()
    }

    fn create_thread(host: &Host, id: &str, kind: ThreadKind) -> ThreadId {
        let tid = ThreadId::new(id);
        let engine = EngineConfig::new(
            ModelSelection {
                instance_id: ProviderInstanceId::from("codex"),
                model: "m".into(),
                options: None,
            },
            RuntimeMode::ApprovalRequired,
            "/tmp".into(),
        );
        host.create(
            &tid,
            ThreadCreated {
                title: "t".into(),
                kind,
                engine,
                parent: None,
                bot_id: None,
                project_id: None,
                workspace: None,
                forked_from: None,
                bot_work_kind: None,
                capability_ceiling: None,
                launched_by: None,
                side_chat_of: None,
                engine_ref: None,
                client_request_id: None,
                request_hash: None,
                follow_up_mode: goat2_contracts::FollowUpMode::Followup,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
        tid
    }

    #[test]
    fn host_interactive_ui_policy_enforces_owner_headless_and_external_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let host = test_host(dir.path());
        let policy = HostInteractiveUiPolicy(Arc::downgrade(&host.inner));

        // Unknown thread fails closed.
        assert_eq!(
            policy.check_thread(&ThreadId::new("thr-missing")),
            InteractiveUiEligibility::UnknownThread
        );

        // Even if internal background subscribers hold cards_tx receivers, zero live UI presence
        // must still report Headless!
        let _bg_sub = host.inner.cards_tx.subscribe();
        let owner_tid = create_thread(&host, "thr-owner", ThreadKind::User);
        assert_eq!(
            policy.check_thread(&owner_tid),
            InteractiveUiEligibility::Headless
        );

        // Register a live desktop presence -> owner user thread becomes Allowed.
        host.inner.bot.presence().update(
            1,
            false,
            goat2_host_kit::presence_registry::PresenceUpdate {
                seq: 1,
                device_kind: ClientSurfaceKind::Desktop,
                focused: true,
                visible: true,
                mode: None,
                active_thread_ids: vec![owner_tid.as_str().to_owned()],
                selected_inbox_request_id: None,
                voice_active: false,
                banners_deliverable: true,
            },
        );
        assert_eq!(
            policy.check_thread(&owner_tid),
            InteractiveUiEligibility::Allowed
        );

        // Non-owner worker / bot threads fail closed even with live UI presence.
        let worker_tid = create_thread(&host, "thr-worker", ThreadKind::Worker);
        assert_eq!(
            policy.check_thread(&worker_tid),
            InteractiveUiEligibility::NonOwnerThread
        );
        let bot_tid = create_thread(&host, "thr-bot", ThreadKind::Bot);
        assert_eq!(
            policy.check_thread(&bot_tid),
            InteractiveUiEligibility::NonOwnerThread
        );

        // External channel thread fails closed as RestrictedOrExternal.
        let ext_tid = create_thread(
            &host,
            &format!("{}ext-1", goat2_contracts::SLACK_CONVERSATION_THREAD_PREFIX),
            ThreadKind::User,
        );
        assert_eq!(
            policy.check_thread(&ext_tid),
            InteractiveUiEligibility::RestrictedOrExternal
        );

        // Disconnecting the live UI client immediately reverts owner thread to Headless.
        host.inner.bot.presence().disconnect(1);
        assert_eq!(
            policy.check_thread(&owner_tid),
            InteractiveUiEligibility::Headless
        );
    }
}
