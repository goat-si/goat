//! Pure Layer-0 client wire utilities shared by GOAT 2 native clients (`MIG-17`, `MIG-20`).
//!
//! Zero Tokio, zero SQLite, zero UniFFI, zero unsafe code, and zero host reverse dependencies.

#![forbid(unsafe_code)]

pub mod errors;
pub mod id;
pub mod priority;
pub mod priority_rows;
pub mod redaction;
pub mod time;
