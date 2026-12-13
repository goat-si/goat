use super::*;
use crate::cua::driver_setup::DriverMissingCause;
use crate::screen::app_port::{AppBinding, AppLimits};
include!("../browser_surface_tests.rs");

// The cases live in tests/*_tests.rs, included here so every test keeps its
// cua::engine::tests:: path.
include!("tests/fixtures_grants_pause_tests.rs");
include!("tests/approvals_refusals_tests.rs");
include!("tests/real_apps_stop_tests.rs");
include!("tests/cursor_sync_tests.rs");
include!("tests/cursor_phases_overlay_tests.rs");
include!("tests/capture_fence_tests.rs");
include!("tests/capture_stop_frame_tests.rs");
include!("tests/bind_session_lock_tests.rs");
include!("tests/overlay_lease_tests.rs");
include!("tests/live_cursor_frames_tests.rs");
include!("tests/live_frames_transport_tests.rs");
include!("tests/zoom_wait_takeover_tests.rs");
include!("tests/screen_capture_switch_tests.rs");
include!("tests/refusal_evidence_tests.rs");
include!("tests/readiness_redaction_tests.rs");
include!("tests/readiness_snapshot_tests.rs");
include!("tests/session_revival_batch_tests.rs");
include!("tests/recycle_press_key_batch_tests.rs");
include!("tests/cua_issues_tests.rs");
include!("tests/respawn_cap_tests.rs");
include!("tests/front_modal_tests.rs");
include!("tests/escape_tap_tests.rs");
include!("tests/ax_privacy_tests.rs");
include!("tests/clipboard_owner_tests.rs");
include!("tests/hover_tests.rs");
include!("tests/window_yield_tests.rs");
include!("tests/secret_fill_tests.rs");
include!("tests/idle_reclaim_tests.rs");
include!("tests/live_retro_s2m1_tests.rs");
include!("tests/linux_bound_identity_tests.rs");
include!("tests/reliability_safety_tests.rs");
include!("tests/full_access_run_gate_tests.rs");
