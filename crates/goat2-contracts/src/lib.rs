//! Wire and disk contracts shared by the GOAT 2 host and the TypeScript UI.
//!
//! Every type here derives serde, [ts_rs::TS] and [schemars::JsonSchema]. The generated
//! TypeScript and JSON Schema live in `packages/contracts-rs/` and are checked for drift by
//! `cargo test -p goat2-contracts` (set `GOAT2_CONTRACTS_BLESS=1` to rewrite them).
//!
//! Design source: the design PRD `prd-src/part1/{model,storage,runtime}.md`.
//! Behaviour reference: goat-si/goat dev `packages/contracts/src/orchestrationV2.ts` and
//! `providerCapabilityParts.ts` (see `PROVENANCE.md` in this crate).

mod open_enum;
pub(crate) use open_enum::open_enum;

pub mod account;
pub mod account_health;
pub mod account_join;
pub mod account_move;
pub mod account_settings;
pub mod allowed_model_providers;
pub mod app_event;
pub mod appearance;
pub mod artifact;
pub mod artifact_share;
pub mod attachment_upload;
pub mod attention;
pub mod blocked_browser_hosts;
pub mod board;
pub mod bot;
pub mod bot_api;
pub mod bot_channels;
pub mod bot_waits;
pub mod branch;
pub mod browse;
pub mod browser_capture_redaction;
pub mod capabilities;
pub mod card;
pub mod checkpoint_restore;
pub mod client_ws_dict;
pub mod cloud_agent;
pub mod code_join;
pub mod codegen;
pub mod codex_hooks;
pub mod codex_import;
pub mod computer_use_permissions;
pub mod connect;
pub mod connection_caps;
pub mod connector;
pub mod context;
pub mod control_approvals;
pub mod control_registry;
pub mod cua_snapshot;
pub mod cursor;
pub mod decision;
pub mod desktop_apps;
pub mod dev_import;
pub mod device_settings;
pub mod discord_tools;
pub mod execution_machine;
pub mod external_job;
pub mod fleet_control;
pub mod fleet_routing;
pub mod fleet_update;
pub mod forge;
pub mod forge_github_app;
pub mod forge_issue_write;
pub mod forge_pr_action_mcp;
pub mod forge_pr_create_mcp;
pub mod forge_pr_write;
pub mod forge_pr_write_wire;
pub mod gateway;
pub mod genui;
pub mod git_sync;
pub mod goal;
pub mod goat1_import;
pub mod goat_app;
pub mod google_ai_transfer;
pub mod google_disconnect;
pub mod handoff_request;
pub mod host_status;
pub mod human_approval;
pub mod ids;
pub mod inline_marks;
pub mod leaf_directives;
pub mod limits;
pub mod live_access;
pub mod live_voice_v2;
pub mod live_work;
pub mod log;
pub mod machine;
pub mod machine_check;
pub mod machine_decommission;
pub mod machine_identity;
pub mod machine_invite;
pub mod mcp_app;
pub mod mcp_oauth;
pub mod mcp_ops;
pub mod media_gen;
pub mod memory;
pub mod memory_dream_outcome;
pub mod memory_sync;
pub mod message_preview;
pub mod model;
pub mod model_policy;
pub mod notifications;
pub mod opencodex_child_link;
pub mod panel;
pub mod parent;
pub mod peer;
pub mod phone;
pub mod pool_brain;
pub mod pool_owner;
pub mod pool_replica;
pub mod pr_checkout;
pub mod pre_compaction;
pub mod preview_frames;
pub mod proactive;
pub mod probe;
pub mod project;
pub mod project_clone;
pub mod project_ops;
pub mod project_search;
pub mod project_server;
pub mod project_task_folder;
pub mod prompt_suggestion;
pub mod provider;
pub mod public_webhook;
pub mod public_webhook_base_url;
pub mod queue;
pub mod remote_app;
pub mod remote_phone;
pub mod remote_vault;
pub mod rollups;
pub mod scheduled_task;
pub mod screen;
pub mod screen_relay;
pub mod screen_run;
pub mod sealed_push;
pub mod secret;
pub mod secret_envelope;
pub mod secret_providers;
pub mod secret_tool;
pub mod secret_vault_v3;
pub mod serde_util;
pub mod telegram_tools;
pub mod vault_fence;
pub use account_health::{
    AccountClosedReason, AccountHealthStatus, AccountSelector, ProviderAccountHealth,
};
pub use account_settings::{
    ExpectedAccount, ProviderAccountEdit, ProviderAccounts, RunningSessionSwitchPolicy,
};
pub use serde_util::is_ecmascript_whitespace;
pub mod forge_pr;
pub mod push;
pub mod quoted_message;
pub mod read_marks;
pub mod realtime_voice;
pub mod settings;
mod settings_read_issue;
pub mod side_chat;
pub mod sidecar;
pub mod silence;
pub mod skill_approval;
pub mod skills_mcp;
pub mod slack;
pub mod slack_tools;
pub mod snooze;
pub mod ssh_connect;
pub mod stop_agents;
pub mod storage_cleanup;
pub mod subagent_activity;
pub mod subscribe;
pub mod tailnet;
pub mod terminal;
pub mod text;
pub mod theme_customization;
pub mod thread_cleanup;
pub mod thread_group;
pub mod thread_reply;
pub mod thread_search;
pub mod tool_output;
pub mod tool_output_meta;
pub mod turn_item;
pub mod untrusted;
pub mod update_window;
pub mod usage;
/// The types of [usage] once more, for their TypeScript and JSON Schema only. goat2-usage may not depend on
/// ts-rs or schemars, and their traits cannot be implemented here for its types, so build.rs sets
/// `goat2_contract_schema` and this compiles the same source file with the derives. A field of a moved type
/// names its schema type with `ts(as = ..)` and `schemars(with = ..)`.
#[doc(hidden)]
#[path = "../../goat2-usage/src/usage.rs"]
pub mod usage_schema;
pub mod vcs;
pub use pr_checkout::*;
pub mod vcs_refs;
pub mod web_session;
pub mod workflow;
pub mod workspace;
pub mod workspace_files;
pub mod worktree_inventory;
pub mod worktrees_directory;

