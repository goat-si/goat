//! Cross-machine carry of a worktree as one git pack (Part 15, P15-PR6): the source checkout's
//! unpushed commits and its uncommitted edits (staged, unstaged and untracked files that are not
//! ignored) travel to another machine over the existing Pen 2 connection, in SHA-256 checked
//! chunks, and are restored there into a fresh worktree or a clean checkout. No new relay: the
//! caller moves [`HandoffManifest`] and [`HandoffChunk`]s in its own Pen 2 frames.
//!
//! Neither machine runs anything a repository configures. Every git call goes through the
//! hardened runner in [`hardening`]: no hooks, filter drivers, fsmonitor, transports, signing,
//! submodule recursion, or global and system configuration. What crosses is bounded
//! ([`MAX_HANDOFF_PACK_BYTES`] of pack in [`HANDOFF_CHUNK_BYTES`] chunks, a [`TranscriptSlice`] of
//! at most [`MAX_TRANSCRIPT_LINES`] lines and [`MAX_TRANSCRIPT_BYTES`]) and refused fail closed
//! with a [`HandoffRefusal`] code: no shared history, too large, corrupt, a secret path
//! ([`SensitivePathPolicy`]), a symlink that leaves the worktree, or a dirty destination.
//!
//! Flow: the destination names commits it already has; the source runs [`capture_pack`] and
//! serves [`PackOffer::chunk`]; the destination feeds the chunks to a [`HandoffStaging`]
//! (resumable, removed on abort, on success and after [`HANDOFF_STAGING_TTL`]), then calls
//! [`restore_pack`] with the [`VerifiedPack`] it returns. The destination indexes and checks
//! the pack in a quarantine object folder and keeps only the objects of the checked range.

pub mod hardening;
mod restore;
pub mod rpc;
pub mod staging;
mod validate;

#[cfg(all(test, unix))]
mod handoff_tests;
#[cfg(all(test, unix))]
mod rpc_tests;

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::capture;
use crate::worktree::git::{
    Git, GitCommandError, GitFailureReason, GitOptions, GitOutput, complete,
};

pub use restore::{RestoreReceipt, RestoreTarget, restore_pack};
pub use staging::{HandoffChunk, HandoffStaging, VerifiedPack, staging_root, sweep_expired};
pub use validate::SensitivePathPolicy;

/// The largest pack a handoff carries.
pub const MAX_HANDOFF_PACK_BYTES: usize = 32 * 1024 * 1024;
/// Every chunk but the last has exactly this many bytes.
pub const HANDOFF_CHUNK_BYTES: usize = 512 * 1024;
/// A staging folder older than this is removed, finished or not.
pub const HANDOFF_STAGING_TTL: Duration = Duration::from_secs(15 * 60);
/// The transcript slice that travels with a handoff: its most recent lines, at most this many...
pub const MAX_TRANSCRIPT_LINES: usize = 1000;
/// ...and at most this many bytes, each line counted with its line break.
pub const MAX_TRANSCRIPT_BYTES: usize = 512 * 1024;
/// Commits the destination may name as already present.
pub const MAX_DESTINATION_HAVES: usize = 32;
/// Common ancestors a pack may depend on.
const MAX_PREREQUISITES: usize = 64;
/// Commits one handoff may carry (the synthetic snapshot commit included).
pub const MAX_HANDOFF_COMMITS: usize = 2000;
const MANIFEST_VERSION: u32 = 1;
const PACK_TIMEOUT: Duration = Duration::from_secs(300);
const OP: &str = "pack handoff";

/// Why a handoff was refused; [`code`](Self::code) is the stable wire name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffRefusal {
    /// The destination has none of the source's history.
    NoCommonAncestor,
    /// The pack (or the commit range) is larger than a handoff carries.
    PackTooLarge,
    /// A chunk or the whole pack does not match its SHA-256.
    ChecksumMismatch,
    /// A symlink in the carried tree points outside the worktree or into its git folder.
    SymlinkEscape,
    /// The carried changes touch a credential, private key or environment file.
    SensitivePathBlocked,
    /// The destination checkout has changes (or ignored files the handoff would overwrite).
    DestinationDirty,
    /// A carried path goes through a filter driver the user's git runs (encryption, LFS).
    FilteredContent,
    /// A malformed manifest or chunk, an unsupported repository state or a bad target.
    InvalidHandoff,
    /// The staging folder outlived [`HANDOFF_STAGING_TTL`] and was removed.
    StagingExpired,
    /// The checkout is in use by a run, a removal or a restore.
    WorkspaceBusy,
    /// Git or the file system failed.
    Failed,
}

