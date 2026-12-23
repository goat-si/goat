//! Binary framing (`T1`, capability `terminal_ws.binary/1`) for raw terminal PTY output.
//!
//! Streams raw PTY bytes directly over WebSocket `Message::Binary` without lossy UTF-8 conversion
//! (`String::from_utf8_lossy`) or JSON string escaping, while remaining orthogonal to JSON text
//! frames (`{`), `client_ws.zstd/1` (`Z1`), and SchemaBinary (`GSB1`).
//!
//! Wire layout (28-byte fixed big-endian header):
//! - `0..2`   magic `T1` (`[0x54, 0x31]`)
//! - `2`      version/kind (`0x01` = raw PTY output)
//! - `3`      flags (`bit 0` = `gap`, `bit 1` = `reset`, `bit 2` = `seq`, bits `3..7` reserved = 0)
//! - `4..12`  `epoch: u64` big-endian
//! - `12..20` `position: u64` big-endian
//! - `20..22` `sub_id_len: u16` big-endian
//! - `22..24` `terminal_id_len: u16` big-endian
//! - `24..28` `data_len: u32` big-endian
//! - `28..`   with `seq`: `seq: u64` big-endian; then `sub_id` (UTF-8), `terminal_id` (UTF-8), `data` (raw
//!   PTY bytes)
//!
//! `seq` is only sent on a connection that was granted [goat2_contracts::TERMINAL_SEQ_CAP].

use goat2_contracts::limits;

/// Transport capability token offered in `transport_negotiate` for binary PTY output frames.
pub const TERMINAL_WS_BINARY_CAP: &str = "terminal_ws.binary/1";
/// 2-byte frame magic distinguishing `terminal_ws.binary/1` from `Z1`, `GSB1`, and JSON `{`.
pub const MAGIC: [u8; 2] = *b"T1";
/// Frame version/kind for raw terminal PTY output.
pub const VERSION_OUTPUT: u8 = 0x01;
/// Header flag: bytes between the previous cursor and this chunk were dropped (`gap: true`).
pub const FLAG_GAP: u8 = 0x01;
/// Header flag: client must reset its terminal emulator before applying `data` (`reset: true`).
pub const FLAG_RESET: u8 = 0x02;
/// Header flag: the attach's newest output event number follows the fixed header.
pub const FLAG_SEQ: u8 = 0x04;
/// Fixed header byte length before variable-length IDs and raw PTY payload.
pub const HEADER_LEN: usize = 28;
const SEQ_LEN: usize = 8;

/// Encodes one `terminal_output` frame into a `T1` binary envelope.
/// Returns `None` if the identifiers overflow `u16`, payload overflows `u32`, or the total
/// wire frame would exceed [`limits::HOST_FRAME_MAX_BYTES`].
#[allow(clippy::too_many_arguments)] // -- mirrors the exact 8 wire header/body fields of a T1 terminal_output frame
pub fn encode_terminal_output(
    sub_id: &str,
    terminal_id: &str,
    epoch: u64,
    position: u64,
    seq: Option<u64>,
    gap: bool,
    reset: bool,
    data: &[u8],
) -> Option<Vec<u8>> {
    if sub_id.is_empty() || terminal_id.is_empty() {
        return None;
    }
    let sub_len = u16::try_from(sub_id.len()).ok()?;
    let term_len = u16::try_from(terminal_id.len()).ok()?;
    let data_len = u32::try_from(data.len()).ok()?;
    let total = HEADER_LEN
        .checked_add(seq.map_or(0, |_| SEQ_LEN))?
        .checked_add(sub_id.len())?
        .checked_add(terminal_id.len())?
        .checked_add(data.len())?;
    if total > limits::HOST_FRAME_MAX_BYTES {
        return None;
    }
    let flags = (u8::from(gap) * FLAG_GAP)
        | (u8::from(reset) * FLAG_RESET)
        | (u8::from(seq.is_some()) * FLAG_SEQ);
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&MAGIC);
    out.push(VERSION_OUTPUT);
    out.push(flags);
    out.extend_from_slice(&epoch.to_be_bytes());
    out.extend_from_slice(&position.to_be_bytes());
    out.extend_from_slice(&sub_len.to_be_bytes());
    out.extend_from_slice(&term_len.to_be_bytes());
    out.extend_from_slice(&data_len.to_be_bytes());
    if let Some(seq) = seq {
        out.extend_from_slice(&seq.to_be_bytes());
    }
    out.extend_from_slice(sub_id.as_bytes());
    out.extend_from_slice(terminal_id.as_bytes());
    out.extend_from_slice(data);
    Some(out)
}

