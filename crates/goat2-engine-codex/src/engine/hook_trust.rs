//! Codex hooks waiting for the person's trust review, shown as a session-scoped notice.
//!
//! Codex 0.178 refuses a hook whose declaration or plugin contents changed since the person
//! trusted it (`hook/completed` failed with "plugin contents changed; hook approval required").
//! The session then lists its own hooks and, when enabled unmanaged hooks are untrusted or
//! modified, opens one runless [EngineEvent::SessionRequestOpened] (kind `approval`, item kind
//! `codex-hooks`), so the thread's dock, the Decision Inbox and other machines see it.
//!
//! The notice never grants trust: its only option is "Not now" (`decline`, which closes it and
//! leaves that set alone for the session), and an accept is refused. Trust is written by the
//! person through `codex_hooks` `update` (local UI, or a full peer for a remote thread), whose
//! write bumps the config home's generation ([crate::hooks::HooksGenerations::subscribe]); the
//! session then lists again and closes the notice once nothing waits.

use super::*;

use goat2_contracts::{
    ApprovalDecision, ApprovalOption, CodexHookMetadata, CodexHookSource, CodexHookTrustStatus,
    CodexHooksResult,
};

/// Fixed start of the notice's summary: clients that only see a remote item's title (the Inbox
/// feed of another machine) recognise a hook notice by it (`@goat2/client`
/// `CODEX_HOOKS_REQUEST_SUMMARY_PREFIX`).
pub(crate) const SUMMARY_PREFIX: &str = "Codex hooks need approval";
/// The text Codex 0.178 puts in a hook it refused for missing trust.
const APPROVAL_FAILURE_TEXT: &str = "hook approval required";
const MAX_NAMED: usize = 6;

pub(super) struct HookTrust {
    gens: Arc<crate::hooks::HooksGenerations>,
    pub(super) changes: tokio::sync::watch::Receiver<u64>,
    open: Option<OpenNotice>,
    listing: bool,
    /// Asked to list again while a list was out (a trust write or refusal it may predate): list once
    /// more when it answers, so a stale answer never keeps a notice open.
    relist: bool,
    /// The Codex turn (or none) whose approval failure last started a list: one list per turn.
    listed_for: Option<Option<String>>,
    next_seq: u64,
    /// Pending sets the person answered "Not now" for in this session.
    declined: HashSet<String>,
}

struct OpenNotice {
    key: String,
    signature: String,
}

impl HookTrust {
    pub(super) fn new(gens: Arc<crate::hooks::HooksGenerations>, config_home: &Path) -> Self {
        let changes = gens.subscribe(config_home);
        Self {
            gens,
            changes,
            open: None,
            listing: false,
            relist: false,
            listed_for: None,
            next_seq: 0,
            declined: HashSet::new(),
        }
    }

    /// A notice is open: the actor waits on [Self::changes] only then.
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

/// True when Codex refused this hook run for missing trust (not a hook that ran and failed).
pub(super) fn is_approval_failure(run: &crate::protocol::server::HookRunSummary) -> bool {
    run.status.trim().eq_ignore_ascii_case("failed")
        && run.entries.iter().any(|entry| {
            entry
                .text
                .to_ascii_lowercase()
                .contains(APPROVAL_FAILURE_TEXT)
        })
}

fn waiting_review(hook: &CodexHookMetadata) -> bool {
    hook.enabled
        && !hook.is_managed
        && matches!(
            hook.trust_status,
            CodexHookTrustStatus::Untrusted | CodexHookTrustStatus::Modified
        )
}

fn source_name(hook: &CodexHookMetadata) -> String {
    match (hook.source, hook.plugin_id.as_deref()) {
        (CodexHookSource::Plugin, Some(plugin)) if !plugin.trim().is_empty() => {
            format!("plugin {}", plugin.trim())
        }
        (CodexHookSource::Project, _) => "project config".into(),
        (CodexHookSource::User, _) => "user config".into(),
        _ => "Codex config".into(),
    }
}

fn named_list(mut names: Vec<String>) -> String {
    names.sort();
    names.dedup();
    let extra = names.len().saturating_sub(MAX_NAMED);
    names.truncate(MAX_NAMED);
    let mut text = names.join(", ");
    if extra > 0 {
        text.push_str(&format!(" and {extra} more"));
    }
    text
}

/// The hooks that wait for review in a listing, and their identity (hook id and exact hash).
fn waiting_set(result: &CodexHooksResult) -> (Vec<&CodexHookMetadata>, String) {
    let mut seen = HashSet::new();
    let hooks: Vec<&CodexHookMetadata> = result
        .entries
        .iter()
        .flat_map(|entry| entry.hooks.iter())
        .filter(|hook| waiting_review(hook) && seen.insert(hook.hook_id.as_str()))
        .collect();
    let mut parts: Vec<String> = hooks
        .iter()
        .map(|hook| format!("{}:{}", hook.hook_id, hook.current_hash))
        .collect();
    parts.sort();
    (hooks, parts.join("|"))
}

fn notice_text(hooks: &[&CodexHookMetadata]) -> String {
    let count = hooks.len();
    let changed = hooks
        .iter()
        .any(|hook| hook.trust_status == CodexHookTrustStatus::Modified);
    let sources = named_list(hooks.iter().map(|hook| source_name(hook)).collect());
    let events = named_list(hooks.iter().map(|hook| hook.event_name.clone()).collect());
    format!(
        "{SUMMARY_PREFIX}: {count} {noun} from {sources} {verb} ({events}). Codex skips {them} until you approve. Approve them in GOAT on a computer: the thread's hook banner, the Inbox or Settings > Providers > Codex.",
        noun = if count == 1 { "hook" } else { "hooks" },
        verb = if changed {
            "changed"
        } else {
            "are not trusted yet"
        },
        them = if count == 1 { "it" } else { "them" },
    )
}

impl Actor {
    /// A `hook/completed` of this session: an approval failure lists the session's hooks once
    /// per Codex turn (later failures of the same turn add nothing).
    pub(super) fn note_hook_completed(&mut self, n: &crate::protocol::server::HookNotification) {
        if n.thread_id != self.codex_thread || !is_approval_failure(&n.run) {
            return;
        }
        let turn = n.turn_id.clone();
        if self.hook_trust.listed_for.as_ref() == Some(&turn) {
            return;
        }
        self.hook_trust.listed_for = Some(turn);
        self.spawn_hook_listing();
    }