impl HandoffRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::NoCommonAncestor => "no_common_ancestor",
            Self::PackTooLarge => "pack_too_large",
            Self::ChecksumMismatch => "checksum_mismatch",
            Self::SymlinkEscape => "symlink_escape",
            Self::SensitivePathBlocked => "sensitive_path_blocked",
            Self::DestinationDirty => "destination_dirty",
            Self::FilteredContent => "filtered_content",
            Self::InvalidHandoff => "invalid_handoff",
            Self::StagingExpired => "staging_expired",
            Self::WorkspaceBusy => "workspace_busy",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("{}: {detail}", .refusal.code())]
pub struct HandoffError {
    pub refusal: HandoffRefusal,
    pub detail: String,
}

impl HandoffError {
    pub fn new(refusal: HandoffRefusal, detail: impl Into<String>) -> Self {
        Self {
            refusal,
            detail: detail.into(),
        }
    }
}

impl From<GitCommandError> for HandoffError {
    fn from(error: GitCommandError) -> Self {
        let refusal = match error.reason {
            GitFailureReason::WorkspaceBusy => HandoffRefusal::WorkspaceBusy,
            GitFailureReason::InvalidInput => HandoffRefusal::InvalidHandoff,
            _ => HandoffRefusal::Failed,
        };
        Self::new(refusal, error.detail)
    }
}

fn invalid(detail: impl Into<String>) -> HandoffError {
    HandoffError::new(HandoffRefusal::InvalidHandoff, detail)
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn hex_valid(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The most recent transcript lines that travel with a handoff, credentials masked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TranscriptSlice {
    pub lines: Vec<String>,
    /// Older lines were left out to stay within the caps.
    pub truncated: bool,
}

impl TranscriptSlice {
    /// The newest lines of `lines` (oldest first) within [`MAX_TRANSCRIPT_LINES`] and
    /// [`MAX_TRANSCRIPT_BYTES`]; a line holding line breaks counts as several lines.
    pub fn tail(lines: &[String]) -> Self {
        let mut kept = Vec::new();
        let mut bytes = 0usize;
        let mut truncated = false;
        'lines: for line in lines.iter().rev() {
            let redacted = crate::worktree::redact::redact_log_text(line);
            let parts: Vec<String> = redacted.split('\n').map(|p| p.replace('\r', "")).collect();
            for part in parts.into_iter().rev() {
                if kept.len() == MAX_TRANSCRIPT_LINES
                    || bytes + part.len() + 1 > MAX_TRANSCRIPT_BYTES
                {
                    truncated = true;
                    break 'lines;
                }
                bytes += part.len() + 1;
                kept.push(part);
            }
        }
        kept.reverse();
        Self {
            lines: kept,
            truncated,
        }
    }

    pub fn validate(&self) -> Result<(), HandoffError> {
        let bytes: usize = self.lines.iter().map(|l| l.len() + 1).sum();
        if self.lines.len() > MAX_TRANSCRIPT_LINES || bytes > MAX_TRANSCRIPT_BYTES {
            return Err(invalid(format!(
                "The transcript slice has {} lines and {bytes} bytes; at most {MAX_TRANSCRIPT_LINES} lines and {MAX_TRANSCRIPT_BYTES} bytes travel.",
                self.lines.len()
            )));
        }
        if self.lines.iter().any(|l| l.contains(['\n', '\r'])) {
            return Err(invalid("A transcript line holds a line break."));
        }
        Ok(())
    }
}

/// What the destination needs before the first chunk: identity, the commits the pack depends on
/// and carries, and the SHA-256 of the pack and of each chunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandoffManifest {
    pub version: u32,
    /// A lowercase UUID; also the destination's staging folder name.
    pub handoff_id: String,
    /// `sha1` or `sha256`.
    pub object_format: String,
    /// Common ancestors the destination already has; the pack is thin against them.
    pub prerequisites: Vec<String>,
    /// The source checkout's `HEAD` commit.
    pub tip: String,
    /// A commit whose only parent is `tip` and whose tree is the source's files on disk.
    pub snapshot: String,
    /// The source branch name, for display; the destination names its own branch.
    pub source_branch: Option<String>,
    pub pack_bytes: u64,
    pub pack_sha256: String,
    pub chunk_bytes: u32,
    pub chunk_sha256: Vec<String>,
    pub transcript: TranscriptSlice,
}

