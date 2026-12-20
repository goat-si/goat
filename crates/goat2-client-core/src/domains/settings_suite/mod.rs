//! Unified per-environment Settings Suite store and closed-schema wire frame builders
//! (`MIG-05` + `PAR-12` + `PAR-08` settings slice).
//!
//! All state snapshots and wire builders are pure, deterministic, panic-free (zero production
//! `.unwrap()`/`.expect()`), and versioned (`SETTINGS_SUITE_SCHEMA_VERSION = 1`).

pub mod frames;
mod frames_validate;
mod hydrators;
mod hydrators_secondary;
mod notifications;
pub mod store;
pub mod types;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_regressions;

pub use frames::{
    BuiltClientFrame, build_computer_use_permissions_frame, build_fleet_update_check_frame,
    build_list_app_event_attempts_frame, build_list_app_event_catalog_frame,
    build_list_bot_notes_frame, build_list_computer_use_apps_frame,
    build_list_webhook_deliveries_frame, build_proactive_action_frame,
    build_proactive_action_frame_from_json, build_read_appearance_frame,
    build_replay_webhook_delivery_frame, build_rescan_global_skills_frame,
    build_resume_computer_use_frame, build_revoke_computer_use_app_frame,
    build_rotate_webhook_token_frame, build_stop_computer_use_frame,
    build_test_app_event_task_frame, build_test_webhook_task_frame, build_write_bot_notes_frame,
};
pub use store::SettingsSuiteStore;
pub use types::{
    AgentNotificationScope, AppEventsDomainState, AppearanceDomainState, BotNotesDomainState,
    BotNotesEntryState, ComputerUseDomainState, EnvironmentSettingsSnapshot,
    FleetUpdateDomainState, MAX_ENVIRONMENTS, MAX_PAYLOAD_JSON_BYTES, McpServersDomainState,
    NotificationPreferencesState, ProactiveActionInput, ProactiveDomainState,
    ProactiveSourceKindInput, ProviderAccountsDomainState, QuietHoursState,
    SETTINGS_SUITE_SCHEMA_VERSION, ScheduledTasksDomainState, SettingsSection,
    SettingsSectionEnvelope, SettingsSuiteDomainError, SkillsDomainState,
    TurnCompleteNotificationMode, WebhookDomainState, WireMachineRefInput,
};
