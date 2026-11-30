//! Attachment upload (C5-36; P5-U2 composer attachments, lane E builds the host). A port of v1's
//! upload URL flow (packages/contracts/src/assets.ts:110-140 and chatAttachment.ts:15-23 @
//! 916b5ccc1b2): the client asks for a short-lived upload URL, POSTs the bytes over HTTP, then
//! names the attachment in `send_input`. Bytes never travel over the UI socket.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::limits::{
    ATTACHMENT_FILE_MAX_BYTES, ATTACHMENT_FILE_MIME_TYPE_MAX_CHARS, ATTACHMENT_IMAGE_MAX_BYTES,
    ATTACHMENT_NAME_MAX_CHARS,
};

/// An image type the providers take (v1 `PROVIDER_SEND_TURN_SUPPORTED_IMAGE_MIME_TYPES`,
/// chatAttachment.ts:18-23). Closed: a command names a type this build can send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub enum AttachmentImageMimeType {
    #[serde(rename = "image/gif")]
    Gif,
    #[serde(rename = "image/jpeg")]
    Jpeg,
    #[serde(rename = "image/png")]
    Png,
    #[serde(rename = "image/webp")]
    Webp,
}

/// What `create_attachment_upload_url` asks to upload (v1 `AttachmentCreateUploadUrlInput`,
/// assets.ts:115-138). `name` is trimmed and 1..=[ATTACHMENT_NAME_MAX_CHARS] UTF-16 units after
/// trimming; `sizeBytes` is the exact byte count the upload must carry, at least 1 and at most
/// [ATTACHMENT_IMAGE_MAX_BYTES] for an image or [ATTACHMENT_FILE_MAX_BYTES] for a file; a file's
/// `mimeType` is trimmed and 1..=[ATTACHMENT_FILE_MIME_TYPE_MAX_CHARS] UTF-16 units. `type` is
/// required (v1 let an image leave it out). Closed; checked by serde on read with one fixed error
/// that never echoes input (the schema counts code points and cannot trim, see PROVENANCE).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AttachmentUploadRequest {
    #[schemars(extend("additionalProperties" = false))]
    Image {
        #[schemars(length(min = 1, max = 255), regex(pattern = r"\S"))]
        name: String,
        mime_type: AttachmentImageMimeType,
        #[ts(as = "u64")]
        #[schemars(range(min = 1, max = 10485760))]
        size_bytes: u64,
    },
    #[schemars(extend("additionalProperties" = false))]
    File {
        #[schemars(length(min = 1, max = 255), regex(pattern = r"\S"))]
        name: String,
        #[schemars(length(min = 1, max = 100), regex(pattern = r"\S"))]
        mime_type: String,
        #[ts(as = "u64")]
        #[schemars(range(min = 1, max = 52428800))]
        size_bytes: u64,
    },
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn trimmed(s: String, max: usize) -> Option<String> {
    let t = s.trim();
    (!t.is_empty() && utf16_len(t) <= max).then(|| t.to_string())
}

impl<'de> Deserialize<'de> for AttachmentUploadRequest {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(
            tag = "type",
            rename_all = "snake_case",
            rename_all_fields = "camelCase",
            deny_unknown_fields
        )]
        enum Raw {
            Image {
                name: String,
                mime_type: AttachmentImageMimeType,
                size_bytes: u64,
            },
            File {
                name: String,
                mime_type: String,
                size_bytes: u64,
            },
        }
        let bad = || serde::de::Error::custom("invalid attachment upload");
        match Raw::deserialize(d).map_err(|_| bad())? {
            Raw::Image {
                name,
                mime_type,
                size_bytes,
            } if (1..=ATTACHMENT_IMAGE_MAX_BYTES).contains(&size_bytes) => Ok(Self::Image {
                name: trimmed(name, ATTACHMENT_NAME_MAX_CHARS).ok_or_else(bad)?,
                mime_type,
                size_bytes,
            }),
            Raw::File {
                name,
                mime_type,
                size_bytes,
            } if (1..=ATTACHMENT_FILE_MAX_BYTES).contains(&size_bytes) => Ok(Self::File {
                name: trimmed(name, ATTACHMENT_NAME_MAX_CHARS).ok_or_else(bad)?,
                mime_type: trimmed(mime_type, ATTACHMENT_FILE_MIME_TYPE_MAX_CHARS)
                    .ok_or_else(bad)?,
                size_bytes,
            }),
            _ => Err(bad()),
        }
    }
}

/// The answer to `create_attachment_upload_url` (v1 `AttachmentCreateUploadUrlResult`,
/// assets.ts:140-148): the new attachment's id (1..=256), the path to POST the bytes to
/// (`/api/attachments/upload/<token>`, at most 4096 characters, relative to the host's HTTP
/// origin), and when that path stops working, in Unix milliseconds
/// ([crate::limits::ATTACHMENT_UPLOAD_URL_TTL_MS] after it was made). Checked on read.
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentUploadUrl {
    #[schemars(length(min = 1, max = 256), regex(pattern = r"\S"))]
    pub attachment_id: String,
    #[schemars(
        length(max = 4096),
        regex(pattern = r"^/api/attachments/upload/(?!\.{1,2}$)[\w.-]+$")
    )]
    pub relative_url: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub expires_at: u64,
}

/// The upload path rule: `/api/attachments/upload/` then one token of `[A-Za-z0-9_.-]` that is
/// not `.` or `..` (v1's pattern, assets.ts:143).
pub fn valid_upload_path(path: &str) -> bool {
    let Some(token) = path.strip_prefix("/api/attachments/upload/") else {
        return false;
    };
    path.len() <= 4096
        && !token.is_empty()
        && token != "."
        && token != ".."
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
}

fn valid_upload_url(id: &str, path: &str) -> bool {
    !id.trim().is_empty() && utf16_len(id) <= 256 && valid_upload_path(path)
}

/// Written only when a reader would take it: the host cannot send an empty id or a bad path.
impl Serialize for AttachmentUploadUrl {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        if !valid_upload_url(&self.attachment_id, &self.relative_url) {
            return Err(serde::ser::Error::custom("invalid attachment upload url"));
        }
        let mut st = s.serialize_struct("AttachmentUploadUrl", 3)?;
        st.serialize_field("attachmentId", &self.attachment_id)?;
        st.serialize_field("relativeUrl", &self.relative_url)?;
        struct Ms(u64);
        impl Serialize for Ms {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                crate::serde_util::safe_u64::serialize(&self.0, s)
            }
        }
        st.serialize_field("expiresAt", &Ms(self.expires_at))?;
        st.end()
    }
}

impl<'de> Deserialize<'de> for AttachmentUploadUrl {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            attachment_id: String,
            relative_url: String,
            #[serde(with = "crate::serde_util::safe_u64")]
            expires_at: u64,
        }
        let raw = Raw::deserialize(d)
            .map_err(|_| serde::de::Error::custom("invalid attachment upload url"))?;
        if !valid_upload_url(&raw.attachment_id, &raw.relative_url) {
            return Err(serde::de::Error::custom("invalid attachment upload url"));
        }
        Ok(Self {
            attachment_id: raw.attachment_id,
            relative_url: raw.relative_url,
            expires_at: raw.expires_at,
        })
    }
}
