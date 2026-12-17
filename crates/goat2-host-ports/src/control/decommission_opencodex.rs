//! The OpenCodex part of a machine decommission: before the machine is torn down or leaves the mesh, the hub detaches
//! the machine's OpenCodex Child link over Pen 2 (peer RPC `opencodex_child_link`, #6245) when this hub is the Home
//! that attached it, and revokes the ephemeral links this hub's own OpenCodex Home issued for it and GOAT recorded
//! ([goat2_host_service::service::opencodex_home_links]). Best effort: nothing here stops the decommission.
//!
//! The first attempt freezes its targets before any change (the recorded Home links of the pinned machine, possibly
//! none, and the Child link id the machine reported): every retry of the same decommission acts only on them, so a link
//! issued or attached later is never touched by it. What is kept and answered is non-secret by construction: fixed
//! tokens, validated link ids, instance ids and generations; no peer or process text.

use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::opencodex_child_link::{
    OpenCodexChildLinkRequest, OpenCodexChildLinkState, OpenCodexChildLinkStatus,
    is_open_codex_link_id,
};
use goat2_host_service::service::opencodex_home_links::{
    HomeLinksRead, IssuedHomeLink, LedgerError, is_instance_id,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

/// How long the Child may take, status and detach together (its own `ocx-child detach` deadline is 60 s).
pub const CHILD_BUDGET: Duration = Duration::from_secs(90);
/// How long this hub's own OpenCodex may take: the runtime probe, `ocx link status` and every revoke.
pub const HOME_BUDGET: Duration = Duration::from_secs(60);

/// The refusals the machine's `opencodex_child_link` gives (#6245 `Refusal::reason`, plus the access refusals). A
/// reason outside this list is kept as `other`, so no peer text reaches a record.
pub const CHILD_LINK_REFUSALS: [&str; 21] = [
    "not_allowed",
    "not_pen_member",
    "invalid_request",
    "busy",
    "shutting_down",
    "already_attached",
    "uncertain",
    "not_owner",
    "owner_revoked",
    "link_mismatch",
    "unmanaged_attachment",
    "ocx_child_state_unknown",
    "pen_missing",
    "ocx_child_missing",
    "record_unwritable",
    "opencodex_home_unusable",
    "forward_failed",
    "attach_failed",
    "attach_unverified",
    "detach_failed",
    "detach_residual",
];

/// A refusal reason as it is kept: one of [CHILD_LINK_REFUSALS], else `other`.
#[must_use]
pub fn refusal_token(reason: &str) -> &'static str {
    CHILD_LINK_REFUSALS
        .iter()
        .find(|known| **known == reason)
        .copied()
        .unwrap_or("other")
}

/// What the machine's GOAT host answered one `opencodex_child_link` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildLinkAnswer {
    Status(OpenCodexChildLinkStatus),
    /// It refused; the reason is already a [refusal_token].
    Refused(&'static str),
    /// It does not serve `opencodex.child_link/1`: nothing was sent.
    Outdated,
    /// It was not reached: nothing was sent.
    Unreachable,
    /// The request left and no readable answer came back.
    Unknown,
}

/// One recorded Home link a decommission may revoke.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FrozenHomeLink {
    pub link_id: String,
    pub instance_id: String,
    pub generation: u64,
}

/// The targets of one decommission's OpenCodex cleanup, fixed by its first attempt before any change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Frozen {
    /// The recorded Home links of the machine (empty: none was recorded, or the ledger could not be read).
    pub home_links: Vec<FrozenHomeLink>,
    /// The ledger could not be read when the targets were fixed: no Home link is revoked by this decommission.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ledger_unreadable: bool,
    /// The machine answered a status; then [Self::child_link_id] is the link it reported to this hub (if any).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub child_answered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_link_id: Option<String>,
}

