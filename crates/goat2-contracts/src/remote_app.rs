//! Remote desktop app automation over Pen 2 (`screen.app({ host })`): one typed command an agent's
//! screen cell on one machine sends to another machine's desktop engine, and its typed outcome.
//!
//! The owning machine decides: it serves the command only for an owner-trusted full peer, while its
//! person has computer use on, and within its `remoteLiveAccess.desktop` mode (`off` refuses
//! everything, `view` refuses every call that can change the desktop, `control` allows both). No
//! secret value ever crosses the wire (INV-4): a command that names a secret, a secret reference or a
//! credential fill is refused on both machines before anything is sent or run.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{LiveAccessMode, ThreadId};

/// Mesh hello capability: this host serves [RemoteAppCommand] on `/mesh/rpc` and enforces its policy.
pub const REMOTE_APP_CAPABILITY: &str = "remote_app/1";

/// The longest a remote app call may run on the owning machine, whatever the caller asks.
pub const REMOTE_APP_MAX_TIMEOUT_MS: u64 = 120_000;

/// The window a bound remote app target refers to, as the owning machine's engine bound it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteAppBinding {
    pub pid: i64,
    pub window_id: u64,
}

/// One desktop app method for the owning machine's engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteAppCommand {
    /// The asking thread on the calling machine (logs and the engine's thread label; grants nothing).
    pub caller_thread_id: ThreadId,
    pub run_id: String,
    pub turn_id: String,
    /// The app method's wire name (`list_apps`, `bind_app`, `click`, ...).
    pub method: String,
    /// The cell's argument object without `host` or `targetRef`.
    #[serde(default)]
    pub args: Value,
    /// The bound window on the owning machine; absent for targetless methods.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<RemoteAppBinding>,
    /// The caller's targetRef label for this call (the engine may copy it into observations).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_ref: Option<Value>,
    pub tree_bytes: u32,
    pub return_bytes: u32,
    pub image_bytes: u32,
    /// Capped at [REMOTE_APP_MAX_TIMEOUT_MS] by the owning machine.
    pub timeout_ms: u64,
}

/// Whether an input could have reached the app (the engine's effect).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAppEffect {
    NotSent,
    Started,
    Unknown,
}

/// A screenshot taken by the call, beside its value.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteAppImage {
    pub image_ref: String,
    pub mime_type: String,
    /// Standard base64 of the image bytes.
    pub data: String,
}

impl std::fmt::Debug for RemoteAppImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteAppImage")
            .field("image_ref", &self.image_ref)
            .field("mime_type", &self.mime_type)
            .field("data", &format_args!("<{} base64 chars>", self.data.len()))
            .finish()
    }
}

/// The engine's answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteAppReply {
    pub value: Value,
    pub effect: RemoteAppEffect,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<RemoteAppImage>,
}

/// A refusal by the owning machine's policy or its engine. Codes are lowercase snake_case tokens;
/// the calling machine maps them to its own fixed texts and never shows runtime text from the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteAppRefusal {
    pub code: String,
    pub effect: RemoteAppEffect,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
}

impl RemoteAppRefusal {
    /// A policy refusal: nothing was sent to any app.
    pub fn not_sent(code: &str) -> Self {
        Self {
            code: code.to_owned(),
            effect: RemoteAppEffect::NotSent,
            raw_code: None,
            retry_after_ms: None,
        }
    }
}

/// The answer to one [RemoteAppCommand].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum RemoteAppOutcome {
    Reply(RemoteAppReply),
    Refused(RemoteAppRefusal),
}

/// Refusal codes of the remote app policy (both machines use the same tokens).
pub mod remote_app_codes {
    /// The command names a secret, a secret reference or a credential fill (INV-4).
    pub const SECRET_REFUSED: &str = "remote_secret_refused";
    /// The asking machine is not an owner-trusted full peer of the owning machine.
    pub const NOT_ALLOWED: &str = "remote_app_not_allowed";
    /// The owning machine's person turned computer use off.
    pub const COMPUTER_USE_DISABLED: &str = "computer_use_disabled";
    /// The owning machine has no desktop engine.
    pub const UNAVAILABLE: &str = "remote_app_unavailable";
    /// A command the owning machine does not take (unknown method, nested `host`, bad shape).
    pub const INVALID: &str = "remote_app_invalid";
}

/// The live access mode a remote app call needs: `control` for a call that can change the desktop,
/// `view` for a read (list, bind, observe, screenshot, wait).
pub fn remote_app_need(mutating: bool) -> LiveAccessMode {
    if mutating {
        LiveAccessMode::Control
    } else {
        LiveAccessMode::View
    }
}

/// Parts of an object key (lowercase, `_`/`-` removed) that name a secret or a credential fill
/// anywhere in the key (`secretValue`, `apiKey`, `fillLogin`, `password2`).
const SECRET_KEY_PARTS: &[&str] = &[
    "secret",
    "password",
    "passwd",
    "passphrase",
    "passcode",
    "credential",
    "apikey",
    "accesstoken",
    "authtoken",
    "onetimecode",
    "vaultref",
    "filllogin",
    "fillcard",
];

/// Whole object keys (folded the same way) that name a secret but are too short to match as parts.
const SECRET_KEYS: &[&str] = &["otp", "pin", "token", "cvv", "cvc"];

/// Text that is a secret handle wherever it appears: a host secret ref (`secret-ref:<hex>`) or a
/// password manager reference (`op://`).
const SECRET_VALUE_MARKERS: &[&str] = &["secret-ref:", "op://"];