    /// The config home's generation moved while a notice is open: list again.
    pub(super) fn on_hook_trust_changed(&mut self) {
        if self.hook_trust.is_open() {
            self.spawn_hook_listing();
        }
    }

    fn spawn_hook_listing(&mut self) {
        if self.exited {
            return;
        }
        if self.hook_trust.listing {
            self.hook_trust.relist = true;
            return;
        }
        self.hook_trust.listing = true;
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let thread = self.codex_thread.clone();
        let cwds = vec![self.cwd.clone()];
        let gens = Arc::clone(&self.hook_trust.gens);
        let redact = self.redact.clone();
        tokio::spawn(async move {
            let result =
                crate::hooks::list_thread_hooks_on_conn(&conn, &thread, &cwds, &gens, &redact)
                    .await;
            let _ = internal.send(Internal::HooksListed { result });
        });
    }

    /// A listing came back: open, replace or close the notice.
    pub(super) fn on_hooks_listed(&mut self, result: Result<CodexHooksResult, EngineError>) {
        self.hook_trust.listing = false;
        self.apply_hook_listing(result);
        if std::mem::take(&mut self.hook_trust.relist) {
            self.spawn_hook_listing();
        }
    }

    fn apply_hook_listing(&mut self, result: Result<CodexHooksResult, EngineError>) {
        let Ok(result) = result else {
            return;
        };
        let (hooks, signature) = waiting_set(&result);
        if hooks.is_empty() || self.hook_trust.declined.contains(&signature) {
            self.close_hook_notice();
            return;
        }
        if self
            .hook_trust
            .open
            .as_ref()
            .is_some_and(|open| open.signature == signature)
        {
            return;
        }
        self.close_hook_notice();
        let prompt = self.redact.diagnostic(&notice_text(&hooks));
        self.hook_trust.next_seq += 1;
        let key = format!(
            "codex:{}:hooks:{}",
            self.process_generation, self.hook_trust.next_seq
        );
        let request_id = RequestId::new(key.clone());
        let item = approvals::approval_item(
            &waiting_ctx(&self.spec_thread, "", &key, &request_id, 0, now_ms()),
            ProviderRequestKind::CodexHooks,
            Some(prompt),
            None,
            None,
            Some(vec![ApprovalOption {
                decision: ApprovalDecision::Decline,
                label: "Not now".into(),
                warning: None,
            }]),
        );
        let summary = approvals::summary(&item);
        self.hook_trust.open = Some(OpenNotice {
            key: key.clone(),
            signature,
        });
        self.emit(EngineEvent::SessionRequestOpened {
            key,
            item_id: Some(item.id.clone()),
            kind: RequestKind::Approval,
            summary,
            item: Some(Box::new(item)),
        });
    }

    fn close_hook_notice(&mut self) {
        if let Some(open) = self.hook_trust.open.take() {
            self.emit(EngineEvent::RequestClosed { key: open.key });
        }
    }

    /// The person's answer to a hook notice, or None when `key` is not one.
    pub(super) fn answer_hook_notice(
        &mut self,
        key: &str,
        outcome: &RequestOutcome,
    ) -> Option<Result<(), EngineError>> {
        if !key
            .strip_prefix("codex:")
            .and_then(|rest| rest.split_once(':'))
            .is_some_and(|(_, rest)| rest.starts_with("hooks:"))
        {
            return None;
        }
        let Some(open) = self.hook_trust.open.as_ref().filter(|open| open.key == key) else {
            return Some(Err(EngineError::Transport(format!(
                "no open request {key}"
            ))));
        };
        Some(match outcome {
            RequestOutcome::Decline | RequestOutcome::Cancel => {
                let signature = open.signature.clone();
                self.hook_trust.open = None;
                self.hook_trust.declined.insert(signature);
                Ok(())
            }
            _ => Err(EngineError::NotAllowed(
                "Codex hooks are approved from GOAT on a computer: open the thread or the Inbox and choose Approve all."
                    .into(),
            )),
        })
    }
}

#[cfg(test)]
#[path = "hook_trust_tests.rs"]
mod tests;
