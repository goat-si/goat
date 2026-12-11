//! GOAT v1 behaviour specs and recorded-session scenarios for equal-behaviour checks.
pub mod scenario;
pub mod trace;

pub mod compare;
pub mod goat2_map;
pub mod goat2_runner;
pub mod loader;
mod locked;
pub mod refs;
pub mod target;
pub mod transcript;

pub mod fake_acp;
pub mod fake_claude;
pub mod fake_codex;
pub mod mesh30;
pub mod part1_demo;