/// Whether `value` names a secret anywhere: a secret-like key, or text holding a secret handle.
/// Remote app commands that do are refused unsent on both machines (INV-4).
pub fn remote_app_carries_secret(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, inner)| {
            let folded: String = key
                .chars()
                .filter(|c| *c != '_' && *c != '-')
                .flat_map(char::to_lowercase)
                .collect();
            SECRET_KEYS.contains(&folded.as_str())
                || SECRET_KEY_PARTS.iter().any(|part| folded.contains(part))
                || remote_app_carries_secret(inner)
        }),
        Value::Array(items) => items.iter().any(remote_app_carries_secret),
        Value::String(text) => {
            let lower = text.to_ascii_lowercase();
            SECRET_VALUE_MARKERS
                .iter()
                .any(|marker| lower.contains(marker))
        }
        _ => false,
    }
}

/// Prefix of the owner-side identity of a remote app caller ([remote_app_owner_ids]).
pub const REMOTE_APP_THREAD_PREFIX: &str = "remote_app:";

/// Whether `thread` is the owner-side identity of a remote app caller: admitted by the owner under
/// its `remoteLiveAccess.desktop`, never a conversation of this machine.
pub fn is_remote_app_thread(thread: &ThreadId) -> bool {
    thread.as_str().starts_with(REMOTE_APP_THREAD_PREFIX)
}

/// The owning machine's own thread and run ids for a remote caller. The caller's ids are only
/// asserted by the peer, so the owner never uses them as its identity: these are namespaced by the
/// Pen-proved peer node and can never equal a thread or run of the owner (whose ids never hold `:`).
pub fn remote_app_owner_ids(
    peer_node: &str,
    caller_thread: &str,
    caller_run: &str,
) -> (String, String) {
    fn token(raw: &str) -> String {
        let kept: String = raw
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .take(64)
            .collect();
        if kept.is_empty() {
            "unknown".to_owned()
        } else {
            kept
        }
    }
    let node = token(peer_node);
    (
        format!("{REMOTE_APP_THREAD_PREFIX}{node}:{}", token(caller_thread)),
        format!("{REMOTE_APP_THREAD_PREFIX}{node}:{}", token(caller_run)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn view_reads_and_control_writes() {
        assert_eq!(remote_app_need(false), LiveAccessMode::View);
        assert_eq!(remote_app_need(true), LiveAccessMode::Control);
    }

    #[test]
    fn secret_keys_and_references_are_found_at_any_depth() {
        for bad in [
            json!({"secretRef": "x"}),
            json!({"secret_ref": "x"}),
            json!({"text": "hi", "nested": {"Password": "p"}}),
            json!({"steps": [{"fill-secret": true}]}),
            json!({"text": "op://vault/item/field"}),
            json!({"oneTimeCode": "123456"}),
            json!({"text": "secret-ref:0123456789abcdef0123456789abcdef"}),
            json!({"value": "paste op://vault/item here"}),
            json!({"apiKey": "k"}),
            json!({"secret_value": "v"}),
            json!({"fillLogin": true}),
            json!({"token": "t"}),
        ] {
            assert!(remote_app_carries_secret(&bad), "{bad}");
        }
        for ok in [
            json!({}),
            json!({"name": "TextEdit", "bundle_id": "com.apple.TextEdit"}),
            json!({"text": "hello", "replace": true}),
            json!({"query": {"role": "button", "name": "Secret Santa"}}),
        ] {
            assert!(!remote_app_carries_secret(&ok), "{ok}");
        }
    }

    #[test]
    fn owner_ids_are_namespaced_by_the_peer_and_never_a_local_id() {
        let (thread, run) = remote_app_owner_ids("node-a", "thr_123", "run:../x");
        assert_eq!(thread, "remote_app:node-a:thr_123");
        assert_eq!(run, "remote_app:node-a:runx");
        let (spoof, _) = remote_app_owner_ids("node-b", "thr_123", "r");
        assert_ne!(
            thread, spoof,
            "another peer naming the same thread gets another identity"
        );
        assert_eq!(
            remote_app_owner_ids("", "", "").0,
            "remote_app:unknown:unknown"
        );
    }

    #[test]
    fn outcome_round_trips_and_refuses_unknown_fields() {
        let reply = RemoteAppOutcome::Reply(RemoteAppReply {
            value: json!({"ok": true}),
            effect: RemoteAppEffect::Started,
            image: None,
        });
        let text = serde_json::to_value(&reply).unwrap();
        assert_eq!(
            text,
            json!({"reply": {"value": {"ok": true}, "effect": "started"}})
        );
        assert_eq!(
            serde_json::from_value::<RemoteAppOutcome>(text).unwrap(),
            reply
        );
        let refused = serde_json::to_value(RemoteAppOutcome::Refused(RemoteAppRefusal::not_sent(
            "live_access_off",
        )))
        .unwrap();
        assert_eq!(
            refused,
            json!({"refused": {"code": "live_access_off", "effect": "not_sent"}})
        );
        assert!(
            serde_json::from_value::<RemoteAppCommand>(json!({
                "callerThreadId": "t", "runId": "r", "turnId": "u", "method": "click",
                "treeBytes": 1, "returnBytes": 1, "imageBytes": 1, "timeoutMs": 1, "secret": "s"
            }))
            .is_err()
        );
    }
}
