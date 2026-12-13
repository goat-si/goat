//! The agent cursor (Part 3, lane P3-K). The host alone decides each target's cursor phase and
//! point; every drawing surface (browser panel, mirror, phone, native overlay) only draws the
//! `AgentCursorSnapshot` it is sent, with `packages/agent-cursor`. A cell script can ask for a host
//! call but can never publish cursor state (v1 `apps/server/src/cua/ScreenCursorPhases.ts:16`).

pub mod hub;
pub mod phases;
pub mod relay;

pub use hub::CursorHub;
pub use phases::{
    CallKey, CursorHideReason, CursorPhaseEvent, CursorPointMeta, CursorSink, CursorView,
    HostCallGuard, ScreenCursorPhases, ScreenTargetKind, ScreenTargetRef,
};
pub use relay::{CURSOR_FRAME_GAP, CursorFrame, CursorRelay};
