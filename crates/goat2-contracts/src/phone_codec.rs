//! Contracts for a future negotiated phone codec; no host advertises it yet.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A host may name this in `phone_hello.hello.capabilities` only when it serves
/// `select_phone_codec` and terminal patches.
pub const PHONE_CODEC_CAPABILITY: &str = "phone_codec/1";
pub const PHONE_CODEC_DICTIONARIES_MAX: usize = 8;
/// The Go phone bridge's `socket.go` `maxReceiveBytes` and the host's
/// `limits::HOST_FRAME_MAX_BYTES` both bound a host text frame to 8 MiB.
pub const PHONE_CODEC_DECOMPRESSED_MAX: usize = crate::limits::HOST_FRAME_MAX_BYTES;
pub const PHONE_CODEC_ZSTD_JSON: u8 = 1;
/// Conservative character limit per column until the VT width model is available.
pub const TERMINAL_PATCH_CHARS_PER_COL_MAX: usize = 2;

crate::open_enum! {
    pub enum PhoneCodec => PhoneCodecKnown { ZstdJson => "zstd_json", }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhoneEnvelope<'a> {
    pub kind: u8,
    pub dictionary: u32,
    pub payload: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneEnvelopeError {
    ShortHeader,
    UnknownVersion,
    UnknownKind,
    EmptyPayload,
}

/// Encodes one envelope. Kind 1 is one zstd frame containing one HostFrame's
/// JSON text; dictionary 0 means no dictionary. This function does not compress.
pub fn encode_phone_envelope(kind: u8, dictionary: u32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(6 + payload.len());
    bytes.extend_from_slice(&[1, kind]);
    bytes.extend_from_slice(&dictionary.to_be_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

pub fn decode_phone_envelope(bytes: &[u8]) -> Result<PhoneEnvelope<'_>, PhoneEnvelopeError> {
    if bytes.len() < 6 {
        return Err(PhoneEnvelopeError::ShortHeader);
    }
    if bytes[0] != 1 {
        return Err(PhoneEnvelopeError::UnknownVersion);
    }
    if bytes[1] != PHONE_CODEC_ZSTD_JSON {
        return Err(PhoneEnvelopeError::UnknownKind);
    }
    if bytes.len() == 6 {
        return Err(PhoneEnvelopeError::EmptyPayload);
    }
    Ok(PhoneEnvelope {
        kind: bytes[1],
        dictionary: u32::from_be_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]),
        payload: &bytes[6..],
    })
}

fn color_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"anyOf": [{"type":"null"}, {"type":"integer", "minimum":0, "maximum":255}, {"type":"integer", "minimum":16777216, "maximum":33554431}]})
}
fn color<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let value = Option::<u32>::deserialize(d)?;
    if value.is_some_and(|n| n > 255 && !(0x0100_0000..=0x01ff_ffff).contains(&n)) {
        return Err(serde::de::Error::custom("invalid terminal color"));
    }
    Ok(value)
}
fn is_false(value: &bool) -> bool {
    !value
}

/// Color is a palette index 0..=255 or 0x01000000 | 0xRRGGBB.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalStyle {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "color"
    )]
    #[ts(optional)]
    #[schemars(schema_with = "color_schema")]
    pub fg: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "color"
    )]
    #[ts(optional)]
    #[schemars(schema_with = "color_schema")]
    pub bg: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub dim: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub underline: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub inverse: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub strike: bool,
}

/// Run text represents terminal cells: wide glyphs occupy two cells and combining
/// marks join the preceding cell, as counted by the host's VT model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalRun {
    pub text: String,
    pub style: u16,
}
/// Replaces the entire row; cells after the runs are blank in the default style.
/// Empty runs denote a blank row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalPatchLine {
    pub row: u16,
    pub runs: Vec<TerminalRun>,
}

/// Screen contents after the referenced terminal output cursor. Unlisted rows
/// are unchanged unless `full` is set, in which case every row is present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerminalPatch {
    pub cols: u16,
    pub rows: u16,
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub cursor_visible: bool,
    pub full: bool,
    pub styles: Vec<TerminalStyle>,
    pub lines: Vec<TerminalPatchLine>,
}

impl TerminalPatch {
    /// Check screen geometry, ordering, run references and cursor bounds.
    pub fn check(&self) -> bool {
        if self.cols == 0
            || self.rows == 0
            || self.cols > crate::limits::TERMINAL_COLS_MAX
            || self.rows > crate::limits::TERMINAL_ROWS_MAX
            || self.cursor_row >= self.rows
            || self.cursor_col >= self.cols
            || self.styles.len() > 256
        {
            return false;
        }
        let mut previous = None;
        for line in &self.lines {
            if line.row >= self.rows || previous.is_some_and(|row| line.row <= row) {
                return false;
            }
            previous = Some(line.row);
            let mut chars = 0usize;
            for run in &line.runs {
                if usize::from(run.style) >= self.styles.len() {
                    return false;
                }
                for c in run.text.chars() {
                    if c.is_control() {
                        return false;
                    }
                    chars += 1;
                    if chars > usize::from(self.cols) * TERMINAL_PATCH_CHARS_PER_COL_MAX {
                        return false;
                    }
                }
            }
        }
        !self.full || self.lines.len() == usize::from(self.rows)
    }
}