impl Frozen {
    /// The frozen targets kept in a stage's data (`opencodex.frozen`), when they are there and well formed.
    #[must_use]
    pub fn from_stage_data(data: Option<&Value>) -> Option<Self> {
        let frozen = data?.get("opencodex")?.get("frozen")?.clone();
        let frozen: Self = serde_json::from_value(frozen).ok()?;
        let valid = frozen.home_links.iter().all(|l| {
            is_open_codex_link_id(&l.link_id) && is_instance_id(&l.instance_id) && l.generation >= 1
        }) && frozen
            .child_link_id
            .as_deref()
            .is_none_or(is_open_codex_link_id);
        valid.then_some(frozen)
    }
}

/// The cleanup's effects outside pure logic; the hub implements them, tests fake them.
#[async_trait]
pub trait CleanupEffects: Send + Sync {
    /// One `opencodex_child_link` request to the machine over Pen 2.
    async fn child(&self, request: OpenCodexChildLinkRequest) -> ChildLinkAnswer;
    /// The Home links GOAT recorded for the pinned machine (device and Pen node).
    fn recorded_links(&self) -> Result<Vec<IssuedHomeLink>, LedgerError>;
    /// Forgets a recorded link (revoked, or gone from the Home).
    fn forget_recorded(&self, link_id: &str);
    /// Keeps the frozen targets durably (the decommission record) before anything changes; false when it could not.
    fn freeze(&self, frozen: &Frozen) -> bool;
    /// This hub's own `ocx link status --json`.
    async fn home_links(&self) -> HomeLinksRead;
    /// This hub's own `ocx link revoke --link-id <id> --json` (plain): true once it answered that link id.
    async fn home_revoke(&self, link_id: &str) -> bool;
}

/// What happened on the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildOutcome {
    pub outcome: &'static str,
    pub reason: Option<&'static str>,
    pub link_id: Option<String>,
}

impl ChildOutcome {
    fn of(outcome: &'static str) -> Self {
        Self {
            outcome,
            reason: None,
            link_id: None,
        }
    }
}

/// What happened on this hub's OpenCodex Home.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HomeOutcome {
    pub outcome: &'static str,
    pub revoked: Vec<String>,
    pub gone: Vec<String>,
    pub conflict: Vec<String>,
    pub failed: Vec<String>,
}

impl HomeOutcome {
    fn of(outcome: &'static str) -> Self {
        Self {
            outcome,
            ..Self::default()
        }
    }
}

/// One cleanup attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cleanup {
    pub frozen: Option<Frozen>,
    pub child: ChildOutcome,
    pub home: HomeOutcome,
}

impl Cleanup {
    /// The summary kept in the stage's data (`opencodex`): the frozen targets are always carried on, so a retry finds
    /// them whatever the stage's own outcome was.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut child = json!({"outcome": self.child.outcome});
        if let Some(reason) = self.child.reason {
            child["reason"] = json!(reason);
        }
        if let Some(id) = &self.child.link_id {
            child["linkId"] = json!(id);
        }
        let mut value = json!({
            "child": child,
            "home": {
                "outcome": self.home.outcome,
                "revoked": self.home.revoked,
                "gone": self.home.gone,
                "conflict": self.home.conflict,
                "failed": self.home.failed,
            },
        });
        if let Some(frozen) = &self.frozen {
            value["frozen"] = serde_json::to_value(frozen).unwrap_or(Value::Null);
        }
        value
    }
}

/// `data` with the cleanup's summary under `opencodex` (an outcome without data gets an object of its own).
#[must_use]
pub fn with_summary(data: Option<Value>, summary: Value) -> Value {
    match data {
        Some(Value::Object(mut map)) => {
            map.insert("opencodex".to_owned(), summary);
            Value::Object(map)
        }
        None | Some(Value::Null) => json!({"opencodex": summary}),
        Some(other) => json!({"result": other, "opencodex": summary}),
    }
}

/// The Child step's first read.
enum Status {
    NotAttached,
    NotOwner,
    Owned(String),
    OwnedWithoutId,
    Other(ChildOutcome),
}

