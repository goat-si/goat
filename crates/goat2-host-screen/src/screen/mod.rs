//! Host-side screen and code cell process management.
pub mod app_port;
pub mod audit_error;
pub mod binding_hints;
pub mod bot_context;
pub mod browser_policy;
pub mod cell_images;
pub mod child;
pub mod collab;
pub mod control_media;
pub mod engines;
pub mod goat_port;
pub mod headless_browser;
pub mod journal;
pub mod live_control;
pub mod live_frames;
pub mod phone_port;
pub mod proof_recorder;
pub mod relay;
pub mod remote_app;
pub mod site_notes;
pub mod supervisor;
mod tabs;
pub(crate) use self::tabs::is_blocked_cookie_evaluate_expression;
#[doc(hidden)]
pub mod test_support;
pub mod upload_guard;
pub mod win_sandbox;

pub use binding_hints::{
    AppBindingHint, ResolvedRemoteThreadContext, ScreenBindingHints, TabBindingHint,
    WindowBindingHint, format_context_records_for_prompt,
    format_context_records_for_prompt_with_context, format_context_records_for_prompt_with_threads,
};
pub use bot_context::{
    ResolvedBotContext, peer_bot_sender_addendum, resolve_bot_contexts_for_batch,
};
