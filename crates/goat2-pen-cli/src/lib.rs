//! Pen CLI. Each binary fixes its release or Dev channel at startup.
//! Keep this crate independent of `goat2-host*`. The phone library owns `goat2-pen-rs`.

pub mod channel;
pub mod control_client;
mod isprint;
pub mod pq_flag;
pub mod usage;
pub mod verbs;
