//! Fenced OpenCodex Child sync (P1-03.1, GOAT 1 #3004).
//!
//! An OpenCodex link Child that applies a sync restarts its client runtime, and that ends every turn relayed for it
//! (lidge-jun/opencodex `src/cli/sync-command.ts`, `restartRuntimeAfterApply`). So the Home never runs `ocx sync` on a
//! Child itself. It asks that machine's GOAT host over Pen (mesh RPC `opencodex_child_sync`). The Child closes
//! admission of new work, checks that none runs, and runs `ocx sync --json --expect-link <linkId>`. It keeps admission
//! closed until OpenCodex is done. The link id comes from the Home's own `ocx link status --json`, so a Child linked
//! elsewhere refuses and changes nothing. A machine reached only over SSH cannot be fenced and is deferred.

use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    OpenCodexChildSyncOutcome, OpenCodexHostSyncDeferral, OpenCodexHostSyncFailure,
    OpenCodexHostSyncUnknown, OpenCodexLinkMismatchReason, OpenCodexLinkMismatchReasonKnown,
    OpenCodexRole, OpenCodexSyncDeferralKnown, OpenCodexSyncUnknownCause,
    OpenCodexSyncUnknownCauseKnown,
};

use super::fleet_updater::FleetTarget;

/// The first OpenCodex with `ocx sync --expect-link` (OpenCodex #7694).
pub const EXPECT_LINK_FLOOR: [u64; 3] = [2, 93, 0];
/// How long the Child waits for `ocx sync` (OpenCodex's own Child process timeout is five minutes).
pub const CHILD_SYNC_DEADLINE: Duration = Duration::from_secs(300);
/// The longest a Child keeps new work out for one sync; past it admission reopens even while `ocx` still runs.
pub const HOLD_CEILING: Duration = Duration::from_secs(15 * 60);
/// What the Home adds to [CHILD_SYNC_DEADLINE] for the dial and the answer.
pub const RPC_MARGIN: Duration = Duration::from_secs(30);
/// Most characters of a Child's failure the Home keeps.
pub const MAX_ERROR_CHARS: usize = 2048;
/// The exit code of a refused `--expect-link` (opencodex `src/cli/sync-expectation.ts`).
pub const EXPECT_LINK_MISMATCH_EXIT: i32 = 5;

/// The OpenCodex contract of a Home whose `ocx sync` also syncs its connected Children (opencodex
/// `src/cli/sync-fanout.ts`); GOAT 1 `ocxContracts.ts` `syncHomeFanout`.
pub const SYNC_HOME_FANOUT: &str = "sync.home-fanout/1";
/// `ocx capabilities` exits so when it does not know the command: an OpenCodex older than contracts, which has no
/// fan-out either (GOAT 1 `ocxContracts.ts` probeContracts).
pub const UNKNOWN_COMMAND_EXIT: i32 = 64;

/// The Home's own sync script, from its `ocx capabilities --contracts --json` (exit code and output). A Home that fans
/// out (any that answers contracts) syncs itself alone (`--local-only`) and never falls back to a plain sync,
/// which would fan out; one older than contracts cannot fan out and keeps the old `--json`, else plain, sync. An
/// unreadable answer syncs nothing.
pub fn home_sync_script(
    path: &str,
    command: &str,
    code: Option<i32>,
    contracts: &str,
) -> Result<String, String> {
    match code {
        Some(UNKNOWN_COMMAND_EXIT) => Ok(format!(
            "{path}{command} sync --json </dev/null 2>/dev/null || exec {command} sync </dev/null\n"
        )),
        Some(0) => {
            let value: serde_json::Value =
                serde_json::from_str(contracts.trim()).map_err(|_| {
                    "its capabilities answer is not JSON; nothing was synced".to_owned()
                })?;
            let list = value
                .get("contracts")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| {
                    "its capabilities answer names no contracts; nothing was synced".to_owned()
                })?;
            // Every ocx that answers --contracts knows --local-only (OpenCodex added both, with the fan-out and
            // [SYNC_HOME_FANOUT], in one change): use it whatever the contracts say, so a renamed contract never
            // falls back to a sync that fans out.
            let _ = list;
            Ok(format!(
                "{path}exec {command} sync --local-only --json </dev/null\n"
            ))
        }
        _ => Err("could not read its capabilities; nothing was synced".to_owned()),
    }
}

/// An OpenCodex link id: `lnk_` and 16 lower-case hex digits.
#[must_use]
pub fn valid_link_id(id: &str) -> bool {
    id.len() == 20
        && id.starts_with("lnk_")
        && id[4..]
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether an `ocx --version` text is at least [EXPECT_LINK_FLOOR]. An unreadable version is not: GOAT never risks
/// an OpenCodex that would ignore the flag and sync unbound.
#[must_use]
pub fn supports_expect_link(version_text: &str) -> bool {
    let Some(token) = version_text.split_whitespace().find_map(|t| {
        let t = t.trim_matches([',', ';', '(', ')']);
        let t = t.strip_prefix('v').unwrap_or(t);
        t.starts_with(|c: char| c.is_ascii_digit()).then_some(t)
    }) else {
        return false;
    };
    let mut parts = token
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.parse::<u64>().ok());
    let mut version = [0u64; 3];
    for slot in &mut version {
        match parts.next() {
            Some(Some(n)) => *slot = n,
            Some(None) => return false,
            None => {}
        }
    }
    // A prerelease of the floor (2.93.0-beta.1) may predate the flag, and OpenCodex ignores flags it does not know.
    let prerelease = token
        .split_once('+')
        .map_or(token, |(v, _)| v)
        .contains('-');
    version > EXPECT_LINK_FLOOR || (version == EXPECT_LINK_FLOOR && !prerelease)
}