impl HandoffManifest {
    pub fn chunk_count(&self) -> usize {
        usize::try_from(self.pack_bytes)
            .unwrap_or(usize::MAX)
            .div_ceil(HANDOFF_CHUNK_BYTES)
    }

    /// Bytes chunk `index` must have.
    pub fn chunk_len(&self, index: usize) -> usize {
        let total = usize::try_from(self.pack_bytes).unwrap_or(usize::MAX);
        total
            .saturating_sub(index.saturating_mul(HANDOFF_CHUNK_BYTES))
            .min(HANDOFF_CHUNK_BYTES)
    }

    /// Every bound and shape a receiver relies on; the size cap is checked first.
    pub fn validate(&self) -> Result<(), HandoffError> {
        if self.pack_bytes > MAX_HANDOFF_PACK_BYTES as u64 {
            return Err(HandoffError::new(
                HandoffRefusal::PackTooLarge,
                format!(
                    "The pack is {} bytes; a handoff carries at most {MAX_HANDOFF_PACK_BYTES} bytes.",
                    self.pack_bytes
                ),
            ));
        }
        let bad = |what: &str| Err(invalid(format!("Invalid handoff manifest: {what}.")));
        if self.version != MANIFEST_VERSION {
            return bad("unsupported version");
        }
        if uuid::Uuid::parse_str(&self.handoff_id)
            .map(|id| id.to_string() != self.handoff_id)
            .unwrap_or(true)
        {
            return bad("handoff id");
        }
        let oid_len = match self.object_format.as_str() {
            "sha1" => 40,
            "sha256" => 64,
            _ => return bad("object format"),
        };
        let mut prerequisites = self.prerequisites.clone();
        prerequisites.sort();
        prerequisites.dedup();
        if self.prerequisites.is_empty()
            || self.prerequisites.len() > MAX_PREREQUISITES
            || prerequisites.len() != self.prerequisites.len()
            || !self.prerequisites.iter().all(|p| hex_valid(p, oid_len))
            || !hex_valid(&self.tip, oid_len)
            || !hex_valid(&self.snapshot, oid_len)
        {
            return bad("commit ids");
        }
        if self.pack_bytes == 0
            || self.chunk_bytes as usize != HANDOFF_CHUNK_BYTES
            || self.chunk_sha256.len() != self.chunk_count()
            || !self.chunk_sha256.iter().all(|c| hex_valid(c, 64))
            || !hex_valid(&self.pack_sha256, 64)
        {
            return bad("pack size or checksums");
        }
        if self
            .source_branch
            .as_ref()
            .is_some_and(|b| b.is_empty() || b.len() > 255 || b.chars().any(char::is_control))
        {
            return bad("source branch");
        }
        self.transcript.validate()
    }
}

/// The source side of one handoff: its manifest and the pack the chunks are cut from.
pub struct PackOffer {
    manifest: HandoffManifest,
    pack: Vec<u8>,
}

impl PackOffer {
    pub fn manifest(&self) -> &HandoffManifest {
        &self.manifest
    }

    /// The whole pack, for a caller that keeps it to send the same handoff again.
    pub fn pack(&self) -> &[u8] {
        &self.pack
    }

    /// A kept offer read back: refused when the pack is not the one its manifest names.
    pub fn from_saved(manifest: HandoffManifest, pack: Vec<u8>) -> Result<Self, HandoffError> {
        manifest.validate()?;
        if pack.len() as u64 != manifest.pack_bytes || sha256_hex(&pack) != manifest.pack_sha256 {
            return Err(HandoffError::new(
                HandoffRefusal::ChecksumMismatch,
                "The saved pack does not match its manifest.",
            ));
        }
        Ok(Self { manifest, pack })
    }

    /// Chunk `index`, or `None` past the last one.
    pub fn chunk(&self, index: u32) -> Option<HandoffChunk> {
        let i = index as usize;
        let sha256 = self.manifest.chunk_sha256.get(i)?.clone();
        let start = i * HANDOFF_CHUNK_BYTES;
        let end = (start + HANDOFF_CHUNK_BYTES).min(self.pack.len());
        Some(HandoffChunk {
            handoff_id: self.manifest.handoff_id.clone(),
            index,
            sha256,
            bytes: self.pack.get(start..end)?.to_vec(),
        })
    }
}

