//! Host-bound question lookup (`questions_of`); pure ask checks and formatting live in
//! `goat2_host_ports::bot::asks`.

use goat2_contracts::{ItemId, ThreadId, TurnItemBody, UserInputQuestion};

use crate::core::Host;

pub use goat2_host_ports::bot::asks::*;

/// The questions of a request's waiting item, from the thread log.
pub fn questions_of(host: &Host, thread: &ThreadId, item: &ItemId) -> Vec<UserInputQuestion> {
    let Ok(lines) = host.store().read_after(thread, 0) else {
        return Vec::new();
    };
    lines
        .into_iter()
        .rev()
        .find_map(|l| match l.event {
            goat2_contracts::LogEvent::ItemCompleted(done) if &done.item.id == item => {
                match done.item.body {
                    TurnItemBody::UserInputRequest { questions, .. } => Some(questions),
                    _ => None,
                }
            }
            _ => None,
        })
        .unwrap_or_default()
}