/// Decoded `T1` binary terminal output frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedTerminalOutput {
    pub sub_id: String,
    pub terminal_id: String,
    pub epoch: u64,
    pub position: u64,
    pub seq: Option<u64>,
    pub gap: bool,
    pub reset: bool,
    pub data: Vec<u8>,
}

/// Decodes and strictly validates one `T1` binary terminal output frame.
pub fn decode_terminal_output(bytes: &[u8]) -> Result<DecodedTerminalOutput, &'static str> {
    if bytes.len() < HEADER_LEN {
        return Err("truncated T1 header");
    }
    if bytes.len() > limits::HOST_FRAME_MAX_BYTES {
        return Err("T1 frame exceeds HOST_FRAME_MAX_BYTES");
    }
    if bytes[0..2] != MAGIC {
        return Err("invalid T1 magic");
    }
    if bytes[2] != VERSION_OUTPUT {
        return Err("unsupported T1 version");
    }
    let flags = bytes[3];
    if flags & !(FLAG_GAP | FLAG_RESET | FLAG_SEQ) != 0 {
        return Err("reserved T1 flag bits set");
    }
    let epoch = u64::from_be_bytes(bytes[4..12].try_into().unwrap());
    let position = u64::from_be_bytes(bytes[12..20].try_into().unwrap());
    let sub_len = u16::from_be_bytes([bytes[20], bytes[21]]) as usize;
    let term_len = u16::from_be_bytes([bytes[22], bytes[23]]) as usize;
    let data_len = u32::from_be_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]) as usize;
    if sub_len == 0 || term_len == 0 {
        return Err("empty sub_id or terminal_id");
    }
    let sub_start = HEADER_LEN + if flags & FLAG_SEQ == 0 { 0 } else { SEQ_LEN };
    let expected = sub_start
        .checked_add(sub_len)
        .and_then(|n| n.checked_add(term_len))
        .and_then(|n| n.checked_add(data_len))
        .ok_or("length overflow")?;
    if expected != bytes.len() {
        return Err("T1 frame length mismatch");
    }
    let seq = (flags & FLAG_SEQ != 0)
        .then(|| u64::from_be_bytes(bytes[HEADER_LEN..sub_start].try_into().unwrap()));
    let term_start = sub_start + sub_len;
    let data_start = term_start + term_len;
    let sub_id = std::str::from_utf8(&bytes[sub_start..term_start])
        .map_err(|_| "invalid sub_id utf8")?
        .to_owned();
    let terminal_id = std::str::from_utf8(&bytes[term_start..data_start])
        .map_err(|_| "invalid terminal_id utf8")?
        .to_owned();
    Ok(DecodedTerminalOutput {
        sub_id,
        terminal_id,
        epoch,
        position,
        seq,
        gap: flags & FLAG_GAP != 0,
        reset: flags & FLAG_RESET != 0,
        data: bytes[data_start..].to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_korean_emoji_and_raw_non_utf8_bytes_losslessly() {
        let mut raw = Vec::new();
        raw.extend_from_slice("안녕하세요 🚀\x1b[32mOK\x1b[0m".as_bytes());
        raw.extend_from_slice(&[0xff, 0xfe, 0xed, 0x95]); // raw non-UTF-8 / split tail bytes
        for seq in [None, Some(99)] {
            let encoded =
                encode_terminal_output("sub-1", "term-42", 7, 12345, seq, true, false, &raw)
                    .expect("fits cap");
            let decoded = decode_terminal_output(&encoded).expect("valid T1");
            assert_eq!(
                decoded,
                DecodedTerminalOutput {
                    sub_id: "sub-1".into(),
                    terminal_id: "term-42".into(),
                    epoch: 7,
                    position: 12345,
                    seq,
                    gap: true,
                    reset: false,
                    data: raw.clone(),
                }
            );
        }
    }

    #[test]
    fn refuses_oversized_or_malformed_t1_frames() {
        let too_big = vec![b'a'; limits::HOST_FRAME_MAX_BYTES];
        assert!(encode_terminal_output("s", "t", 1, 0, None, false, false, &too_big).is_none());
        assert!(encode_terminal_output("", "t", 1, 0, None, false, false, b"hi").is_none());
        assert!(encode_terminal_output("s", "", 1, 0, None, false, false, b"hi").is_none());

        let mut frame =
            encode_terminal_output("s", "t", 1, 2, Some(3), false, true, b"hi").unwrap();
        // Reserved flag bit rejected.
        frame[3] |= 0x08;
        assert!(decode_terminal_output(&frame).is_err());
        frame[3] &= !0x08;
        // Truncated frame rejected.
        assert!(decode_terminal_output(&frame[..frame.len() - 1]).is_err());
        // Wrong magic rejected.
        frame[0] = b'Z';
        assert!(decode_terminal_output(&frame).is_err());
    }
}
