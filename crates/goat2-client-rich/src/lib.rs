//! Pure Layer-0 rich-content engine shared by GOAT 2 native clients (`MIG-06`).
//!
//! Zero Tokio, zero SQLite, zero UniFFI, zero unsafe code, and zero host reverse dependencies.

#![forbid(unsafe_code)]

pub mod chart;
pub mod detector;
pub mod genui;
pub mod live_html;
