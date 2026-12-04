//! Machine argument validators (moved from goat2-host `control/machine.rs`, PART_HOT Wave 2 W2-ports):
//! the CLI and the host's `machine.*` handlers both use them.

use goat2_contracts::MachineInterest;

/// Validates a machine device id: 1..=256 ASCII chars, starts with an ASCII alphanumeric,
/// and contains only ASCII alphanumeric, `.`, `_`, or `-`.
pub fn validate_device_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 256 {
        return false;
    }
    bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Validates a Pen 2 node id: exactly 26 lowercase base32 characters (`a..=z` or `2..=7`).
pub fn validate_pen_node_id(id: &str) -> bool {
    id.len() == 26
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

/// Parses a machine interest level (`"focus"`, `"visible"`, `"summary"`).
pub fn parse_interest(value: &str) -> Option<MachineInterest> {
    match value {
        "focus" => Some(MachineInterest::Focus),
        "visible" => Some(MachineInterest::Visible),
        "summary" => Some(MachineInterest::Summary),
        _ => None,
    }
}