pub struct CaptureRequest<'a> {
    /// The source checkout (any folder inside it).
    pub source: &'a Path,
    /// Commits the destination already has (its `HEAD`, its upstream tips), at most
    /// [`MAX_DESTINATION_HAVES`].
    pub destination_haves: &'a [String],
    /// The thread's log lines, oldest first; only [`TranscriptSlice::tail`] of them travels.
    pub transcript: &'a [String],
    pub policy: &'a SensitivePathPolicy,
}

async fn run_git(
    git: &Git,
    cwd: &Path,
    args: &[&str],
    opts: GitOptions<'_>,
) -> Result<GitOutput, HandoffError> {
    let out = git.run(OP, cwd, args, opts).await?;
    complete(OP, cwd, &out)?;
    Ok(out)
}

/// Exit 0 or 1 of a yes/no git question; anything else is a failure.
async fn git_answer(git: &Git, cwd: &Path, args: &[&str]) -> Result<bool, HandoffError> {
    let out = run_git(
        git,
        cwd,
        args,
        GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )
    .await?;
    match out.exit_code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(HandoffError::new(
            HandoffRefusal::Failed,
            format!("git {} failed: {}", args.join(" "), out.stderr.trim()),
        )),
    }
}

async fn single_line(git: &Git, cwd: &Path, args: &[&str]) -> Result<String, HandoffError> {
    let out = run_git(git, cwd, args, GitOptions::default()).await?;
    let line = out.stdout.trim_end_matches(['\n', '\r']);
    if line.is_empty() || line.contains(['\n', '\0']) {
        return Err(invalid(format!(
            "git {} returned an invalid answer",
            args.join(" ")
        )));
    }
    Ok(line.to_owned())
}

async fn commit_exists(git: &Git, cwd: &Path, oid: &str) -> Result<bool, HandoffError> {
    // `cat-file -e` exits 128 on a missing object; `rev-parse -q --verify` answers 0 or 1.
    git_answer(
        git,
        cwd,
        &["rev-parse", "-q", "--verify", &format!("{oid}^{{commit}}")],
    )
    .await
}

/// Packs the source checkout's commits since the destination's history plus a snapshot of its
/// files on disk. The source checkout, its index and its refs are left as they were.
pub async fn capture_pack(
    git: &Git,
    request: CaptureRequest<'_>,
) -> Result<PackOffer, HandoffError> {
    capture_pack_with(git, request, None).await
}

/// [capture_pack] while the caller holds the source's exclusive lease, so nothing else can write
/// there between its own check and the capture.
pub async fn capture_pack_leased(
    git: &Git,
    request: CaptureRequest<'_>,
    lease: &crate::worktree::lease::WorkspaceLease,
) -> Result<PackOffer, HandoffError> {
    capture_pack_with(git, request, Some(lease)).await
}

async fn capture_pack_with(
    git: &Git,
    request: CaptureRequest<'_>,
    lease: Option<&crate::worktree::lease::WorkspaceLease>,
) -> Result<PackOffer, HandoffError> {
    let haves = request.destination_haves;
    if haves.is_empty() || haves.len() > MAX_DESTINATION_HAVES {
        return Err(invalid(format!(
            "Name between 1 and {MAX_DESTINATION_HAVES} commits the destination has."
        )));
    }
    let hardened = hardening::harden(git, request.source, &[]).await?;
    let source = request.source;
    let object_format = single_line(
        &hardened.run,
        source,
        &["rev-parse", "--show-object-format"],
    )
    .await?;
    let oid_len = if object_format == "sha256" { 64 } else { 40 };
    if !haves.iter().all(|h| hex_valid(h, oid_len)) {
        return Err(invalid("A destination commit id is malformed."));
    }
    validate::refuse_filtered_paths(&hardened, source).await?;
    let mut snapshot = match lease {
        Some(lease) => capture::capture_snapshot_leased(&hardened.run, source, lease).await?,
        None => capture::capture_snapshot(&hardened.run, source).await?,
    };
    let packed = pack_snapshot(
        &hardened,
        source,
        &snapshot.base_commit,
        &snapshot.commit_oid,
        &object_format,
        &request,
    )
    .await;
    // The pack now holds the objects; the source keeps no handoff ref.
    let cleaned = snapshot.cleanup().await;
    let offer = packed?;
    cleaned?;
    Ok(offer)
}

