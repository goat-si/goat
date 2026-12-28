//! The short authentication string a phone shows for a pairing, computed from its definition (`pen/protocol`, "Pairing
//! code") and apart from `goat2_pen_proto::noise`, so a test can hold a node's code against it as the Go phone did.

use sha2::{Digest as _, Sha256};

/// SHA-256 over the label and the phone's own handshake hash.
pub fn pair_sas(handshake_hash: &[u8; 32]) -> [u8; 32] {
    Sha256::digest([&b"goat-pair/1 sas"[..], handshake_hash].concat()).into()
}

/// The first eight bytes as a big-endian number, its last six decimal digits.
pub fn pair_code(sas: &[u8; 32]) -> String {
    let n = sas[..8].iter().fold(0u128, |n, b| n * 256 + u128::from(*b));
    let digits = format!("{n:020}");
    digits[digits.len() - 6..].to_owned()
}
