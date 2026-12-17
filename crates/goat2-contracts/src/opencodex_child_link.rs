//! OpenCodex Child link over Pen 2 (peer RPC `opencodex_child_link`, capability `opencodex.child_link/1`).
//!
//! An OpenCodex Home links a machine as an ephemeral OpenCodex Child (OpenCodex contract `link.ephemeral/1`) without
//! SSH: the Home's GOAT host asks the Child machine's GOAT host to supervise a `goat2-pen forward` to the Home's own
//! OpenCodex link listener and to run `ocx-child attach` with the link's data key on stdin.
//!
//! Peer wire only: no UI client reads it, so it has no TypeScript binding. Every action is closed
//! (`deny_unknown_fields`); no command, path, argument or third machine can be named.
//!
//! Credential boundary (a deliberate exception to "credentials never cross Pen 2"): [OpenCodexLinkKey] is the data key
//! the Home issued for this one Child. It crosses once, inside the Noise-encrypted peer RPC, and the Child's host hands
//! it to `ocx-child` on stdin only. It is never printed by `Debug`, never echoed by a decode error, zeroized when
//! dropped, and never part of any answer ([OpenCodexChildLinkStatus] has no field for it).

use serde::{Deserialize, Serialize};

/// An OpenCodex link id: `lnk_` and 16 lower-case hex digits (OpenCodex `relay_auth.rs` `is_valid_link_id`).
#[must_use]
pub fn is_open_codex_link_id(id: &str) -> bool {
    id.len() == 20 && id.starts_with("lnk_") && id[4..].bytes().all(is_lower_hex)
}

/// An OpenCodex API key id: 1 to 256 characters, an ASCII letter or digit first, then letters, digits, `_ . : -`
/// (OpenCodex `relay_auth.rs` `is_valid_key_id`).
#[must_use]
pub fn is_open_codex_key_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 256
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}

/// An OpenCodex link data key: `ocx_data_` and 40 lower-case hex digits (OpenCodex `state.rs`
/// `is_valid_link_token_format`).
#[must_use]
pub fn is_open_codex_link_key(key: &str) -> bool {
    key.len() == 49 && key.starts_with("ocx_data_") && key[9..].bytes().all(is_lower_hex)
}

fn is_lower_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

/// The link's data key: write-only, checked while it is decoded, zeroized when dropped.
#[derive(Clone)]
pub struct OpenCodexLinkKey(zeroize::Zeroizing<String>);

impl OpenCodexLinkKey {
    /// The key when `value` has the key's shape; a rejected value is zeroized.
    #[must_use]
    pub fn parse(value: String) -> Option<Self> {
        let value = zeroize::Zeroizing::new(value);
        is_open_codex_link_key(&value).then_some(Self(value))
    }

    /// The key itself, for the one place that hands it to `ocx-child` on stdin (and the sender's encoder).
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for OpenCodexLinkKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpenCodexLinkKey(<redacted>)")
    }
}

impl Serialize for OpenCodexLinkKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.expose())
    }
}

impl<'de> Deserialize<'de> for OpenCodexLinkKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Neither error names the value.
        let raw = String::deserialize(deserializer)
            .map_err(|_| serde::de::Error::custom("invalid link key: expected a string"))?;
        Self::parse(raw).ok_or_else(|| serde::de::Error::custom("invalid link key"))
    }
}

/// What the Home asks the Child's GOAT host to do with its OpenCodex link (closed: one of three actions).
///
/// Decoding fails with one fixed message whatever went wrong, so a value sent in the wrong field (the key as a port,
/// say) is never echoed by an error.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields,
    remote = "Self"
)]
pub enum OpenCodexChildLinkRequest {
    /// Forward `127.0.0.1:<tunnelPort>` here to the asking Home's `127.0.0.1:<homeListenerPort>` over Pen 2, then run
    /// `ocx-child attach --link-id <linkId> --tunnel-port <tunnelPort> --key-stdin` with `{apiKeyId, key}` on stdin.
    /// The forward's far end is always the machine that asked: the request cannot name another one.
    Attach {
        link_id: String,
        api_key_id: String,
        key: OpenCodexLinkKey,
        /// The port the Home issued the link for (`ocx link issue --ephemeral --tunnel-port`), on this machine.
        tunnel_port: u16,
        /// The Home's OpenCodex link listener (`listenerPort` of the issue answer), on the Home's loopback.
        home_listener_port: u16,
    },
    /// Run `ocx-child detach --json --expect-link <linkId>` and stop the forward; repeating it changes nothing.
    Detach { link_id: String },
    /// This machine's OpenCodex Child link as its GOAT host supervises it.
    Status {},
}

impl Serialize for OpenCodexChildLinkRequest {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for OpenCodexChildLinkRequest {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::deserialize(deserializer)
            .map_err(|_| serde::de::Error::custom("invalid opencodex_child_link request"))
    }
}

/// Where this machine's OpenCodex Child link stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenCodexChildLinkState {
    /// No link is supervised here.
    Detached,
    /// An attach runs now.
    Attaching,
    /// `ocx-child` attached and the forward is supervised (it may be between restarts).
    Attached,
    /// A detach runs now.
    Detaching,
    /// The forward kept failing, or the Home lost its place in this machine's mesh: the forward is no longer
    /// restarted, and `ocx-child` stays attached until the Home detaches it.
    Failed,
    /// An attach or detach ended without a known outcome (a failure, a timeout or a host restart midway): only the
    /// Home that started it can detach, which settles it.
    Uncertain,
}

/// The answer to every [OpenCodexChildLinkRequest]: what this host supervises, never a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodexChildLinkStatus {
    pub state: OpenCodexChildLinkState,
    /// Whether the asking machine is the one that attached the link; the fields below are set only then.
    #[serde(default)]
    pub owned_by_caller: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_listener_port: Option<u16>,
    /// Whether the supervised `goat2-pen forward` runs now.
    #[serde(default)]
    pub forward_running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward_pid: Option<u32>,
    /// Times the forward was restarted since the attach.
    #[serde(default)]
    pub forward_restarts: u32,
    /// The forward's last failure, one redacted line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

impl OpenCodexChildLinkStatus {
    /// Nothing supervised.
    #[must_use]
    pub fn detached() -> Self {
        Self {
            state: OpenCodexChildLinkState::Detached,
            owned_by_caller: false,
            link_id: None,
            tunnel_port: None,
            home_listener_port: None,
            forward_running: false,
            forward_pid: None,
            forward_restarts: 0,
            last_error: None,
        }
    }
}

#[cfg(test)]
#[path = "opencodex_child_link_tests.rs"]
mod tests;