fn read_status(answer: Option<ChildLinkAnswer>) -> Status {
    match answer {
        None => Status::Other(ChildOutcome::of("timed_out")),
        Some(ChildLinkAnswer::Status(s)) => {
            if s.state == OpenCodexChildLinkState::Detached {
                Status::NotAttached
            } else if !s.owned_by_caller {
                Status::NotOwner
            } else {
                match s.link_id.filter(|id| is_open_codex_link_id(id)) {
                    Some(id) => Status::Owned(id),
                    None => Status::OwnedWithoutId,
                }
            }
        }
        Some(ChildLinkAnswer::Refused(reason)) => Status::Other(ChildOutcome {
            reason: Some(reason),
            ..ChildOutcome::of("refused")
        }),
        Some(ChildLinkAnswer::Outdated) => Status::Other(ChildOutcome::of("outdated")),
        Some(ChildLinkAnswer::Unreachable) => Status::Other(ChildOutcome::of("unreachable")),
        Some(ChildLinkAnswer::Unknown) => Status::Other(ChildOutcome::of("unknown")),
    }
}

fn detach_outcome(link_id: String, answer: Option<ChildLinkAnswer>) -> ChildOutcome {
    let (outcome, reason) = match answer {
        Some(ChildLinkAnswer::Status(s)) if s.state == OpenCodexChildLinkState::Detached => {
            ("detached", None)
        }
        Some(ChildLinkAnswer::Status(_)) => ("failed", Some("not_detached")),
        Some(ChildLinkAnswer::Refused(reason)) => ("failed", Some(reason)),
        Some(ChildLinkAnswer::Outdated) => ("outdated", None),
        Some(ChildLinkAnswer::Unreachable) => ("unreachable", None),
        Some(ChildLinkAnswer::Unknown) => ("unknown", None),
        None => ("timed_out", None),
    };
    ChildOutcome {
        outcome,
        reason,
        link_id: Some(link_id),
    }
}

/// One row of an `ocx link status --json` answer: its link id and, for an ephemeral link, its lease.
struct HomeRow {
    id: String,
    /// The lease's instance id and generation.
    lease: Option<(String, u64)>,
}

/// The link rows of an `ocx link status --json` answer. None when the answer is not a link status.
fn home_rows(json: &str) -> Option<Vec<HomeRow>> {
    let value: Value = serde_json::from_str(json.trim()).ok()?;
    let rows = value.get("links")?.as_array()?;
    Some(
        rows.iter()
            .filter_map(|row| {
                let id = row.get("id")?.as_str()?.to_owned();
                let lease = row.get("lease").and_then(|lease| {
                    Some((
                        lease.get("instanceId")?.as_str()?.to_owned(),
                        lease.get("generation")?.as_u64()?,
                    ))
                });
                Some(HomeRow { id, lease })
            })
            .collect(),
    )
}

