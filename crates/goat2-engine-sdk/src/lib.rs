//! Native Pi, OmO and Muse drivers for GOAT.
//!
//! Each session runs in its own engine process and process group.

pub mod attachments;
pub mod capabilities;
pub mod catalog;
/// Redaction of helper-compatible engine events and diagnostics.
pub mod event_redaction;
mod jsonl;
pub mod muse;
pub mod pi;
pub mod process;
mod terminal;
mod translator;

pub use attachments::AttachmentResolver;
pub use goat2_engine_api::native_switch;
pub use muse::MuseFactory;
pub use pi::{PiFactory, PiProfile};
