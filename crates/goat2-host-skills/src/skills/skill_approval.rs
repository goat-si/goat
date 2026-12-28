//! Fail-closed approval gate for agent changes to skill files (`[P0 H4-#7]`, Part 6-02 §2.2).
//!
//! - [classify_skill_path] / [classify_skill_path_on_disk] decide whether a path is a skill file:
//!   `SKILL.md` anywhere, anything in a `scripts`, `references` or `assets` folder below a
//!   `skills` folder, and (for delete and rename) the `skills` folder and each skill folder.
//!   Matching ignores ASCII and Unicode simple case, splits on `/` and `\`, and treats a path it
//!   cannot read safely (`..`, NTFS streams, control characters, trailing dots or spaces, 8.3
//!   short names) as protected.
//! - [auto_allow_permitted] is false for every protected path, whatever a session or global
//!   auto-allow rule says: "Always allow" is never offered for a skill file.
//! - [SkillApprovalGate::propose] reads the file on disk, computes `base_content_sha256` and the
//!   unified hunks itself and keeps the proposed bytes server-side, so the card shows exactly what
//!   an approval writes. [SkillApprovalGate::reply] is a first-reply-wins compare-and-swap keyed by
//!   `(proposal_id, decision_token, base_content_sha256)`: the first valid reply resolves the
//!   proposal, later replies get the tombstone, and an approval whose file changed on disk since
//!   the proposal aborts without touching it.
//!
//! The gate keeps only the SHA-256 of each decision token and compares it in constant time. Its
//! methods do blocking file I/O; async callers run them on a blocking thread.

mod diff;
pub(super) mod fs_ops;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use goat2_contracts::{
    SKILL_ABSENT_BASE_SHA256, SkillApprovalCommitOutcome, SkillApprovalDecision,
    SkillApprovalReply, SkillApprovalResolutionStatus, SkillApprovalScope, SkillApprovalTombstone,
    SkillModificationProposal, SkillMutationOperation,
};
use rand::RngCore;
use sha2::{Digest, Sha256};

use self::fs_ops::FsError;

/// Largest skill file the gate reads, hashes or writes. Larger files fail closed (never a
/// truncated hash).
pub const MAX_SKILL_APPROVAL_FILE_BYTES: usize = 1024 * 1024;
/// Most proposals waiting for a reply at once.
pub const MAX_PENDING_SKILL_PROPOSALS: usize = 256;
/// Most resolved tombstones kept for late replies (oldest dropped first).
pub const MAX_SKILL_APPROVAL_TOMBSTONES: usize = 1024;

const RESOURCE_DIRS: [&str; 3] = ["scripts", "references", "assets"];

/// What a path means to the skill approval policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillPathClass {
    /// A `SKILL.md` file (any case) anywhere in the path.
    SkillDefinition,
    /// A `scripts`, `references` or `assets` folder below a `skills` folder, or anything in it.
    SkillResource,
    /// A `skills` folder, one skill folder inside it, or a folder holding either (delete and
    /// rename only).
    SkillFolder,
    /// A path the classifier cannot read safely. Treated as protected.
    Unclassifiable,
    /// Not a skill file.
    Unprotected,
}

impl SkillPathClass {
    /// Whether a change to this path needs a skill approval card.
    pub fn is_protected(self) -> bool {
        !matches!(self, Self::Unprotected)
    }
}

/// Classifies `path` (absolute or relative, `/` or `\` separated) by its text alone.
pub fn classify_skill_path(path: &str, operation: SkillMutationOperation) -> SkillPathClass {
    let Some(components) = classifier_components(path) else {
        return SkillPathClass::Unclassifiable;
    };
    let folded: Vec<String> = components.iter().map(|c| fold_case(c)).collect();
    if folded.iter().any(|c| c == "skill.md") {
        return SkillPathClass::SkillDefinition;
    }
    if let Some(first) = folded.iter().position(|c| c == "skills")
        && folded[first + 1..]
            .iter()
            .any(|c| RESOURCE_DIRS.contains(&c.as_str()))
    {
        return SkillPathClass::SkillResource;
    }
    if moves_or_removes(operation) {
        let len = folded.len();
        let is_skills = |i: usize| folded.get(i).is_some_and(|c| c == "skills");
        if len >= 1 && (is_skills(len - 1) || (len >= 2 && is_skills(len - 2))) {
            return SkillPathClass::SkillFolder;
        }
    }
    SkillPathClass::Unprotected
}

