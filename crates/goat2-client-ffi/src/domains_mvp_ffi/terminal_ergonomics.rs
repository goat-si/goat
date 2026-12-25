//! UniFFI facade for the terminal's key bar and pinch (`goat2_client_core::domains::terminal::ergonomics`).

use goat2_client_core::domains::terminal as core;

/// One key of the bar. `bytes` is empty for a key that acts in the app.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTerminalBarKey {
    pub id: String,
    pub bytes: Option<String>,
}

/// The keys of the bar from left to right.
#[uniffi::export]
pub fn terminal_key_bar(is_mac: bool) -> Vec<FfiTerminalBarKey> {
    core::terminal_key_bar(is_mac)
        .into_iter()
        .map(|key| FfiTerminalBarKey {
            id: key.id.to_owned(),
            bytes: key.bytes.map(str::to_owned),
        })
        .collect()
}

/// The text size after a pinch that began at `start_pt`.
#[uniffi::export]
pub fn terminal_pinch_font_size(start_pt: f64, scale: f64) -> f64 {
    core::terminal_pinch_font_size(start_pt, scale)
}
