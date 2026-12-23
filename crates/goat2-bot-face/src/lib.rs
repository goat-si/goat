//! GOAT's 3D bot face for the iOS and Android apps: a bot's state and the person's touch go in, outlines come out.
//!
//! This is the Rust half of the pair described in `docs/design/2026-12-23-bot-face-3d-prd.md`. The TypeScript half is
//! `packages/bot-face/src/engine`. Both read `packages/bot-face/rig/face-rig.json` and replay the golden files in
//! `packages/bot-face/fixtures`, so a change to one belongs in the other. The modules here carry the same names.
//!
//! Plain calculation: no timers, no drawing and no platform calls. The client of the one moving face calls
//! [FaceEngine::step] with the time since its last frame, draws the picture when there is a new one, and stops its frame
//! clock for [FaceEngine::next_wake_ms]. All other faces draw [rest_frame] and need no engine.
#![forbid(unsafe_code)]

#[cfg(test)]
mod behaviour_tests;
mod engine;
mod eyes;
mod goat;
#[cfg(test)]
mod golden_tests;
mod lids;
mod math;
mod member;
mod motion;
mod moves;
mod picture;
mod plans;
mod pose;
mod rig;
mod size;
mod springs;
mod state;

pub use engine::{FaceEngine, rest_frame};
pub use moves::FaceMove;
pub use picture::{FaceFrame, FaceLayer, FaceLayerRole, PackedFrame, PackedLayer};
pub use size::{SizeRule, face_size_rule};
pub use state::*;