pub use account::*;
pub use account_join::*;
pub use app_event::*;
pub use appearance::*;
pub use artifact::*;
pub use artifact_share::*;
pub use attachment_upload::{
    AttachmentImageMimeType, AttachmentUploadRequest, AttachmentUploadUrl,
};
pub use attention::*;
pub use board::*;
pub use bot::*;
pub use bot_channels::*;
pub use bot_waits::*;
pub use branch::*;
pub use browse::*;
pub use capabilities::*;
pub use card::*;
pub use checkpoint_restore::*;
pub use client_ws_dict::{
    CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT, CLIENT_WS_ZSTD_DICT_CAP, CLIENT_WS_ZSTD_DICT_ID,
    CLIENT_WS_ZSTD_DICT_MAX_BYTES, CLIENT_WS_ZSTD_DICT_PREFIX, CLIENT_WS_ZSTD_DICT_SHA256_16,
    parse_dict_hash_token,
};
pub use cloud_agent::*;
pub use code_join::*;
pub use codex_hooks::*;
pub use codex_import::*;
pub use computer_use_permissions::{
    ComputerUseApp, ComputerUseApps, ComputerUseControlState, ComputerUseDisplayServer,
    ComputerUseDisplayServerKnown, ComputerUseDriverInstall, ComputerUseDriverSource,
    ComputerUseDriverSourceKnown, ComputerUseDriverState, ComputerUseDriverStateKnown,
    ComputerUseGrant, ComputerUseGrantKnown, ComputerUseHelperSource, ComputerUseHelperSourceKnown,
    ComputerUseLinuxSession, ComputerUsePane, ComputerUsePanes, ComputerUsePermissions,
    ComputerUsePlatform, ComputerUsePlatformKnown, ComputerUseProbeStatus,
    ComputerUseProbeStatusKnown, ComputerUseReadiness, ComputerUseReadinessKnown,
};
pub use connect::*;
pub use connection_caps::{CLIENT_PING_CAP, TERMINAL_SEQ_CAP};
pub use connector::*;
pub use context::*;
pub use control_approvals::*;
pub use control_registry::*;
pub use cua_snapshot::*;
pub use cursor::*;
pub use decision::*;
pub use desktop_apps::{
    DesktopAppEntry, DesktopAppWindow, DesktopAppsListing, DesktopAppsUnavailableReason,
    MAX_DESKTOP_APP_ALIASES, MAX_DESKTOP_APP_ICON_URL_UTF16, MAX_DESKTOP_APP_LABEL_UTF16,
    MAX_DESKTOP_APP_PATH_UTF16, MAX_DESKTOP_APP_WINDOWS, MAX_DESKTOP_APPS,
    MAX_NATIVE_APP_ICON_DISPLAY_NAME_UTF16, MAX_NATIVE_APP_ICON_ID_UTF16, NativeAppIconRef,
};
pub use dev_import::*;
pub use device_settings::*;
pub use discord_tools::*;
pub use external_job::*;
pub use fleet_control::*;
pub use fleet_routing::*;
pub use fleet_update::*;
pub use forge::*;
pub use forge_github_app::*;
pub use forge_issue_write::*;
pub use forge_pr::*;
pub use forge_pr_action_mcp::*;
pub use forge_pr_create_mcp::*;
pub use forge_pr_write::*;
pub use forge_pr_write_wire::*;
pub use gateway::*;
pub use genui::*;
pub use git_sync::*;
pub use goal::{GoalControlAction, GoalControlResult};
pub use goat1_import::*;
pub use google_ai_transfer::*;
pub use google_disconnect::*;
pub use handoff_request::*;
pub use host_status::*;
pub use ids::*;
pub use inline_marks::*;
pub use live_access::*;
pub use live_voice_v2::*;
pub use live_work::*;
pub use log::*;
pub use machine::*;
pub use machine_check::*;
pub use machine_decommission::*;
pub use machine_identity::*;
pub use machine_invite::*;
pub use mcp_app::*;
pub use mcp_oauth::*;
pub use mcp_ops::*;
pub use media_gen::*;
pub use memory::*;
pub use memory_dream_outcome::*;
pub use memory_sync::*;
pub use message_preview::*;
pub use model::*;
pub use model_policy::*;
pub use notifications::*;
pub use panel::*;
pub use peer::*;
pub use phone::{
    AUTH_STANDARD_CLIENT_SCOPES, MAX_PHONE_SCOPES, MAX_PHONES, PhoneCapacity, PhoneInvite,
    PhoneInviteEndReason, PhonePairingOutcome, PhoneRow, PhoneTrustLevel,
    TEMPORARY_WEB_SESSION_SCOPES, valid_scope,
};
pub use pool_brain::{PoolBrainStatus, PoolFailoverNotice, PoolPrimaryResult};
pub use pool_owner::{PoolOwner, PoolOwnerPhase};
pub use pre_compaction::*;
pub use preview_frames::*;
pub use proactive::*;
pub use probe::*;
pub use project::*;
pub use project_clone::*;
pub use project_ops::*;
pub use project_search::*;
pub use project_server::*;
pub use project_task_folder::*;
pub use prompt_suggestion::*;
pub use provider::*;
pub use push::*;
pub use queue::*;
pub use quoted_message::*;
pub use read_marks::*;
pub use realtime_voice::*;
pub use remote_app::*;
pub use remote_vault::*;
pub use rollups::*;
pub use scheduled_task::*;
pub use screen::*;
pub use screen_run::*;
pub use sealed_push::{PUSH_SEAL_CAPABILITY, PushSealKeyMaterial};
pub use secret::*;
pub use secret_envelope::*;
pub use secret_providers::*;
pub use secret_tool::*;
pub use settings::*;
pub use settings_read_issue::*;
pub use side_chat::*;
pub use sidecar::*;
pub use skill_approval::*;
pub use skills_mcp::*;
pub use slack::*;
pub use slack_tools::*;
pub use snooze::*;
pub use ssh_connect::*;
pub use stop_agents::*;
pub use storage_cleanup::*;
pub use subagent_activity::*;
pub use subscribe::*;
pub use tailnet::*;
pub use telegram_tools::*;
pub use terminal::*;
pub use thread_cleanup::*;
pub use thread_group::*;
pub use thread_reply::*;
pub use thread_search::*;
pub use tool_output_meta::*;
pub use turn_item::*;
pub use update_window::*;
pub use usage::*;
pub use vault_fence::*;
pub use vcs::*;
pub use vcs_refs::*;
pub use web_session::*;
pub use workflow::*;
pub use workspace::*;
pub use workspace_files::*;
pub use worktree_inventory::*;
pub use worktrees_directory::*;
