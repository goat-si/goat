//! GOAT 2 host kit: small leaf modules moved out of goat2-host (PART_HOT Wave 0a,
//! `docs/structure/41_host_crates.md`). goat2-host re-exports each module at its old path.

pub mod agent_control;
pub mod agent_listener;
pub mod alias;
// Opening and publishing files relative to held folders, without following links.
pub mod anchored;
// The appearance CSS and theme color sanitizer (Wave B, out of goat2-host-core).
pub mod appearance_sanitizer;
// Layout slot checks and the agent theme review state machine (pure; the host stores the result).
pub mod appearance_layout;
pub mod appearance_review;
pub mod appearance_theme_set;
pub mod archive_teardown;
pub mod armed_timer;
pub mod auth;
pub mod auto_resume_breaker;
pub mod awake_clock;
pub mod background_text;
pub mod backoff;
pub mod build_info;
pub mod cancel;
pub mod channel_ssrf;
pub mod checksums;
pub mod chromium;
pub mod pinned_fetch;
pub mod workspace_policy;
// One shared computation per key for identical concurrent requests.
pub mod coalesce;
pub mod data_dir;
// Which folders a fenced agent must not reach through the host, and opening files outside them.
pub mod data_folders;
pub mod delta_ota;
pub mod durable_fs;
pub mod exec_concurrency;
// The files that GOAT opens, lists or writes for a fenced agent.
pub mod fenced_files;
pub mod fenced_start;
pub mod fleet_routing;
pub mod genui_sanitize;
// A folder in which GOAT changes or removes whatever an agent named.
#[cfg(unix)]
pub mod held_tree;
// Proof receipts, repeated-call and markup guards, terminal usage failures, the restart note.
pub mod harness;
pub mod heap;
pub mod hook_validation;
pub mod http_guard;
pub mod idle_reclaim;
pub use goat2_contracts::inline_marks;
pub mod keep_awake;
pub mod lan_switch;
// The lightweight background model catalog and the Auto ranker Dreaming and text generation share.
pub mod lightweight_model;
pub mod live_access;
pub mod locked;
pub mod low_memory_watchdog;
pub mod media_turn;
pub mod net;
pub mod outbound;
pub mod output_spill;
pub mod owner_log;
pub mod regular_file;
pub mod remote_audit;
// Moved to goat2-engine-api (layer 0) so engine drivers share it; re-exported at its old path.
#[cfg(windows)]
pub use goat2_engine_api::owner_acl;
pub mod notification_dismiss;
pub mod pdf_text;
pub mod pid_wake_guard;
pub mod power;
pub mod presence;
pub mod presence_registry;
pub mod pressure;
#[cfg(target_os = "linux")]
pub mod pressure_events;
#[cfg(windows)]
#[path = "pressure_events_windows.rs"]
pub mod pressure_events;
#[cfg(target_os = "macos")]
#[path = "pressure_events_macos.rs"]
pub mod pressure_events;
pub mod primitives;
pub mod process_bg;
// Next-prompt suggestions: the silence filter, the background prompt and its run context.
pub mod prompt_suggestion;
pub mod push;
pub mod question_lifecycle;
pub mod reply_files;
pub mod safe_delete;
pub mod save_path;
pub mod scan_loop;
pub mod settings;
pub mod shell_environment;
pub mod sleep_monitor;
// Which SQLite journal a store may use where its file lives.
pub mod sqlite_journal;
pub mod staging;
pub mod stall;
pub mod startup;
pub mod stranded_queue;
pub mod stream_retry_recovery;
#[cfg(test)]
mod stream_retry_recovery_tests;
pub mod streamed_file;
pub mod swap_exchange;
pub mod thermal;
pub mod title_messages;
pub mod title_prompt;
pub mod util;
pub mod wait_probe;
#[cfg(test)]
mod wait_probe_tests;
pub mod win_handle_list;
pub mod wsl;

#[cfg(test)]
mod pinned_fetch_tests;
