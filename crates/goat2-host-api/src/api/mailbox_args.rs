//! Wire arguments, results, and redacted types for the external MCP bidirectional mailbox
//! (`mailbox.register`, `mailbox.send`, `mailbox.read`, `mailbox.wait`, `mailbox.close`).

use std::fmt;

use serde::{Deserialize, Serialize};

/// Message kind carried in `mailbox.send` and delivered via `mailbox.read` / `mailbox.wait`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MailboxMessageKind {
    Progress,
    #[default]
    Reply,
    Question,
    Error,
}

impl MailboxMessageKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Progress => "progress",
            Self::Reply => "reply",
            Self::Question => "question",
            Self::Error => "error",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw {
            "progress" => Self::Progress,
            "question" => Self::Question,
            "error" => Self::Error,
            _ => Self::Reply,
        }
    }
}

/// `mailbox.register` arguments (outside MCP clients only).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailboxRegisterArgs {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub session_hint: Option<String>,
    #[serde(default)]
    pub ttl_sec: Option<u64>,
}

/// `mailbox.register` result. Custom `Debug` ALWAYS redacts `mailbox_token`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxRegisterResult {
    pub peer_id: String,
    pub mailbox_token: String,
    pub expires_at_ms: i64,
}

impl fmt::Debug for MailboxRegisterResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MailboxRegisterResult")
            .field("peer_id", &self.peer_id)
            .field("mailbox_token", &"[REDACTED]")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

/// `mailbox.send` arguments (GOAT threads only — hard-blocked for outside clients).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailboxSendArgs {
    pub peer_id: String,
    pub text: String,
    #[serde(default)]
    pub kind: Option<MailboxMessageKind>,
    #[serde(default)]
    pub in_reply_to_input_id: Option<String>,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

/// `mailbox.send` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxSendResult {
    pub peer_id: String,
    pub seq: u64,
    pub delivered_at_ms: i64,
    pub deduplicated: bool,
}

/// `mailbox.read` arguments (outside MCP clients only; requires matching `token_id` + `mailboxToken`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailboxReadArgs {
    pub peer_id: String,
    pub mailbox_token: String,
    #[serde(default)]
    pub after_seq: Option<u64>,
    #[serde(default)]
    pub limit: Option<u32>,
}

impl fmt::Debug for MailboxReadArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MailboxReadArgs")
            .field("peer_id", &self.peer_id)
            .field("mailbox_token", &"[REDACTED]")
            .field("after_seq", &self.after_seq)
            .field("limit", &self.limit)
            .finish()
    }
}

/// `mailbox.wait` arguments (outside MCP clients only; max 1 concurrent waiter per `peerId`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailboxWaitArgs {
    pub peer_id: String,
    pub mailbox_token: String,
    #[serde(default)]
    pub after_seq: Option<u64>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub limit: Option<u32>,
}

impl fmt::Debug for MailboxWaitArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MailboxWaitArgs")
            .field("peer_id", &self.peer_id)
            .field("mailbox_token", &"[REDACTED]")
            .field("after_seq", &self.after_seq)
            .field("timeout_ms", &self.timeout_ms)
            .field("limit", &self.limit)
            .finish()
    }
}

/// `mailbox.close` arguments (outside MCP clients only; requires matching `token_id` + `mailboxToken`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailboxCloseArgs {
    pub peer_id: String,
    pub mailbox_token: String,
}

impl fmt::Debug for MailboxCloseArgs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MailboxCloseArgs")
            .field("peer_id", &self.peer_id)
            .field("mailbox_token", &"[REDACTED]")
            .finish()
    }
}

/// One queued message delivered to an external MCP session mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxMessage {
    pub seq: u64,
    pub from_thread_id: String,
    pub from_host: String,
    pub kind: MailboxMessageKind,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to_input_id: Option<String>,
    pub created_at_ms: i64,
}

/// `mailbox.read` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxReadResult {
    pub peer_id: String,
    pub messages: Vec<MailboxMessage>,
    pub next_after_seq: u64,
    pub oldest_retained_seq: u64,
    pub missed: bool,
    pub has_more: bool,
}

/// `mailbox.wait` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxWaitResult {
    pub status: String,
    pub peer_id: String,
    pub messages: Vec<MailboxMessage>,
    pub next_after_seq: u64,
    pub oldest_retained_seq: u64,
    pub missed: bool,
    pub has_more: bool,
}

/// `mailbox.close` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxCloseResult {
    pub peer_id: String,
    pub closed: bool,
}