async fn pack_snapshot(
    hardened: &hardening::Hardened,
    source: &Path,
    tip: &str,
    snapshot: &str,
    object_format: &str,
    request: &CaptureRequest<'_>,
) -> Result<PackOffer, HandoffError> {
    let prerequisites =
        common_ancestors(&hardened.run, source, tip, request.destination_haves).await?;
    let links = validate::check_range(
        &hardened.validate,
        source,
        snapshot,
        &prerequisites,
        request.policy,
    )
    .await?;
    validate::check_symlinks(&hardened.validate, source, &[tip, snapshot], &links).await?;
    let mut revs = format!("{snapshot}\n");
    for prerequisite in &prerequisites {
        revs.push_str(&format!("^{prerequisite}\n"));
    }
    let out = hardened
        .run
        .run(
            OP,
            source,
            &[
                "pack-objects",
                "--stdout",
                "--revs",
                "--thin",
                "--delta-base-offset",
                "-q",
            ],
            GitOptions {
                stdin: Some(revs),
                raw_stdout: true,
                max_stdout: Some(MAX_HANDOFF_PACK_BYTES),
                timeout: Some(PACK_TIMEOUT),
                ..Default::default()
            },
        )
        .await?;
    if out.stdout_truncated {
        return Err(HandoffError::new(
            HandoffRefusal::PackTooLarge,
            format!(
                "The changes pack to more than {MAX_HANDOFF_PACK_BYTES} bytes; push them or carry less."
            ),
        ));
    }
    complete(OP, source, &out)?;
    let pack = out.stdout_bytes;
    #[cfg(test)]
    let probed = source.to_path_buf();
    let (pack, pack_sha256, chunk_sha256) = crate::worktree::blocking::off_worker(move || {
        #[cfg(test)]
        crate::worktree::blocking::step_probe::hit("pack hashes", &probed);
        let whole = sha256_hex(&pack);
        let chunks = pack.chunks(HANDOFF_CHUNK_BYTES).map(sha256_hex).collect();
        (pack, whole, chunks)
    })
    .await
    .map_err(|e| HandoffError::new(HandoffRefusal::Failed, e.to_string()))?;
    let branch = run_git(
        &hardened.run,
        source,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )
    .await?;
    let source_branch = branch
        .success()
        .then(|| branch.stdout.trim().to_owned())
        .filter(|b| !b.is_empty() && b.len() <= 255 && !b.chars().any(char::is_control));
    let manifest = HandoffManifest {
        version: MANIFEST_VERSION,
        handoff_id: uuid::Uuid::new_v4().to_string(),
        object_format: object_format.to_owned(),
        prerequisites,
        tip: tip.to_owned(),
        snapshot: snapshot.to_owned(),
        source_branch,
        pack_bytes: pack.len() as u64,
        pack_sha256,
        chunk_bytes: HANDOFF_CHUNK_BYTES as u32,
        chunk_sha256,
        transcript: TranscriptSlice::tail(request.transcript),
    };
    manifest.validate()?;
    Ok(PackOffer { manifest, pack })
}

/// The best common ancestors of `tip` and each destination commit the source also has.
async fn common_ancestors(
    git: &Git,
    cwd: &Path,
    tip: &str,
    haves: &[String],
) -> Result<Vec<String>, HandoffError> {
    let mut found = Vec::new();
    for have in haves {
        if !commit_exists(git, cwd, have).await? {
            continue;
        }
        let out = run_git(
            git,
            cwd,
            &["merge-base", "--all", tip, have],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await?;
        match out.exit_code {
            Some(0) => found.extend(out.stdout.lines().map(str::to_owned)),
            Some(1) => {}
            _ => {
                return Err(invalid(format!(
                    "git merge-base failed: {}",
                    out.stderr.trim()
                )));
            }
        }
    }
    found.sort();
    found.dedup();
    if found.is_empty() {
        return Err(HandoffError::new(
            HandoffRefusal::NoCommonAncestor,
            "The destination has none of this checkout's history; fetch the project there first.",
        ));
    }
    if found.len() > MAX_PREREQUISITES {
        return Err(invalid(
            "The histories share too many unrelated common ancestors.",
        ));
    }
    Ok(found)
}
