//! Host-side screen and code cell process management.
pub mod admission;
pub mod app_basis;
pub mod app_port;
pub mod audit_error;
pub mod binding_hints;
pub mod bounded_image;
pub mod browser_policy;
pub mod cell_images;
pub mod child;
pub mod claim_run;
pub mod cobrowsing;
pub mod collab;
mod contact_sheet;
pub mod control_media;
pub mod cua_event_lines;
pub mod engines;
pub mod goat_port;
pub mod handoff_lease;
pub mod headless_browser;
pub mod image_ingest;
pub mod journal;
pub mod lanes;
pub mod live_control;
pub mod live_frames;
pub mod login_handoff_guard;
pub(crate) mod phone_cursor;
pub mod phone_port;
pub mod proof_recorder;
pub mod relay;
pub mod remote_app;
pub mod screenshot_save;
pub mod shot_options;
pub mod site_notes;
pub mod state_handoff;
pub mod supervisor;
mod tabs;
pub use self::tabs::auth_diagnostics;
pub(crate) use self::tabs::{
    dialog_page_refusal, is_blocked_cookie_evaluate_expression, route_host_blocked,
};
pub(crate) use tabs::jpeg_dimensions;
#[doc(hidden)]
pub mod test_support;
pub mod upload_guard;
pub mod win_sandbox;

pub use binding_hints::{
    AppBindingHint, ResolvedRemoteThreadContext, ScreenBindingHints, TabBindingHint,
    WindowBindingHint, format_context_records_for_prompt,
    format_context_records_for_prompt_with_threads,
};
