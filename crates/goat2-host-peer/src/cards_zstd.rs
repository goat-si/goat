//! Compressed cards on `/mesh/cards`. One card is about 1 KB, too short for the plain zstd of the thread
//! stream, so these frames use the pinned dictionary of [crate::client_compression] and shrink to a third.
//!
//! Gated in both directions: the owner lists [PEER_CARDS_ZSTD] in the stream's `mesh_hello`, and only a
//! viewer that finds it sends [opt_in] before it subscribes. Any other pair of versions keeps text.

use crate::client_compression::{self, ClientWsZstdMode, DecodeError, OFFLOAD_BYTES};

/// The capability, and the codec the opt-in names. The suffix is the hash of the dictionary.
pub const PEER_CARDS_ZSTD: &str = "peer_cards.zstd/1:09b78446ef28d6cc";

pub fn offered(hello: &goat2_contracts::MeshHello) -> bool {
    hello.capabilities.iter().any(|c| c == PEER_CARDS_ZSTD)
}

pub fn opt_in() -> String {
    serde_json::json!({ "type": "peer_compression", "codec": PEER_CARDS_ZSTD }).to_string()
}

pub fn is_opt_in(text: &str) -> bool {
    text == opt_in()
}

/// The binary message for a card frame, or None when it goes as text: every type but the bulk ones, a frame
/// that carries a secret marker, one that does not shrink, and one too large to decode between two reads.
pub fn encode(text: &str) -> Option<Vec<u8>> {
    if text.len() >= OFFLOAD_BYTES {
        return None;
    }
    client_compression::encode_outbound(text, ClientWsZstdMode::Dict)
}

pub fn decode(bytes: &[u8]) -> Result<String, DecodeError> {
    client_compression::decode_binary_envelope(bytes, ClientWsZstdMode::Dict, OFFLOAD_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(title: &str) -> String {
        serde_json::json!({"type": "card_changed", "subId": "cards", "card": {"id": "t", "title": title}})
            .to_string()
    }

    #[test]
    fn a_card_round_trips_smaller_and_other_frames_stay_text() {
        let text = card(&"a title of ordinary words ".repeat(8));
        let packed = encode(&text).expect("compressed");
        assert!(packed.len() < text.len());
        assert_eq!(decode(&packed).unwrap(), text);
        assert!(encode(&text.replace("card_changed", "mesh_hello")).is_none());
        let marked = text.replace("\"title\"", "\"password\"");
        assert_ne!(marked, text);
        assert!(encode(&marked).is_none());
        assert!(encode(&card(&"x".repeat(OFFLOAD_BYTES))).is_none());
    }

    #[test]
    fn a_frame_past_the_bound_or_damaged_is_refused() {
        let mut packed = encode(&card(&"words ".repeat(50))).unwrap();
        packed[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(decode(&packed), Err(DecodeError::TooLarge));
        assert!(decode(b"junk").is_err());
    }

    #[test]
    fn the_capability_names_the_dictionary_and_only_the_exact_opt_in_counts() {
        assert!(PEER_CARDS_ZSTD.ends_with(goat2_contracts::CLIENT_WS_ZSTD_DICT_SHA256_16));
        assert!(is_opt_in(&opt_in()));
        assert!(!is_opt_in(
            r#"{"type":"peer_compression","codec":"zstd/1"}"#
        ));
    }
}
