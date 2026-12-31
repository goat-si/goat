//! Files a Fleet Hub bot conversation can carry. A Hub archive replays the whole history and its
//! v1 readers (20261215.1 and later) hold each blob to 32 MiB, so a larger file is refused before
//! the input is accepted: once in the history it would fail every later Hub export.

/// The largest file an Auto Hub archive v1 reader takes.
pub const HUB_MAX_BLOB_BYTES: usize = 32 * 1024 * 1024;

/// Installed with the thread directory when a Hub imports a conversation.
pub const HUB_SOURCE_MARKER: &str = "hub-source";

/// The refusal a person sees.
pub const HUB_FILE_TOO_LARGE: &str =
    "Each file in a Hub bot conversation must be 32 MiB or smaller.";

/// Why a Hub bot conversation (`hub`) refuses files of these sizes, if it does.
pub fn refusal(hub: bool, mut sizes: impl Iterator<Item = u64>) -> Option<&'static str> {
    (hub && sizes.any(|size| size > HUB_MAX_BLOB_BYTES as u64)).then_some(HUB_FILE_TOO_LARGE)
}
