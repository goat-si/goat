//! The one `WaitFor` / `WaitGone` loop, shared by [`crate::Goat2PhoneAdapter`] (sidecar and in-process
//! devices) and the in-process [`crate::CommandEngine`].
//!
//! A wait only observes: it never sends input, so every outcome it reports is
//! [`ActionEffect::NotSent`] or a confirmed observation. Rules:
//! - Each poll is bounded by the wait's own deadline, so a hung observation cannot outlive it.
//! - The privacy curtain is read before and after every observation; the observation is used only
//!   when both snapshots are inactive with equal epochs ([`CurtainSnapshot`]). Otherwise the wait
//!   stops with `privacy_curtain_active` and the observation is discarded.
//! - `WaitFor` confirms on any observation that positively shows the text. `WaitGone` confirms only
//!   on a complete observation (an elements array that was not malformed and is not empty, and an
//!   explicit `false` for `locked`, `secureScreenDetected` and `privacyCurtainActive`) without it.
//! - Values of `isSecure` elements never match.

use std::future::Future;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;
use unicode_normalization::UnicodeNormalization;

use crate::guards::CurtainSnapshot;
use crate::protocol::{ActionEffect, CommandReceipt, CommandVerdict, SnapshotId};

/// Pause between two observations of one wait.
pub(crate) const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Longest wait one command may ask for.
pub(crate) const MAX_WAIT_TIMEOUT_MS: u64 = 60_000;
/// Longest text a wait may look for, in characters.
pub(crate) const MAX_WAIT_TEXT_CHARS: usize = 256;

/// Whether the wait ends when the text shows up or when it is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitMode {
    Appear,
    Gone,
}

/// Polls `observe` until `needle` appears (`WaitMode::Appear`) or is gone (`WaitMode::Gone`), or
/// `timeout_ms` passes. `curtain` reads the device's privacy curtain atomically with its epoch.
pub(crate) async fn wait_for_text<O, OF, C>(
    method: &'static str,
    needle: &str,
    mode: WaitMode,
    timeout_ms: u64,
    mut observe: O,
    curtain: C,
) -> CommandReceipt
where
    O: FnMut() -> OF,
    OF: Future<Output = CommandReceipt>,
    C: Fn() -> CurtainSnapshot,
{
    let needle = needle.trim();
    if needle.is_empty() || needle.chars().count() > MAX_WAIT_TEXT_CHARS {
        return refused(
            "invalid_argument",
            json!({ "method": method, "reason": "wait text must be 1..=256 characters" }),
        );
    }
    if timeout_ms == 0 || timeout_ms > MAX_WAIT_TIMEOUT_MS {
        return refused(
            "invalid_argument",
            json!({ "method": method, "reason": "timeoutMs must be 1..=60000" }),
        );
    }
    let wanted = fold(needle);
    let started = Instant::now();
    let deadline = started + Duration::from_millis(timeout_ms);
    let mut polls: u64 = 0;
    // Whether the last poll left the screen state unknown (no complete observation).
    let mut inconclusive: bool;
    loop {
        let before = curtain();
        if before.active {
            return curtain_refusal(method);
        }
        let Ok(receipt) = tokio::time::timeout_at(deadline, observe()).await else {
            // The observation did not finish before the deadline; nothing is known about it.
            inconclusive = true;
            break;
        };
        let after = curtain();
        if after.active || after != before {
            return curtain_refusal(method);
        }
        polls += 1;
        match receipt.verdict {
            CommandVerdict::Confirmed => {
                if receipt
                    .detail
                    .get("privacyCurtainActive")
                    .and_then(Value::as_bool)
                    == Some(true)
                {
                    return curtain_refusal(method);
                }
                let complete = observation_complete(&receipt.detail);
                let hit = find_text(&receipt.detail, &wanted);
                let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                match (mode, hit) {
                    (WaitMode::Appear, Some(ref_id)) => {
                        let mut detail = json!({
                            "method": method,
                            "matched": true,
                            "elapsedMs": elapsed_ms,
                            "polls": polls,
                        });
                        if let Some(ref_id) = ref_id {
                            detail["refId"] = json!(ref_id);
                        }
                        if let Some(snapshot) = &receipt.snapshot_id {
                            detail["snapshotId"] = json!(snapshot.as_str());
                        }
                        return confirmed(receipt.snapshot_id, detail);
                    }
                    (WaitMode::Gone, None) if complete => {
                        let mut detail = json!({
                            "method": method,
                            "gone": true,
                            "elapsedMs": elapsed_ms,
                            "polls": polls,
                        });
                        if let Some(snapshot) = &receipt.snapshot_id {
                            detail["snapshotId"] = json!(snapshot.as_str());
                        }
                        return confirmed(receipt.snapshot_id, detail);
                    }
                    _ => inconclusive = !complete,
                }
            }
            // An observation the device refused (device gone, paused, curtained) will not change by
            // waiting: report it as is. It sent nothing.
            CommandVerdict::Refused => {
                let mut out = receipt;
                out.effect = ActionEffect::NotSent;
                out.nothing_sent = true;
                out.detail = json!({
                    "method": method,
                    "observeCode": out.error_code.clone(),
                    "polls": polls,
                });
                return out;
            }
            CommandVerdict::Unverifiable => inconclusive = true,
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        tokio::time::sleep_until((now + WAIT_POLL_INTERVAL).min(deadline)).await;
        if Instant::now() >= deadline {
            break;
        }
    }
    let code = if inconclusive && mode == WaitMode::Gone {
        "wait_inconclusive"
    } else {
        "wait_timeout"
    };
    refused(
        code,
        json!({ "method": method, "timeoutMs": timeout_ms, "polls": polls }),
    )
}

/// True when the observation can prove absence: a real, non-empty elements array and an explicit
/// `false` for every flag that hides part of the screen. Every element must be an object with a
/// string `label` or `text`, and each searched field it carries (`label`, `text`, `value`) must be a
/// string or null; anything else (a null element, a bare value, no text field, a number where text
/// belongs) leaves part of the screen unread, so the observation cannot prove anything is gone.
pub(crate) fn observation_complete(detail: &Value) -> bool {
    let flag_false = |key: &str| detail.get(key).and_then(Value::as_bool) == Some(false);
    detail.get("elementsMalformed").and_then(Value::as_bool) != Some(true)
        && detail
            .get("elements")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty() && items.iter().all(element_readable))
        && flag_false("locked")
        && flag_false("secureScreenDetected")
        && flag_false("privacyCurtainActive")
}