/// Classifies `path` by its text and by what it points at on disk: a symlink alias of a skill
/// file (`notes.md -> skills/x/SKILL.md`, dangling or not) and a folder holding skills (for
/// delete and rename) are protected too. Anything the check cannot read is protected.
pub fn classify_skill_path_on_disk(
    path: &Path,
    operation: SkillMutationOperation,
) -> SkillPathClass {
    let lexical = classify_skill_path(&path.to_string_lossy(), operation);
    if lexical.is_protected() {
        return lexical;
    }
    let aliases = match fs_ops::aliases(path) {
        Ok(aliases) => aliases,
        Err(_) => return SkillPathClass::Unclassifiable,
    };
    for alias in &aliases {
        let class = classify_skill_path(&alias.to_string_lossy(), operation);
        if class.is_protected() {
            return class;
        }
    }
    if moves_or_removes(operation) {
        for candidate in std::iter::once(path).chain(aliases.iter().map(PathBuf::as_path)) {
            let Some(under_skills) = path_has_skills_ancestor(candidate) else {
                return SkillPathClass::Unclassifiable;
            };
            match fs_ops::folder_holds_skills(candidate, under_skills) {
                Ok(false) => {}
                Ok(true) => return SkillPathClass::SkillFolder,
                Err(_) => return SkillPathClass::Unclassifiable,
            }
        }
    }
    SkillPathClass::Unprotected
}

fn path_has_skills_ancestor(path: &Path) -> Option<bool> {
    let text = path.to_string_lossy();
    let components = classifier_components(&text)?;
    Some(components.iter().any(|c| fold_case(c) == "skills"))
}

/// Whether an auto-allow rule (`policy_allows`) may approve this change without a card. Always
/// false for a skill path: no session or global rule can bypass the skill approval card.
pub fn auto_allow_permitted(
    path: &Path,
    operation: SkillMutationOperation,
    policy_allows: bool,
) -> bool {
    policy_allows && !classify_skill_path_on_disk(path, operation).is_protected()
}

fn moves_or_removes(operation: SkillMutationOperation) -> bool {
    matches!(
        operation,
        SkillMutationOperation::Delete | SkillMutationOperation::Rename
    )
}

/// ASCII plus Unicode simple case folding, so `SKILL.md`, `skill.MD`, `S\u{212A}ILL.md` (Kelvin
/// sign) and `\u{17F}KILL.md` (long s) all fold to `skill.md` as case-insensitive file systems see them.
fn fold_case(component: &str) -> String {
    component
        .chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect()
}

/// Splits a path for classification. `None` when any component is unsafe to reason about.
fn classifier_components(path: &str) -> Option<Vec<&str>> {
    let mut rest = path;
    for prefix in ["\\\\?\\UNC\\", "\\\\?\\", "\\\\.\\", "//?/", "//./"] {
        if let Some(stripped) = rest.strip_prefix(prefix) {
            rest = stripped;
            break;
        }
    }
    let mut out = Vec::new();
    for (index, component) in rest.split(['/', '\\']).enumerate() {
        if component.is_empty() || component == "." {
            continue;
        }
        if index == 0 && is_drive(component) {
            continue;
        }
        if !component_is_clean(component) {
            return None;
        }
        out.push(component);
    }
    Some(out)
}

