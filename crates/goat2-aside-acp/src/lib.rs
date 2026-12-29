//! Standalone ACP stdio bridge for Aside (`aside-acp`).

pub mod catalog;
mod citations;
pub mod cli;
mod cli_discovery;
mod cli_stderr;
mod commands;
pub mod config;
pub mod errors;
pub mod ext;
mod jsonc;
mod local_media;
pub mod local_models;
mod media;
mod proactive;
mod prompt;
pub mod remote;
mod remote_media;
mod remote_stream;
mod remote_tools;
mod remote_usage;
pub mod server;
mod session_delete;
mod session_options;
pub mod state;
mod steer;
mod turn;
pub mod usage;
