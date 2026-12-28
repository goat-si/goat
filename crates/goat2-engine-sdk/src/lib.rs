//! Native Pi, OmO and Muse drivers for GOAT.
//!
//! Each session runs in its own engine process and process group.

pub mod attachments;
pub mod capabilities;
pub mod catalog;
/// Redaction of engine events and diagnostics.
pub mod event_redaction;
mod inline_image;
mod jsonl;
pub mod muse;
pub mod pi;
pub mod process;
mod terminal;
mod translator;
mod workspace_trust;

pub use attachments::AttachmentResolver;
pub use muse::MuseFactory;
pub use pi::{PiFactory, PiProfile};
pub use workspace_trust::WorkspaceTrust;
