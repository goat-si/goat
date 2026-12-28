//! The desktop-app engine's pure building blocks, ported from v1
//! apps/server/src/screenCode/Desktop*.ts @ 916b5ccc1b2 as close to line by line as Rust allows
//! (owner 2026-11-30), so the screen cell's prelude sees v1's element and observation shapes.
//! Each file names its v1 source; the engine that wires them to the driver and the screen port
//! comes in later slices.

pub mod ax_text;
pub mod bound;
pub mod browser_surface;
pub mod clipboard_owner;
pub mod display_guard;
pub mod driver_replies;
pub mod element_recovery;
pub mod ephemeral_screenshot;
pub mod evidence;
pub mod expected_change;
pub mod frames;
#[cfg(test)]
mod golden_tests;
pub mod gone_hint;
pub mod guards;
pub mod hops;
pub mod host;
pub mod input_plan;
pub mod launch;
pub mod menubar_shortcuts;
pub mod observation_budget;
pub mod observations;
pub mod observe;
pub mod observe_depth;
#[cfg(test)]
mod observe_privacy_tests;
pub mod observe_read;
#[cfg(test)]
mod observe_tests;
pub mod panels;
pub mod selection_extras;
pub mod sheets;
pub mod shot_delivery;
pub mod silent_freeze;
pub mod snapshot_delta;
pub mod stale_targets;
pub mod state_badges;
pub mod target_points;
pub mod tree_effect;
pub mod tree_state;
pub mod tree_text;
pub mod wait;
pub mod webapp_shim;
pub mod window_check;
pub mod window_closure;
pub mod window_intent;
pub mod window_replace;
pub mod window_stack;
pub mod windows;
pub mod windows_confine;

#[cfg(test)]
mod v1_window_tests;

pub mod settle;