fn element_readable(item: &Value) -> bool {
    item.as_object().is_some_and(|fields| {
        let field_ok = |key: &str| fields.get(key).is_none_or(|v| v.is_string() || v.is_null());
        field_ok("label")
            && field_ok("text")
            && field_ok("value")
            && ["label", "text"]
                .iter()
                .any(|key| fields.get(*key).is_some_and(Value::is_string))
    })
}

/// Canonical (NFC) and lowercased, so composed and decomposed spellings of the same text (Korean
/// Hangul syllables and jamo, accented Latin) compare equal.
fn fold(text: &str) -> String {
    text.nfc().collect::<String>().to_lowercase()
}

/// Finds the first element whose label or (non-secure) value contains `wanted` (already
/// folded). Returns its `@eN` ref when the element carries one.
fn find_text(detail: &Value, wanted: &str) -> Option<Option<String>> {
    let items = detail.get("elements")?.as_array()?;
    for item in items {
        let secure = item
            .get("isSecure")
            .or_else(|| item.get("is_secure"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut texts = vec![item.get("label"), item.get("text")];
        if !secure {
            texts.push(item.get("value"));
        }
        let hit = texts
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|text| fold(text).contains(wanted));
        if hit {
            let ref_id = item
                .get("elementRef")
                .and_then(|r| r.get("refId"))
                .or_else(|| item.get("refId"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            return Some(ref_id);
        }
    }
    None
}

fn confirmed(snapshot_id: Option<SnapshotId>, detail: Value) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Confirmed,
        effect: ActionEffect::Done,
        snapshot_id,
        error_code: None,
        nothing_sent: false,
        detail,
    }
}

fn refused(code: &str, detail: Value) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some(code.to_owned()),
        nothing_sent: true,
        detail,
    }
}

fn curtain_refusal(method: &'static str) -> CommandReceipt {
    refused(
        "privacy_curtain_active",
        json!({ "method": method, "reason": "privacy curtain active or changed during the wait" }),
    )
}
