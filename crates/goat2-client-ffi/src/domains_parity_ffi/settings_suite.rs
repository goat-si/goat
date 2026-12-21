//! Thin UniFFI handle for `goat2_client_core::domains::settings_suite`
//! (`MIG-05` + `PAR-12` + `PAR-08` settings slice).
//!
//! ABI Diet Rule (Arch-Audit-5 §2.2):
//! - Zero `u64`/`u32` on UniFFI records/methods (signed `i64`/`i32` only so Kotlin never needs
//!   `@JvmInline` reflection).
//! - Compact versioned JSON envelopes (`schema_version = 1`) for snapshots & wire builders.
//! - Zero production `.unwrap()`/`.expect()`; poisoned locks fail closed with `Poisoned`.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use goat2_client_core::domains::settings_suite::{
    BuiltClientFrame, SETTINGS_SUITE_SCHEMA_VERSION, SettingsSection, SettingsSuiteDomainError,
    SettingsSuiteStore, WireMachineRefInput, build_computer_use_permissions_frame,
    build_fleet_update_check_frame, build_list_app_event_attempts_frame,
    build_list_app_event_catalog_frame, build_list_bot_notes_frame,
    build_list_computer_use_apps_frame, build_list_webhook_deliveries_frame,
    build_proactive_action_frame_from_json, build_read_appearance_frame,
    build_replay_webhook_delivery_frame, build_rescan_global_skills_frame,
    build_resume_computer_use_frame, build_revoke_computer_use_app_frame,
    build_rotate_webhook_token_frame, build_stop_computer_use_frame,
    build_test_app_event_task_frame, build_test_webhook_task_frame, build_write_bot_notes_frame,
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiSettingsSuiteError {
    #[error("invalid field `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("invalid JSON payload: {reason}")]
    InvalidJson { reason: String },
    #[error("capacity exceeded for `{resource}` (limit: {limit})")]
    CapacityExceeded { resource: String, limit: i32 },
    #[error("serialization failed: {reason}")]
    SerializationFailed { reason: String },
    #[error("settings suite store handle poisoned; rebuild handle and resync")]
    Poisoned,
}

