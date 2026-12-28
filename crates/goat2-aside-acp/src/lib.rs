//! Standalone ACP stdio bridge for Aside (`aside-acp`).

pub mod catalog;
pub mod cli;
mod cli_stderr;
pub mod config;
pub mod errors;
mod jsonc;
pub mod local_models;
pub mod remote;
mod remote_stream;
pub mod server;
pub mod state;
mod turn;
pub mod usage;