/// Runs one cleanup attempt. `previous` is what an earlier attempt of the same decommission froze.
pub async fn run(
    effects: &dyn CleanupEffects,
    previous: Option<Frozen>,
    child_budget: Duration,
    home_budget: Duration,
) -> Cleanup {
    let child_deadline = Instant::now() + child_budget;
    let status = read_status(
        tokio::time::timeout_at(
            child_deadline,
            effects.child(OpenCodexChildLinkRequest::Status {}),
        )
        .await
        .ok(),
    );
    let reported = match &status {
        Status::Owned(id) => Some(id.clone()),
        _ => None,
    };
    let answered = matches!(
        status,
        Status::NotAttached | Status::NotOwner | Status::Owned(_) | Status::OwnedWithoutId
    );
    // Fix the targets before anything changes: once, and the Child's link only from its first answer.
    let mut frozen = match previous {
        Some(frozen) => frozen,
        None => match effects.recorded_links() {
            Ok(links) => Frozen {
                home_links: links
                    .into_iter()
                    .map(|l| FrozenHomeLink {
                        link_id: l.link_id,
                        instance_id: l.instance_id,
                        generation: l.generation,
                    })
                    .collect(),
                ..Frozen::default()
            },
            Err(_) => Frozen {
                ledger_unreadable: true,
                ..Frozen::default()
            },
        },
    };
    let first_answer = answered && !frozen.child_answered;
    if first_answer {
        frozen.child_answered = true;
        frozen.child_link_id.clone_from(&reported);
    }
    if !effects.freeze(&frozen) {
        // Nothing changes when the targets could not be kept: a retry would not know them.
        return Cleanup {
            frozen: None,
            child: ChildOutcome::of("not_run"),
            home: HomeOutcome::of("not_run"),
        };
    }
    let child = match status {
        Status::NotAttached => ChildOutcome::of("not_attached"),
        Status::NotOwner => ChildOutcome::of("not_owner"),
        Status::OwnedWithoutId => ChildOutcome {
            reason: Some("no_link_id"),
            ..ChildOutcome::of("failed")
        },
        Status::Owned(id) if frozen.child_link_id.as_deref() != Some(id.as_str()) => ChildOutcome {
            link_id: Some(id),
            ..ChildOutcome::of("replaced")
        },
        Status::Owned(id) => {
            let answer = tokio::time::timeout_at(
                child_deadline,
                effects.child(OpenCodexChildLinkRequest::Detach {
                    link_id: id.clone(),
                }),
            )
            .await
            .ok();
            detach_outcome(id, answer)
        }
        Status::Other(outcome) => outcome,
    };
    let home = home_step(effects, &frozen, home_budget).await;
    tracing::info!(
        child = child.outcome,
        home = home.outcome,
        revoked = home.revoked.len(),
        "decommission: OpenCodex cleanup"
    );
    Cleanup {
        frozen: Some(frozen),
        child,
        home,
    }
}

async fn home_step(effects: &dyn CleanupEffects, frozen: &Frozen, budget: Duration) -> HomeOutcome {
    if frozen.ledger_unreadable {
        return HomeOutcome::of("ledger_unreadable");
    }
    if frozen.home_links.is_empty() {
        // No link GOAT issued for this machine: nothing on this Home is asked or changed.
        return HomeOutcome::of("none");
    }
    let deadline = Instant::now() + budget;
    let rows = match tokio::time::timeout_at(deadline, effects.home_links()).await {
        Err(_) => return HomeOutcome::of("timed_out"),
        Ok(HomeLinksRead::NoOpenCodex) => return HomeOutcome::of("no_opencodex"),
        Ok(HomeLinksRead::Unreadable) => return HomeOutcome::of("unreadable"),
        Ok(HomeLinksRead::Links(json)) => match home_rows(&json) {
            Some(rows) => rows,
            None => return HomeOutcome::of("unreadable"),
        },
    };
    let mut out = HomeOutcome::default();
    for link in &frozen.home_links {
        let row = rows.iter().find(|row| row.id == link.link_id);
        match row {
            None => {
                effects.forget_recorded(&link.link_id);
                out.gone.push(link.link_id.clone());
            }
            Some(HomeRow {
                lease: Some((instance, generation)),
                ..
            }) if *instance == link.instance_id && *generation == link.generation => {
                let revoked = tokio::time::timeout_at(deadline, effects.home_revoke(&link.link_id))
                    .await
                    .unwrap_or(false);
                if revoked {
                    effects.forget_recorded(&link.link_id);
                    out.revoked.push(link.link_id.clone());
                } else {
                    out.failed.push(link.link_id.clone());
                }
            }
            // Another link now holds this id's place (a newer generation, or no longer a lease): left in place.
            Some(_) => out.conflict.push(link.link_id.clone()),
        }
    }
    out.outcome = if out.failed.is_empty() && out.conflict.is_empty() {
        "done"
    } else {
        "incomplete"
    };
    out
}

#[cfg(test)]
#[path = "decommission_opencodex_tests.rs"]
mod tests;
