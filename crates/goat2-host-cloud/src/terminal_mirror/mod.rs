//! Rules for showing and answering a command-line program that runs in one of this host's terminals.
//!
//! Everything here is pure: callers bring the screen, the program's reports and the clock, and get back what to show and
//! what may be typed. Nothing reads a terminal, a file or the time.
//!
//! - [reducer]: what the program is doing, from the evidence of one terminal epoch.
//! - [ticket]: which prompt is on screen, and the single-use permission to answer it.
//! - [redact]: the text that may leave the host.

pub mod redact;
pub mod reducer;
pub mod ticket;

#[cfg(test)]
mod redact_gutter_tests;
#[cfg(test)]
mod redact_known_tests;
#[cfg(test)]
mod redact_tests;
#[cfg(test)]
mod reducer_tests;
#[cfg(test)]
mod ticket_tests;