impl From<SettingsSuiteDomainError> for FfiSettingsSuiteError {
    fn from(err: SettingsSuiteDomainError) -> Self {
        match err {
            SettingsSuiteDomainError::InvalidInput { field, reason } => {
                Self::InvalidInput { field, reason }
            }
            SettingsSuiteDomainError::InvalidJson { reason } => Self::InvalidJson { reason },
            SettingsSuiteDomainError::CapacityExceeded { resource, limit } => {
                Self::CapacityExceeded { resource, limit }
            }
            SettingsSuiteDomainError::SerializationFailed { reason } => {
                Self::SerializationFailed { reason }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiSettingsSection {
    ProviderAccounts,
    Skills,
    McpServers,
    ScheduledTasks,
    Webhooks,
    AppEvents,
    ComputerUse,
    Notifications,
    BotNotes,
    FleetUpdate,
    Appearance,
    Proactive,
}

impl From<FfiSettingsSection> for SettingsSection {
    fn from(v: FfiSettingsSection) -> Self {
        match v {
            FfiSettingsSection::ProviderAccounts => Self::ProviderAccounts,
            FfiSettingsSection::Skills => Self::Skills,
            FfiSettingsSection::McpServers => Self::McpServers,
            FfiSettingsSection::ScheduledTasks => Self::ScheduledTasks,
            FfiSettingsSection::Webhooks => Self::Webhooks,
            FfiSettingsSection::AppEvents => Self::AppEvents,
            FfiSettingsSection::ComputerUse => Self::ComputerUse,
            FfiSettingsSection::Notifications => Self::Notifications,
            FfiSettingsSection::BotNotes => Self::BotNotes,
            FfiSettingsSection::FleetUpdate => Self::FleetUpdate,
            FfiSettingsSection::Appearance => Self::Appearance,
            FfiSettingsSection::Proactive => Self::Proactive,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSettingsMachineRef {
    pub node_id: String,
    pub name: String,
}

impl From<FfiSettingsMachineRef> for WireMachineRefInput {
    fn from(v: FfiSettingsMachineRef) -> Self {
        Self {
            node_id: v.node_id,
            name: v.name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSettingsSnapshotEnvelope {
    pub schema_version: i32,
    pub environment_id: String,
    pub revision: i64,
    pub payload_json: String,
}

#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSettingsFrameEnvelope {
    pub schema_version: i32,
    pub frame_type: String,
    pub req_id: String,
    pub client_request_id: String,
    pub frame_json: String,
}

impl fmt::Debug for FfiSettingsFrameEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiSettingsFrameEnvelope")
            .field("schema_version", &self.schema_version)
            .field("frame_type", &self.frame_type)
            .field("req_id", &self.req_id)
            .field("client_request_id", &self.client_request_id)
            .field(
                "frame_json",
                &format!("[REDACTED {} bytes]", self.frame_json.len()),
            )
            .finish()
    }
}

impl From<BuiltClientFrame> for FfiSettingsFrameEnvelope {
    fn from(built: BuiltClientFrame) -> Self {
        Self {
            schema_version: built.schema_version,
            frame_type: built.frame_type.to_owned(),
            req_id: built.req_id,
            client_request_id: built.client_request_id,
            frame_json: built.frame_json,
        }
    }
}

#[derive(Debug, Default, uniffi::Object)]
pub struct SettingsSuiteStoreHandle {
    store: Mutex<SettingsSuiteStore>,
}

impl SettingsSuiteStoreHandle {
    fn lock_store(&self) -> Result<MutexGuard<'_, SettingsSuiteStore>, FfiSettingsSuiteError> {
        self.store
            .lock()
            .map_err(|_| FfiSettingsSuiteError::Poisoned)
    }
}

#[uniffi::export]
impl SettingsSuiteStoreHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            store: Mutex::new(SettingsSuiteStore::new()),
        })
    }

    pub fn schema_version(&self) -> i32 {
        SETTINGS_SUITE_SCHEMA_VERSION
    }

    pub fn list_environments(&self) -> Result<Vec<String>, FfiSettingsSuiteError> {
        Ok(self.lock_store()?.list_environments())
    }

    pub fn revision(&self, environment_id: String) -> Result<i64, FfiSettingsSuiteError> {
        self.lock_store()?
            .revision(&environment_id)
            .map_err(Into::into)
    }

    pub fn remove_environment(
        &self,
        environment_id: String,
    ) -> Result<bool, FfiSettingsSuiteError> {
        self.lock_store()?
            .remove_environment(&environment_id)
            .map_err(Into::into)
    }

    pub fn hydrate_section_json(
        &self,
        environment_id: String,
        section: FfiSettingsSection,
        payload_json: String,
    ) -> Result<FfiSettingsSnapshotEnvelope, FfiSettingsSuiteError> {
        let mut guard = self.lock_store()?;
        let (revision, projected_json) =
            guard.hydrate_section_json(&environment_id, section.into(), &payload_json)?;
        Ok(FfiSettingsSnapshotEnvelope {
            schema_version: SETTINGS_SUITE_SCHEMA_VERSION,
            environment_id,
            revision,
            payload_json: projected_json,
        })
    }

    pub fn merge_notification_preferences_json(
        &self,
        environment_id: String,
        patch_json: String,
    ) -> Result<FfiSettingsSnapshotEnvelope, FfiSettingsSuiteError> {
        let mut guard = self.lock_store()?;
        let (revision, projected_json) =
            guard.merge_notification_preferences_json(&environment_id, &patch_json)?;
        Ok(FfiSettingsSnapshotEnvelope {
            schema_version: SETTINGS_SUITE_SCHEMA_VERSION,
            environment_id,
            revision,
            payload_json: projected_json,
        })
    }

    pub fn snapshot_environment_json(
        &self,
        environment_id: String,
    ) -> Result<FfiSettingsSnapshotEnvelope, FfiSettingsSuiteError> {
        let guard = self.lock_store()?;
        let (revision, payload_json) = guard.snapshot_environment_json(&environment_id)?;
        Ok(FfiSettingsSnapshotEnvelope {
            schema_version: SETTINGS_SUITE_SCHEMA_VERSION,
            environment_id,
            revision,
            payload_json,
        })
    }

    pub fn snapshot_section_json(
        &self,
        environment_id: String,
        section: FfiSettingsSection,
    ) -> Result<FfiSettingsSnapshotEnvelope, FfiSettingsSuiteError> {
        let guard = self.lock_store()?;
        let (revision, payload_json) =
            guard.snapshot_section_json(&environment_id, section.into())?;
        Ok(FfiSettingsSnapshotEnvelope {
            schema_version: SETTINGS_SUITE_SCHEMA_VERSION,
            environment_id,
            revision,
            payload_json,
        })
    }

    pub fn build_rotate_webhook_token(
        &self,
        req_id: String,
        client_request_id: String,
        scheduled_task_id: String,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_rotate_webhook_token_frame(&req_id, &client_request_id, &scheduled_task_id)
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_list_webhook_deliveries(
        &self,
        req_id: String,
        client_request_id: String,
        scheduled_task_id: String,
        delivery_id: Option<String>,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_list_webhook_deliveries_frame(
            &req_id,
            &client_request_id,
            &scheduled_task_id,
            delivery_id.as_deref(),
        )
        .map(Into::into)
        .map_err(Into::into)
    }

    pub fn build_replay_webhook_delivery(
        &self,
        req_id: String,
        client_request_id: String,
        scheduled_task_id: String,
        delivery_id: String,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_replay_webhook_delivery_frame(
            &req_id,
            &client_request_id,
            &scheduled_task_id,
            &delivery_id,
        )
        .map(Into::into)
        .map_err(Into::into)
    }

    pub fn build_test_webhook_task(
        &self,
        req_id: String,
        client_request_id: String,
        scheduled_task_id: String,
        body: Option<String>,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_test_webhook_task_frame(
            &req_id,
            &client_request_id,
            &scheduled_task_id,
            body.as_deref(),
        )
        .map(Into::into)
        .map_err(Into::into)
    }

    pub fn build_list_app_event_catalog(
        &self,
        req_id: String,
        client_request_id: String,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_list_app_event_catalog_frame(&req_id, &client_request_id)
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_list_app_event_attempts(
        &self,
        req_id: String,
        client_request_id: String,
        scheduled_task_id: String,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_list_app_event_attempts_frame(&req_id, &client_request_id, &scheduled_task_id)
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_test_app_event_task(
        &self,
        req_id: String,
        client_request_id: String,
        scheduled_task_id: String,
        text: Option<String>,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_test_app_event_task_frame(
            &req_id,
            &client_request_id,
            &scheduled_task_id,
            text.as_deref(),
        )
        .map(Into::into)
        .map_err(Into::into)
    }

    pub fn build_list_computer_use_apps(
        &self,
        req_id: String,
        client_request_id: String,
        thread_id: String,
        machine: Option<FfiSettingsMachineRef>,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_list_computer_use_apps_frame(
            &req_id,
            &client_request_id,
            &thread_id,
            machine.map(Into::into),
        )
        .map(Into::into)
        .map_err(Into::into)
    }

    pub fn build_resume_computer_use(
        &self,
        req_id: String,
        client_request_id: String,
        machine: Option<FfiSettingsMachineRef>,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_resume_computer_use_frame(&req_id, &client_request_id, machine.map(Into::into))
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_stop_computer_use(
        &self,
        req_id: String,
        client_request_id: String,
        reason: Option<String>,
        machine: Option<FfiSettingsMachineRef>,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_stop_computer_use_frame(
            &req_id,
            &client_request_id,
            reason.as_deref(),
            machine.map(Into::into),
        )
        .map(Into::into)
        .map_err(Into::into)
    }

    pub fn build_revoke_computer_use_app(
        &self,
        req_id: String,
        client_request_id: String,
        thread_id: String,
        app: String,
        machine: Option<FfiSettingsMachineRef>,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_revoke_computer_use_app_frame(
            &req_id,
            &client_request_id,
            &thread_id,
            &app,
            machine.map(Into::into),
        )
        .map(Into::into)
        .map_err(Into::into)
    }

    pub fn build_computer_use_permissions(
        &self,
        req_id: String,
        client_request_id: String,
        machine: Option<FfiSettingsMachineRef>,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_computer_use_permissions_frame(&req_id, &client_request_id, machine.map(Into::into))
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_rescan_global_skills(
        &self,
        req_id: String,
        client_request_id: String,
        thread_id: Option<String>,
        machine: Option<FfiSettingsMachineRef>,
        cwd: Option<String>,
        include_built_in: Option<bool>,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_rescan_global_skills_frame(
            &req_id,
            &client_request_id,
            thread_id.as_deref(),
            machine.map(Into::into),
            cwd.as_deref(),
            include_built_in,
        )
        .map(Into::into)
        .map_err(Into::into)
    }

    pub fn build_list_bot_notes(
        &self,
        req_id: String,
        client_request_id: String,
        bot_id: String,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_list_bot_notes_frame(&req_id, &client_request_id, &bot_id)
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_write_bot_notes(
        &self,
        req_id: String,
        client_request_id: String,
        bot_id: String,
        text: String,
        expected_revision: Option<String>,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_write_bot_notes_frame(
            &req_id,
            &client_request_id,
            &bot_id,
            &text,
            expected_revision.as_deref(),
        )
        .map(Into::into)
        .map_err(Into::into)
    }

    pub fn build_fleet_update_check(
        &self,
        req_id: String,
        client_request_id: String,
        include_runtimes: Option<bool>,
        force: Option<bool>,
        hosts: Option<Vec<String>>,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_fleet_update_check_frame(&req_id, &client_request_id, include_runtimes, force, hosts)
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_read_appearance(
        &self,
        req_id: String,
        client_request_id: String,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_read_appearance_frame(&req_id, &client_request_id)
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn build_proactive_action_json(
        &self,
        req_id: String,
        client_request_id: String,
        action_json: String,
    ) -> Result<FfiSettingsFrameEnvelope, FfiSettingsSuiteError> {
        build_proactive_action_frame_from_json(&req_id, &client_request_id, &action_json)
            .map(Into::into)
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use goat2_contracts::ClientFrame;
    use serde_json::{Value, json};

    use super::*;

    fn assert_client_frame(env: &FfiSettingsFrameEnvelope, expected: &str) -> ClientFrame {
        assert_eq!(env.schema_version, 1);
        assert_eq!(env.frame_type, expected);
        serde_json::from_str(&env.frame_json)
            .unwrap_or_else(|e| panic!("FFI `{expected}` rejected by ClientFrame: {e}"))
    }

    #[test]
    fn ffi_handle_hydrates_merges_notifications_and_builds_all_18_frames() {
        let h = SettingsSuiteStoreHandle::new();
        assert_eq!(h.schema_version(), 1);
        assert_eq!(h.revision("env-1".into()).expect("rev"), 0);

        let seeded = h
            .merge_notification_preferences_json(
                "env-1".into(),
                json!({
                    "agentScope": "owned_agents_only",
                    "phoneOnlyWhenAway": true,
                    "awayAfterSecs": 90,
                    "customSibling": "preserved"
                })
                .to_string(),
            )
            .expect("seed");
        assert_eq!((seeded.schema_version, seeded.revision), (1, 1));

        let patched = h
            .merge_notification_preferences_json(
                "env-1".into(),
                r#"{"phoneOnlyWhenAway":false}"#.into(),
            )
            .expect("patch");
        let parsed: Value = serde_json::from_str(&patched.payload_json).expect("json");
        assert_eq!(parsed["data"]["phoneOnlyWhenAway"], false);
        assert_eq!(parsed["data"]["agentScope"], "owned_agents_only");
        assert_eq!(parsed["data"]["awayAfterSecs"], 90);
        assert_eq!(parsed["data"]["customSibling"], "preserved");

        let skills = h
            .hydrate_section_json(
                "env-1".into(),
                FfiSettingsSection::Skills,
                json!({"globalSkills":{"globalSkillsDir":"/home/dev/.agents/skills","skills":[{"name":"goat-discipline"}]}}).to_string(),
            )
            .expect("skills");
        assert_eq!(skills.revision, 3);

        let snap = h.snapshot_environment_json("env-1".into()).expect("snap");
        let full: Value = serde_json::from_str(&snap.payload_json).expect("full");
        assert_eq!(full["schemaVersion"], 1);
        assert_eq!(full["notifications"]["customSibling"], "preserved");
        assert_eq!(
            full["skills"]["globalSkillsDir"],
            "/home/dev/.agents/skills"
        );
        assert_eq!(
            h.snapshot_section_json("env-1".into(), FfiSettingsSection::Skills)
                .expect("sec")
                .revision,
            3
        );

        let m = Some(FfiSettingsMachineRef {
            node_id: "mac-studio-1".into(),
            name: "Mac Studio".into(),
        });
        let frames = [
            (
                h.build_rotate_webhook_token("r1".into(), "c1".into(), "sched_1".into())
                    .expect("1"),
                "rotate_webhook_token",
            ),
            (
                h.build_list_webhook_deliveries("r2".into(), "c2".into(), "sched_1".into(), None)
                    .expect("2"),
                "list_webhook_deliveries",
            ),
            (
                h.build_replay_webhook_delivery(
                    "r3".into(),
                    "c3".into(),
                    "sched_1".into(),
                    "whdel-1".into(),
                )
                .expect("3"),
                "replay_webhook_delivery",
            ),
            (
                h.build_test_webhook_task(
                    "r4".into(),
                    "c4".into(),
                    "sched_1".into(),
                    Some("{}".into()),
                )
                .expect("4"),
                "test_webhook_task",
            ),
            (
                h.build_list_app_event_catalog("r5".into(), "c5".into())
                    .expect("5"),
                "list_app_event_catalog",
            ),
            (
                h.build_list_app_event_attempts("r6".into(), "c6".into(), "sched_1".into())
                    .expect("6"),
                "list_app_event_attempts",
            ),
            (
                h.build_test_app_event_task(
                    "r7".into(),
                    "c7".into(),
                    "sched_1".into(),
                    Some("alert".into()),
                )
                .expect("7"),
                "test_app_event_task",
            ),
            (
                h.build_list_computer_use_apps("r8".into(), "c8".into(), "t1".into(), m.clone())
                    .expect("8"),
                "list_computer_use_apps",
            ),
            (
                h.build_resume_computer_use("r9".into(), "c9".into(), m.clone())
                    .expect("9"),
                "resume_computer_use",
            ),
            (
                h.build_stop_computer_use(
                    "r10".into(),
                    "c10".into(),
                    Some("Stopped".into()),
                    m.clone(),
                )
                .expect("10"),
                "stop_computer_use",
            ),
            (
                h.build_revoke_computer_use_app(
                    "r11".into(),
                    "c11".into(),
                    "t1".into(),
                    "Notes".into(),
                    m.clone(),
                )
                .expect("11"),
                "revoke_computer_use_app",
            ),
            (
                h.build_computer_use_permissions("r12".into(), "c12".into(), m.clone())
                    .expect("12"),
                "computer_use_permissions",
            ),
            (
                h.build_rescan_global_skills(
                    "r13".into(),
                    "c13".into(),
                    Some("t1".into()),
                    m,
                    Some("/tmp/ws".into()),
                    Some(true),
                )
                .expect("13"),
                "rescan_global_skills",
            ),
            (
                h.build_list_bot_notes("r14".into(), "c14".into(), "bot-1".into())
                    .expect("14"),
                "list_bot_notes",
            ),
            (
                h.build_write_bot_notes(
                    "r15".into(),
                    "c15".into(),
                    "bot-1".into(),
                    "hello".into(),
                    Some("rev-1".into()),
                )
                .expect("15"),
                "write_bot_notes",
            ),
            (
                h.build_fleet_update_check(
                    "r16".into(),
                    "c16".into(),
                    Some(true),
                    Some(true),
                    Some(vec!["local".into()]),
                )
                .expect("16"),
                "fleet_update_check",
            ),
            (
                h.build_read_appearance("r17".into(), "c17".into())
                    .expect("17"),
                "read_appearance",
            ),
            (
                h.build_proactive_action_json(
                    "r18".into(),
                    "c18".into(),
                    r#"{"action":"get_status"}"#.into(),
                )
                .expect("18"),
                "proactive_action",
            ),
        ];
        for (env, ty) in &frames {
            let _ = assert_client_frame(env, ty);
            assert!(format!("{env:?}").contains("[REDACTED"));
        }

        assert_eq!(h.list_environments().expect("list"), vec!["env-1"]);
        assert!(h.remove_environment("env-1".into()).expect("remove"));
        assert!(h.list_environments().expect("empty").is_empty());
    }

    #[test]
    fn ffi_handle_fails_closed_when_lock_poisoned() {
        let handle = SettingsSuiteStoreHandle::new();
        let h2 = Arc::clone(&handle);
        let _ = std::thread::spawn(move || {
            let _g = h2.store.lock().expect("lock");
            panic!("intentional poison test");
        })
        .join();
        assert_eq!(
            handle.list_environments(),
            Err(FfiSettingsSuiteError::Poisoned)
        );
    }
}
