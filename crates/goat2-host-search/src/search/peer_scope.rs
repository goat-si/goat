//! The scoped fields of a `/mesh/search` request and reply (`search_threads.scoped/1`, W4-1 remote):
//! the scope root, message bounds, roles, hits per thread and the hits' context. The asking machine
//! sends them only to a peer that advertises the capability; the peer checks them here.

use goat2_contracts::{ThreadId, ThreadSearchRole, ThreadSearchScope};
use serde::{Deserialize, Serialize};

use super::federated::PeerSearchRequest;
use super::scope::{ScopeRoot, time_bound};
use super::{
    CONTEXT_MAX, CONTEXT_TEXT_CHARS, ContextMessage, HITS_PER_THREAD_MAX, MatchContext,
    MessageRole, SearchRequest,
};

/// A wire `threadId` is at most this many characters.
const WIRE_THREAD_ID_MAX_CHARS: usize = 256;

pub(super) fn wire_role(role: MessageRole) -> ThreadSearchRole {
    match role {
        MessageRole::User => ThreadSearchRole::User,
        MessageRole::Assistant => ThreadSearchRole::Assistant,
    }
}

fn local_role(role: ThreadSearchRole) -> MessageRole {
    match role {
        ThreadSearchRole::User => MessageRole::User,
        ThreadSearchRole::Assistant => MessageRole::Assistant,
    }
}

/// The wire `scope` and `threadId` of `req`'s scope root.
pub(super) fn wire_scope(req: &SearchRequest) -> (Option<ThreadSearchScope>, Option<String>) {
    match &req.scope_root {
        Some(root) => (
            Some(if root.subtree {
                ThreadSearchScope::Subtree
            } else {
                ThreadSearchScope::Thread
            }),
            Some(root.thread_id.as_str().to_owned()),
        ),
        None => (None, None),
    }
}

/// The scoped fields a peer accepted, ready for its local search.
pub(super) struct Scoped {
    pub scope_root: Option<ScopeRoot>,
    pub message_after: Option<String>,
    pub message_before: Option<String>,
    pub roles: Option<Vec<MessageRole>>,
    pub hits_per_thread: usize,
    pub context: usize,
}

/// Check the scoped fields of a wire request against the same bounds as a local search.
pub(super) fn check(wire: &PeerSearchRequest) -> Result<Scoped, &'static str> {
    let scope_root = match (wire.scope, wire.thread_id.as_deref()) {
        (None, None) => None,
        (Some(scope @ (ThreadSearchScope::Thread | ThreadSearchScope::Subtree)), Some(id)) => {
            let id = id.trim();
            if id.is_empty() || id.chars().count() > WIRE_THREAD_ID_MAX_CHARS {
                return Err("threadId out of bounds");
            }
            Some(ScopeRoot {
                thread_id: ThreadId::from(id),
                subtree: scope == ThreadSearchScope::Subtree,
            })
        }
        (Some(ThreadSearchScope::Thread | ThreadSearchScope::Subtree), None) => {
            return Err("scope thread and subtree need threadId");
        }
        (Some(_), _) => return Err("scope takes thread or subtree"),
        (None, Some(_)) => return Err("threadId needs scope thread or subtree"),
    };
    let bound = |raw: &Option<String>, until: bool| match raw {
        None => Ok(None),
        Some(raw) => time_bound(raw, until)
            .map(Some)
            .ok_or("messageAfter and messageBefore take an RFC 3339 time"),
    };
    let message_after = bound(&wire.message_after, false)?;
    let message_before = bound(&wire.message_before, true)?;
    if let (Some(after), Some(before)) = (&message_after, &message_before)
        && after >= before
    {
        return Err("messageAfter must be before messageBefore");
    }
    let roles = match &wire.roles {
        None => None,
        Some(roles) if roles.is_empty() || roles.len() > 2 => {
            return Err("roles takes one or two roles");
        }
        Some(roles) => Some(roles.iter().copied().map(local_role).collect()),
    };
    if wire.hits_per_thread > HITS_PER_THREAD_MAX {
        return Err("hitsPerThread out of bounds");
    }
    if wire.context > CONTEXT_MAX {
        return Err("context out of bounds");
    }
    Ok(Scoped {
        scope_root,
        message_after,
        message_before,
        roles,
        hits_per_thread: wire.hits_per_thread,
        context: wire.context,
    })
}

/// A neighbouring message of a peer's hit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSearchContextLine {
    pub message_id: String,
    pub role: ThreadSearchRole,
    pub created_at: String,
    pub text: String,
}

/// The messages around a peer's hit, oldest first on each side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerSearchContext {
    #[serde(default)]
    pub before: Vec<PeerSearchContextLine>,
    #[serde(default)]
    pub after: Vec<PeerSearchContextLine>,
}

impl From<MatchContext> for PeerSearchContext {
    fn from(ctx: MatchContext) -> Self {
        let line = |m: ContextMessage| PeerSearchContextLine {
            message_id: m.message_id,
            role: wire_role(m.role),
            created_at: m.created_at,
            text: m.text,
        };
        Self {
            before: ctx.before.into_iter().map(line).collect(),
            after: ctx.after.into_iter().map(line).collect(),
        }
    }
}

impl From<PeerSearchContext> for MatchContext {
    /// A peer's context is held to the local bounds: the [CONTEXT_MAX] lines nearest the hit on each
    /// side, each cut to [CONTEXT_TEXT_CHARS] characters.
    fn from(ctx: PeerSearchContext) -> Self {
        let line = |l: PeerSearchContextLine| ContextMessage {
            message_id: l.message_id,
            role: local_role(l.role),
            created_at: l.created_at,
            text: l.text.chars().take(CONTEXT_TEXT_CHARS).collect(),
        };
        let skip = ctx.before.len().saturating_sub(CONTEXT_MAX);
        Self {
            before: ctx.before.into_iter().skip(skip).map(line).collect(),
            after: ctx.after.into_iter().take(CONTEXT_MAX).map(line).collect(),
        }
    }
}