fn is_drive(component: &str) -> bool {
    let bytes = component.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// A component every supported file system reads literally: no `..`, no NTFS stream (`:`), no
/// control character, no trailing dot or space (Windows drops them) and no 8.3 short name.
fn component_is_clean(component: &str) -> bool {
    if component == ".." || component.ends_with(['.', ' ']) {
        return false;
    }
    if component.chars().any(|c| c == ':' || c.is_control()) {
        return false;
    }
    !is_short_name_alias(component)
}

/// `SKILL~1.MD`: an NTFS 8.3 alias can name a long file such as `SKILL.md`.
fn is_short_name_alias(component: &str) -> bool {
    let bytes = component.as_bytes();
    bytes
        .windows(2)
        .any(|pair| pair[0] == b'~' && pair[1].is_ascii_digit())
}

/// Folder each scope's paths are confined to.
#[derive(Debug, Clone, Default)]
pub struct SkillApprovalRoots {
    pub bot_local: Option<PathBuf>,
    pub workspace: Option<PathBuf>,
    pub user: Option<PathBuf>,
}

impl SkillApprovalRoots {
    fn get(&self, scope: SkillApprovalScope) -> Result<&Path, SkillApprovalError> {
        let (root, name) = match scope {
            SkillApprovalScope::BotLocal => (&self.bot_local, "bot_local"),
            SkillApprovalScope::Workspace => (&self.workspace, "workspace"),
            SkillApprovalScope::User => (&self.user, "user"),
        };
        root.as_deref()
            .ok_or(SkillApprovalError::ScopeUnavailable(name))
    }
}

/// A change an agent asks to make to a skill file.
#[derive(Debug, Clone)]
pub struct SkillMutationRequest {
    pub scope: SkillApprovalScope,
    pub operation: SkillMutationOperation,
    /// Path relative to the scope root, `/` separated.
    pub target_path: String,
    /// Rename source, relative to the scope root. Only for rename.
    pub previous_path: Option<String>,
    /// The new file bytes. Only for create and modify.
    pub content: Option<Vec<u8>>,
    pub reason: Option<String>,
}

/// Why the gate refused a proposal or a reply. Messages carry scope-relative paths only.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SkillApprovalError {
    #[error("Invalid skill change request: {0}")]
    InvalidRequest(String),
    #[error("No {0} skill folder is configured.")]
    ScopeUnavailable(&'static str),
    #[error("Unsafe skill path: {0}")]
    UnsafePath(String),
    #[error("The skill file is larger than {MAX_SKILL_APPROVAL_FILE_BYTES} bytes.")]
    TooLarge,
    #[error("The target already exists: {0}")]
    TargetExists(String),
    #[error("The skill file does not exist: {0}")]
    NotFound(String),
    #[error("Too many skill changes are waiting for approval.")]
    TooManyPending,
    #[error("Unknown skill change proposal.")]
    UnknownProposal,
    #[error("The decision token does not match this proposal.")]
    TokenMismatch,
    #[error("The reply names a different base file than the proposal.")]
    BaseMismatch,
    #[error("Skill file I/O failed: {0}")]
    Io(String),
}

struct Pending {
    token_hash: [u8; 32],
    scope: SkillApprovalScope,
    operation: SkillMutationOperation,
    target: Vec<String>,
    previous: Option<Vec<String>>,
    base_sha: String,
    content: Option<Vec<u8>>,
}

struct Resolved {
    token_hash: [u8; 32],
    tombstone: SkillApprovalTombstone,
}

#[derive(Default)]
struct GateState {
    pending: HashMap<String, Pending>,
    resolved: HashMap<String, Resolved>,
    resolved_order: VecDeque<String>,
}

/// First-reply-wins approval gate for skill file changes.
pub struct SkillApprovalGate {
    roots: SkillApprovalRoots,
    state: Mutex<GateState>,
}

enum Applied {
    Done { applied_sha: Option<String> },
    Drift { actual_sha: Option<String> },
    Failed(String),
}

impl SkillApprovalGate {
    pub fn new(roots: SkillApprovalRoots) -> Self {
        Self {
            roots,
            state: Mutex::new(GateState::default()),
        }
    }

    /// Reads the current file, binds the proposed bytes and returns the card. The returned
    /// `decision_token` is shown once; the gate keeps only its hash.
    pub fn propose(
        &self,
        request: SkillMutationRequest,
    ) -> Result<SkillModificationProposal, SkillApprovalError> {
        let op = request.operation;
        let wants_content = matches!(
            op,
            SkillMutationOperation::Create | SkillMutationOperation::Modify
        );
        if wants_content != request.content.is_some() {
            return Err(SkillApprovalError::InvalidRequest(
                "content is required for create and modify, and only for them".into(),
            ));
        }
        if (op == SkillMutationOperation::Rename) != request.previous_path.is_some() {
            return Err(SkillApprovalError::InvalidRequest(
                "previousPath is required for rename, and only for it".into(),
            ));
        }
        if request
            .content
            .as_ref()
            .is_some_and(|c| c.len() > MAX_SKILL_APPROVAL_FILE_BYTES)
        {
            return Err(SkillApprovalError::TooLarge);
        }
        let root = canonical_root(self.roots.get(request.scope)?)?;
        let target = relative_components(&request.target_path)?;
        let previous = request
            .previous_path
            .as_deref()
            .map(relative_components)
            .transpose()?;
        let target_text = target.join("/");

        let (base_sha, old_bytes) = match op {
            SkillMutationOperation::Create => {
                fs_ops::probe_absent(&root, &target).map_err(|e| fs_error(e, &target_text))?;
                (SKILL_ABSENT_BASE_SHA256.to_owned(), Vec::new())
            }
            SkillMutationOperation::Modify | SkillMutationOperation::Delete => {
                let current =
                    fs_ops::read_existing(&root, &target).map_err(|e| fs_error(e, &target_text))?;
                (sha256_hex(&current.bytes), current.bytes)
            }
            SkillMutationOperation::Rename => {
                let source = previous.as_deref().unwrap_or_default();
                let source_text = source.join("/");
                if source == target.as_slice() {
                    return Err(SkillApprovalError::InvalidRequest(
                        "rename source and target are the same path".into(),
                    ));
                }
                let current =
                    fs_ops::read_existing(&root, source).map_err(|e| fs_error(e, &source_text))?;
                fs_ops::probe_absent(&root, &target).map_err(|e| fs_error(e, &target_text))?;
                (sha256_hex(&current.bytes), current.bytes)
            }
        };
        let (is_binary, unified_hunks) = match op {
            SkillMutationOperation::Rename => (diff::is_binary(&old_bytes), Vec::new()),
            SkillMutationOperation::Delete => diff::unified_hunks(&old_bytes, &[]),
            _ => diff::unified_hunks(&old_bytes, request.content.as_deref().unwrap_or_default()),
        };

        let proposal_id = format!("skp_{}", random_hex::<16>());
        let decision_token = random_hex::<32>();
        let proposal = SkillModificationProposal {
            proposal_id: proposal_id.clone(),
            decision_token: decision_token.clone(),
            scope: request.scope,
            operation: op,
            target_path: target_text,
            previous_path: previous.as_ref().map(|p| p.join("/")),
            base_content_sha256: base_sha.clone(),
            unified_hunks,
            is_binary,
            always_allow_forbidden: true,
            reason: request.reason,
        };
        proposal
            .validate()
            .map_err(SkillApprovalError::InvalidRequest)?;

        let mut state = self.lock();
        if state.pending.len() >= MAX_PENDING_SKILL_PROPOSALS {
            return Err(SkillApprovalError::TooManyPending);
        }
        state.pending.insert(
            proposal_id,
            Pending {
                token_hash: sha256(decision_token.as_bytes()),
                scope: request.scope,
                operation: op,
                target,
                previous,
                base_sha,
                content: request.content,
            },
        );
        Ok(proposal)
    }

    /// Resolves a proposal. The first reply with the right token and base wins; a wrong token or
    /// base leaves the proposal waiting. `resolved_at` is the caller's ISO 8601 timestamp.
    pub fn reply(
        &self,
        reply: &SkillApprovalReply,
        resolved_at: &str,
    ) -> Result<SkillApprovalCommitOutcome, SkillApprovalError> {
        reply
            .validate()
            .map_err(SkillApprovalError::InvalidRequest)?;
        let token_hash = sha256(reply.decision_token.as_bytes());
        // One lock for check, apply and record: concurrent replies (and applies to the same
        // path) run one after another, so exactly one reply can win.
        let mut state = self.lock();
        if let Some(resolved) = state.resolved.get(&reply.proposal_id) {
            if !constant_time_eq(&resolved.token_hash, &token_hash) {
                return Err(SkillApprovalError::TokenMismatch);
            }
            return Ok(SkillApprovalCommitOutcome::AlreadyResolved {
                tombstone: resolved.tombstone.clone(),
            });
        }
        let Some(pending) = state.pending.get(&reply.proposal_id) else {
            return Err(SkillApprovalError::UnknownProposal);
        };
        if !constant_time_eq(&pending.token_hash, &token_hash) {
            return Err(SkillApprovalError::TokenMismatch);
        }
        if pending.base_sha != reply.base_content_sha256 {
            return Err(SkillApprovalError::BaseMismatch);
        }
        let Some(pending) = state.pending.remove(&reply.proposal_id) else {
            return Err(SkillApprovalError::UnknownProposal);
        };
        let tombstone =
            |status, applied: Option<String>, actual: Option<String>| SkillApprovalTombstone {
                proposal_id: reply.proposal_id.clone(),
                base_content_sha256: pending.base_sha.clone(),
                status,
                winning_actor: reply.actor.clone(),
                resolved_at: resolved_at.to_owned(),
                applied_content_sha256: applied,
                actual_disk_sha256: actual,
            };
        let (record, outcome) = match reply.decision {
            SkillApprovalDecision::Reject => {
                let t = tombstone(SkillApprovalResolutionStatus::Rejected, None, None);
                (
                    t.clone(),
                    SkillApprovalCommitOutcome::Committed { tombstone: t },
                )
            }
            SkillApprovalDecision::ApproveOnce => match self.apply(&pending) {
                Applied::Done { applied_sha } => {
                    let t = tombstone(
                        SkillApprovalResolutionStatus::ApprovedAndApplied,
                        applied_sha,
                        None,
                    );
                    (
                        t.clone(),
                        SkillApprovalCommitOutcome::Committed { tombstone: t },
                    )
                }
                Applied::Drift { actual_sha } => {
                    let t = tombstone(
                        SkillApprovalResolutionStatus::AbortedBaseDrift,
                        None,
                        actual_sha.clone(),
                    );
                    (
                        t.clone(),
                        SkillApprovalCommitOutcome::AbortedBaseDrift {
                            tombstone: t,
                            expected_sha256: pending.base_sha.clone(),
                            actual_sha256: actual_sha,
                        },
                    )
                }
                Applied::Failed(reason) => {
                    let t = tombstone(SkillApprovalResolutionStatus::ApplyFailed, None, None);
                    (
                        t.clone(),
                        SkillApprovalCommitOutcome::ApplyFailed {
                            tombstone: t,
                            reason,
                        },
                    )
                }
            },
        };
        state.record(
            reply.proposal_id.clone(),
            Resolved {
                token_hash: pending.token_hash,
                tombstone: record,
            },
        );
        Ok(outcome)
    }

    /// Number of proposals still waiting for a reply.
    pub fn pending_count(&self) -> usize {
        self.lock().pending.len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn apply(&self, pending: &Pending) -> Applied {
        let root = match self.roots.get(pending.scope).and_then(canonical_root) {
            Ok(root) => root,
            Err(err) => return Applied::Failed(err.to_string()),
        };
        let result = match pending.operation {
            SkillMutationOperation::Create => fs_ops::create(
                &root,
                &pending.target,
                pending.content.as_deref().unwrap_or_default(),
            ),
            SkillMutationOperation::Modify => fs_ops::modify(
                &root,
                &pending.target,
                &pending.base_sha,
                pending.content.as_deref().unwrap_or_default(),
            ),
            SkillMutationOperation::Delete => {
                fs_ops::delete(&root, &pending.target, &pending.base_sha)
            }
            SkillMutationOperation::Rename => fs_ops::rename(
                &root,
                pending.previous.as_deref().unwrap_or_default(),
                &pending.target,
                &pending.base_sha,
            ),
        };
        match result {
            Ok(()) => Applied::Done {
                applied_sha: match pending.operation {
                    SkillMutationOperation::Delete => None,
                    SkillMutationOperation::Rename => Some(pending.base_sha.clone()),
                    _ => Some(sha256_hex(pending.content.as_deref().unwrap_or_default())),
                },
            },
            Err(FsError::Drift(actual_sha)) => Applied::Drift { actual_sha },
            Err(other) => Applied::Failed(fs_error(other, &pending.target.join("/")).to_string()),
        }
    }
}

impl GateState {
    fn record(&mut self, proposal_id: String, resolved: Resolved) {
        while self.resolved_order.len() >= MAX_SKILL_APPROVAL_TOMBSTONES {
            if let Some(oldest) = self.resolved_order.pop_front() {
                self.resolved.remove(&oldest);
            }
        }
        self.resolved_order.push_back(proposal_id.clone());
        self.resolved.insert(proposal_id, resolved);
    }
}

fn canonical_root(root: &Path) -> Result<PathBuf, SkillApprovalError> {
    let canonical = std::fs::canonicalize(root)
        .map_err(|err| SkillApprovalError::Io(format!("skill root: {}", err.kind())))?;
    if !canonical.is_dir() {
        return Err(SkillApprovalError::UnsafePath(
            "the skill root is not a folder".into(),
        ));
    }
    Ok(canonical)
}

/// Validates a scope-relative path strictly: no absolute path, drive, empty component, `.`,
/// `..` or any component [component_is_clean] refuses.
fn relative_components(path: &str) -> Result<Vec<String>, SkillApprovalError> {
    let unsafe_path = || SkillApprovalError::UnsafePath(path.escape_debug().to_string());
    if path.is_empty() || path.starts_with(['/', '\\']) {
        return Err(unsafe_path());
    }
    let mut out = Vec::new();
    for component in path.split(['/', '\\']) {
        if component.is_empty() || component == "." || is_drive(component) {
            return Err(unsafe_path());
        }
        if !component_is_clean(component) {
            return Err(unsafe_path());
        }
        out.push(component.to_owned());
    }
    Ok(out)
}

fn fs_error(err: FsError, path: &str) -> SkillApprovalError {
    match err {
        FsError::Drift(_) => SkillApprovalError::Io(format!("{path} changed on disk")),
        FsError::Unsafe(why) => SkillApprovalError::UnsafePath(format!("{path}: {why}")),
        FsError::NotRegular => {
            SkillApprovalError::UnsafePath(format!("{path}: not a regular file"))
        }
        FsError::NotFound => SkillApprovalError::NotFound(path.to_owned()),
        FsError::Exists => SkillApprovalError::TargetExists(path.to_owned()),
        FsError::TooLarge => SkillApprovalError::TooLarge,
        FsError::Io(kind) => SkillApprovalError::Io(format!("{path}: {kind}")),
    }
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Full 64-character lowercase SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    to_hex(&sha256(bytes))
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub(super) fn random_hex<const N: usize>() -> String {
    let mut bytes = [0u8; N];
    rand::rng().fill_bytes(&mut bytes);
    to_hex(&bytes)
}

fn constant_time_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let diff = a
        .iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}