/// The reason of a refused `--expect-link`: the last stderr line `{"phase":"child_link_mismatch","reason":R}`.
/// A reason this build does not know is `other`; None when the line is missing.
#[must_use]
pub fn mismatch_reason(stderr: &str) -> Option<OpenCodexLinkMismatchReason> {
    let line = stderr.lines().rev().find(|l| !l.trim().is_empty())?;
    let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    if value.get("phase").and_then(serde_json::Value::as_str) != Some("child_link_mismatch") {
        return None;
    }
    let reason = value.get("reason").and_then(serde_json::Value::as_str)?;
    let known: OpenCodexLinkMismatchReason =
        serde_json::from_value(serde_json::Value::String(reason.to_owned())).ok()?;
    Some(if known.is_known() {
        known
    } else {
        OpenCodexLinkMismatchReasonKnown::Other.into()
    })
}

fn token_shaped(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

/// A Child's answer as the Home keeps it: a value a newer Child added stays only when it is a short token, and a
/// failure text is cut to [MAX_ERROR_CHARS] (review r1: nothing unbounded from a peer reaches a client).
#[must_use]
pub fn bounded(outcome: OpenCodexChildSyncOutcome) -> OpenCodexChildSyncOutcome {
    match outcome {
        OpenCodexChildSyncOutcome::LinkMismatch { reason } if !token_shaped(reason.as_str()) => {
            OpenCodexChildSyncOutcome::LinkMismatch {
                reason: OpenCodexLinkMismatchReasonKnown::Other.into(),
            }
        }
        OpenCodexChildSyncOutcome::Deferred {
            reason,
            busy_threads,
        } if !token_shaped(reason.as_str()) => OpenCodexChildSyncOutcome::Deferred {
            reason: OpenCodexSyncDeferralKnown::ActivityUnknown.into(),
            busy_threads,
        },
        OpenCodexChildSyncOutcome::Unknown { cause } if !token_shaped(cause.as_str()) => {
            OpenCodexChildSyncOutcome::Unknown {
                cause: OpenCodexSyncUnknownCauseKnown::StreamLost.into(),
            }
        }
        OpenCodexChildSyncOutcome::Failed { error } => OpenCodexChildSyncOutcome::Failed {
            error: one_line(&error),
        },
        other => other,
    }
}

/// One redacted line of at most [MAX_ERROR_CHARS] characters.
#[must_use]
pub fn one_line(text: &str) -> String {
    let text = goat2_secret_redaction::redact_text(text);
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > MAX_ERROR_CHARS {
        let mut cut: String = line.chars().take(MAX_ERROR_CHARS).collect();
        cut.push('…');
        cut
    } else if line.is_empty() {
        "the sync failed without saying why".to_owned()
    } else {
        line
    }
}

/// The Home's link to `target` in its `ocx link status --json`: the one link whose alias (or one of its routes) is a
/// name of the target. None when there is no such link or more than one.
pub fn link_for(status_json: &str, target: &FleetTarget) -> Result<Option<String>, String> {
    let value: serde_json::Value = serde_json::from_str(status_json.trim())
        .map_err(|_| "the Home's ocx link status is not JSON".to_owned())?;
    let links = value
        .get("links")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "the Home's ocx link status lists no links".to_owned())?;
    let names: Vec<String> = std::iter::once(&target.host)
        .chain(&target.aliases)
        .map(|n| n.trim().to_ascii_lowercase())
        .filter(|n| !n.is_empty())
        .collect();
    let mut found: Vec<&str> = Vec::new();
    for link in links {
        let Some(id) = link.get("id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let routes = link
            .get("routes")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str);
        let matches = link
            .get("alias")
            .and_then(serde_json::Value::as_str)
            .into_iter()
            .chain(routes)
            .any(|alias| names.contains(&alias.trim().to_ascii_lowercase()));
        if matches && valid_link_id(id) && !found.contains(&id) {
            found.push(id);
        }
    }
    Ok(match found.as_slice() {
        [one] => Some((*one).to_owned()),
        _ => None,
    })
}

/// What the Home got back when it asked a Child to sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildSyncAnswer {
    /// The Child's own answer.
    Answered(OpenCodexChildSyncOutcome),
    /// The machine is not a Pen member with a GOAT host: nothing can hold its work.
    NotMember,
    /// The Child's GOAT host does not serve the fenced sync.
    TooOld,
    /// The Child could not be reached; nothing was sent.
    Unreachable(String),
    /// The request was sent and no readable answer came back.
    Lost(OpenCodexSyncUnknownCause),
}

