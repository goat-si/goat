//! The joiner's follow-up line on a join.code connection (pen/internal/daemon/codejoin.go:638-660).

use super::bound::OpOnly;
use super::godecode::decode_struct;
use super::gojson;

/// The op the daemon reads from the follow-up line: "cancel" when the connection ended before a full line (None),
/// "invalid" when the line is not JSON Go decodes into {op string}, else its op ("" when absent or null).
pub fn follow_up_op(line: Option<&[u8]>) -> String {
    let Some(line) = line else {
        return "cancel".to_owned();
    };
    let mut head = OpOnly::default();
    match gojson::parse(line).and_then(|value| decode_struct(&mut head, &value)) {
        Ok(()) => head.0,
        Err(_) => "invalid".to_owned(),
    }
}

/// The join's error for any op but "confirm" (codejoin.go:659-661); None for "confirm".
pub fn follow_up_error(op: &str) -> Option<String> {
    (op != "confirm").then(|| format!("cancelled: {op}"))
}
