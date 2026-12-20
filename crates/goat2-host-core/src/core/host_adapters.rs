//! Adapters the host installs on its memory service and ACP registry; moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

/// Names memory files after the host's projects, threads and bots (MEM-V25-P1). Holds the host
/// weakly: the memory service it is installed on lives inside it.
pub(super) struct HostMemoryLabels(pub(super) std::sync::Weak<Inner>);

impl crate::memory::MemoryLabelResolver for HostMemoryLabels {
    fn project_names(&self) -> Vec<(String, String)> {
        let Some(inner) = self.0.upgrade() else {
            return Vec::new();
        };
        let Ok(projects) = inner.forge.projects() else {
            return Vec::new();
        };
        projects
            .list(false)
            .into_iter()
            .map(|p| (p.id.as_str().to_owned(), p.title.as_str().to_owned()))
            .collect()
    }

    fn thread_title(&self, thread_id: &str) -> Option<String> {
        let inner = self.0.upgrade()?;
        inner
            .store
            .card(&ThreadId::new(thread_id))
            .map(|card| card.title)
    }

    fn bot_name(&self, bot_id: &str) -> Option<String> {
        let inner = self.0.upgrade()?;
        let bots = inner.bot.lock_bots().unwrap_or_else(|p| p.into_inner());
        bots.iter()
            .find(|bot| bot.bot_id.as_str() == bot_id)
            .map(|bot| bot.name.clone())
    }
}

/// The providers' secrets file as the ACP registry's sign-in values store.
pub(super) struct SignInValues(pub(super) std::sync::Weak<Inner>);

impl SignInValues {
    fn host(&self) -> Result<Host, String> {
        let inner = self
            .0
            .upgrade()
            .ok_or_else(|| "GOAT 2 is stopping.".to_owned())?;
        Ok(Host { inner })
    }
}

impl crate::engine::acp::SignInEnvironment for SignInValues {
    fn store(
        &self,
        instance_id: &str,
        values: std::collections::BTreeMap<String, String>,
    ) -> Result<(), String> {
        let host = self.host()?;
        host.inner
            .providers
            .store_sign_in_environment(&host, instance_id, values)
    }
    fn forget(&self, instance_id: &str) -> Result<Vec<String>, String> {
        let host = self.host()?;
        host.inner
            .providers
            .forget_sign_in_environment(&host, instance_id)
    }
}

impl goat2_engine_api::SignInEnvironmentStore for SignInValues {
    fn store(
        &self,
        instance_id: &str,
        values: std::collections::BTreeMap<String, String>,
    ) -> Result<(), String> {
        <Self as crate::engine::acp::SignInEnvironment>::store(self, instance_id, values)
    }
    fn forget(&self, instance_id: &str) -> Result<Vec<String>, String> {
        <Self as crate::engine::acp::SignInEnvironment>::forget(self, instance_id)
    }
}

pub(super) struct HostInteractiveUiPolicy(pub(super) std::sync::Weak<Inner>);
impl goat2_engine_api::InteractiveUiPolicy for HostInteractiveUiPolicy {
    fn check_thread(&self, thread_id: &ThreadId) -> goat2_engine_api::InteractiveUiEligibility {
        use crate::bot::capabilities::{board_partition, effective_thread_capabilities};
        use goat2_contracts::{BoardTrustPartition, bot::BotSessionCapabilities};
        let Some(inner) = self.0.upgrade() else {
            return goat2_engine_api::InteractiveUiEligibility::UnknownThread;
        };
        let card = inner.store.card(thread_id);
        let host = Host { inner };
        let personal = card.is_some()
            && board_partition(&host, thread_id) == BoardTrustPartition::Personal
            && effective_thread_capabilities(&host, thread_id)
                == BotSessionCapabilities::PERSONAL_CAPABILITIES;
        let has_ui = host.inner.bot.presence().has_live_client();
        goat2_engine_api::InteractiveUiEligibility::evaluate_card(card.as_ref(), personal, has_ui)
    }
}

pub(super) struct RegistryUsage(pub(super) std::sync::Weak<Inner>);

impl crate::engine::acp::RegistryUsageSink for RegistryUsage {
    fn usage_epoch(&self, instance_id: &str) -> u64 {
        self.0
            .upgrade()
            .map_or(0, |inner| inner.providers.usage_epoch(instance_id))
    }
    fn record(&self, epoch: u64, usage: goat2_contracts::ProviderUsageSnapshot) {
        if let Some(inner) = self.0.upgrade() {
            let host = Host { inner };
            host.inner.providers.record_probe_usage(&host, epoch, usage);
        }
    }
    fn clear(&self, instance_id: &str, epoch: u64) {
        if let Some(inner) = self.0.upgrade() {
            let host = Host { inner };
            host.inner
                .providers
                .clear_probe_usage(&host, instance_id, epoch);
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