/// Asks a Child's GOAT host over Pen for a fenced sync (implemented by the host; tests fake it).
#[async_trait]
pub trait ChildSyncer: Send + Sync + 'static {
    async fn child_sync(
        &self,
        child: &FleetTarget,
        link_id: &str,
        deadline: Duration,
    ) -> ChildSyncAnswer;
}

/// One Child's result in `opencodex_sync`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildResult {
    Synced { host: String, models_loaded: u32 },
    Deferred(OpenCodexHostSyncDeferral),
    Failed(OpenCodexHostSyncFailure),
    Unknown(OpenCodexHostSyncUnknown),
}

fn deferred(
    host: &str,
    reason: OpenCodexSyncDeferralKnown,
    busy_threads: Option<u32>,
) -> ChildResult {
    ChildResult::Deferred(OpenCodexHostSyncDeferral {
        host: host.to_owned(),
        reason: reason.into(),
        busy_threads,
    })
}

fn failed(
    host: &str,
    error: String,
    link_mismatch: Option<OpenCodexLinkMismatchReason>,
) -> ChildResult {
    ChildResult::Failed(OpenCodexHostSyncFailure {
        host: host.to_owned(),
        role: Some(OpenCodexRole::Child),
        error,
        link_mismatch,
    })
}

/// One Child, from its link to its result. `links` is the Home's `ocx link status --json`, or why it could not be
/// read; `syncer` is None when this host cannot reach Children over Pen.
pub async fn sync_child(
    child: &FleetTarget,
    links: &Result<String, String>,
    syncer: Option<&dyn ChildSyncer>,
) -> ChildResult {
    let host = child.host.as_str();
    let Some(syncer) = syncer else {
        return deferred(host, OpenCodexSyncDeferralKnown::NotFenced, None);
    };
    let link_id = match links
        .as_deref()
        .map_err(String::clone)
        .and_then(|status| link_for(status, child))
    {
        Ok(Some(id)) => id,
        Ok(None) => return deferred(host, OpenCodexSyncDeferralKnown::NoLink, None),
        Err(err) => {
            return failed(
                host,
                format!("could not read the Home's OpenCodex links: {err}"),
                None,
            );
        }
    };
    let answer = match tokio::time::timeout(
        CHILD_SYNC_DEADLINE + RPC_MARGIN,
        syncer.child_sync(child, &link_id, CHILD_SYNC_DEADLINE),
    )
    .await
    {
        Ok(answer) => answer,
        Err(_) => ChildSyncAnswer::Lost(OpenCodexSyncUnknownCauseKnown::TimedOut.into()),
    };
    match answer {
        ChildSyncAnswer::NotMember => deferred(host, OpenCodexSyncDeferralKnown::NotFenced, None),
        ChildSyncAnswer::TooOld => deferred(host, OpenCodexSyncDeferralKnown::ChildTooOld, None),
        ChildSyncAnswer::Unreachable(why) => {
            failed(host, one_line(&format!("could not reach it: {why}")), None)
        }
        ChildSyncAnswer::Lost(cause) => ChildResult::Unknown(OpenCodexHostSyncUnknown {
            host: host.to_owned(),
            cause,
        }),
        ChildSyncAnswer::Answered(outcome) => match bounded(outcome) {
            OpenCodexChildSyncOutcome::Synced { models_loaded } => ChildResult::Synced {
                host: host.to_owned(),
                models_loaded,
            },
            OpenCodexChildSyncOutcome::Deferred {
                reason,
                busy_threads,
            } => ChildResult::Deferred(OpenCodexHostSyncDeferral {
                host: host.to_owned(),
                reason,
                busy_threads,
            }),
            OpenCodexChildSyncOutcome::LinkMismatch { reason } => failed(
                host,
                format!(
                    "it is not on this Home's link any more ({}); nothing was changed there",
                    reason.as_str()
                ),
                Some(reason),
            ),
            OpenCodexChildSyncOutcome::Unknown { cause } => {
                ChildResult::Unknown(OpenCodexHostSyncUnknown {
                    host: host.to_owned(),
                    cause,
                })
            }
            OpenCodexChildSyncOutcome::Failed { error } => failed(host, error, None),
        },
    }
}

/// The Child side: how a finished `ocx sync --json --expect-link` reads.
#[must_use]
pub fn classify(
    code: Option<i32>,
    stdout: &str,
    stderr: &str,
    failure: impl FnOnce() -> String,
) -> OpenCodexChildSyncOutcome {
    if code == Some(0) {
        return OpenCodexChildSyncOutcome::Synced {
            models_loaded: super::fleet_updater::parse_opencodex_sync_models_count(stdout),
        };
    }
    if code == Some(EXPECT_LINK_MISMATCH_EXIT)
        && let Some(reason) = mismatch_reason(stderr)
    {
        return OpenCodexChildSyncOutcome::LinkMismatch { reason };
    }
    OpenCodexChildSyncOutcome::Failed {
        error: one_line(&format!("ocx sync {}", failure())),
    }
}

#[cfg(test)]
#[path = "opencodex_child_sync_tests.rs"]
mod tests;
