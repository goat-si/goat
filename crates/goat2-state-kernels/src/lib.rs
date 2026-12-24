//! The pure rules behind five safety-critical decisions, without IO, clocks, allocation or unsafe code.
//!
//! Every input (time, fences, digests, path text) is an argument. Each module has Kani proofs in `src/proofs/`, a TLA+
//! model in `formal/tla/` and a recorded trace in `formal/traces/`; see `formal/README.md`.
#![no_std]
#![forbid(unsafe_code)]

pub mod hub_lease;
pub mod pen_liveness_preimage;
pub mod replay_ring;
pub mod worktree_path_guard;
pub mod ws_z1_codec;
