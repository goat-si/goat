//! UI commands (`ClientFrame` command variants) and the [WsHost] implementation.

mod attachments;
mod dedupe;
mod dispatch;
mod merge_back;
mod providers;
mod schedule_exec;
mod settings_exec;
mod thread_exec;
mod thread_helpers;
mod turn_item;
mod workspace_exec;
mod ws_host;

#[cfg(test)]
mod dedupe_tests;
#[cfg(test)]
mod merge_tests;

pub(crate) use attachments::settle_tentative_bindings;
pub use dedupe::{DedupeCache, DedupeEntry};
pub(crate) use dedupe::{InFlight, Refused, rebuild_dedupe};
pub(crate) use dispatch::{handle, handle_merge_back_for};
pub(crate) use thread_helpers::{
    CallerRun, DEFAULT_CODEX_MODEL, DEFAULT_RUNTIME_MODE, NewThread, archive_thread, ask,
    create_thread, engine_config, provider_names, start_runtime_mode, thread_started,
};
// Preserved crate-internal surface of `core::commands` (including rustdoc links).
#[allow(unused_imports)]
pub(crate) use attachments::input_written;
#[allow(unused_imports)]
pub(crate) use dedupe::RebuiltInput;
#[allow(unused_imports)]
pub(crate) use dispatch::handle_for_connection;
pub(super) use thread_helpers::{admit_child, record_child_started};
#[allow(unused_imports)]
pub(crate) use thread_helpers::{driver_display_name, provider_change, provider_switch};
