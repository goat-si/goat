//! `project.clone`: v1 `SourceControlRepositoryService.cloneRepository`
//! (`apps/server/src/sourceControl/SourceControlRepositoryService.ts:240-483` @ 916b5ccc1b2) with
//! `packages/shared/src/cloneUrl.ts:1-75` (protocol rewrite) and the SSH rejection patterns of
//! `apps/server/src/vcs/gitFailureClassification.ts:11-15`.
//!
//! Clone only: the folder is never registered as a project (PRD part5/projects.md section 3,
//! part5/mcp.md: registration is a separate `project.create`), and a failed clone never deletes the
//! destination (v1 keeps `discardClone` as a separate, explicit operation). Looking a repository up by
//! provider and name needs the forge module (P3-G); until then such a request is refused with that
//! reason.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use goat2_contracts::{
    ProjectCloneFailureReason, ProjectCloneInput, ProjectCloneResult, ProjectCloneStage,
    ProjectText, SourceControlCloneProtocol,
};
use regex::Regex;

/// v1 CLONE_ENV (SourceControlRepositoryService.ts:82-88): piped progress at once, no credential
/// prompt that would hang without a terminal, English messages.
const CLONE_ENV: [(&str, &str); 3] = [
    ("GIT_PROGRESS_DELAY", "0"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("LANGUAGE", "C"),
];
/// Non-progress stderr lines kept for the failure text (v1 :373-376).
const STDERR_TAIL: usize = 4;

/// A single redraw from Git's clone progress stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCloneProgressLine {
    pub stage: ProjectCloneStage,
    pub percent: Option<u8>,
    pub detail: Option<String>,
}

/// Port of v1 gitCloneProgress.ts: parse each CR or LF delimited redraw separately.
pub fn parse_git_clone_progress_line(line: &str) -> Option<GitCloneProgressLine> {
    let line = line.trim();
    let stage = if [
        "remote: Enumerating objects",
        "remote: Counting objects",
        "remote: Compressing objects",
    ]
    .iter()
    .any(|p| line.starts_with(p))
    {
        ProjectCloneStage::Counting
    } else if line.starts_with("Receiving objects") {
        ProjectCloneStage::Receiving
    } else if line.starts_with("Resolving deltas") {
        ProjectCloneStage::Resolving
    } else if ["Updating files", "Checking out files", "Filtering content"]
        .iter()
        .any(|p| line.starts_with(p))
    {
        ProjectCloneStage::Checkout
    } else {
        return None;
    };
    static PERCENT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r":\s+(\d+)%\s+\((\d+)/(\d+)\)(?s:(.*))$").expect("valid pattern")
    });
    let Some(c) = PERCENT.captures(line) else {
        return Some(GitCloneProgressLine {
            stage,
            percent: None,
            detail: None,
        });
    };
    let tail = c.get(4).map_or("", |m| m.as_str()).trim_end();
    let tail = tail.strip_suffix(", done.").unwrap_or(tail).trim_end();
    if !tail.is_empty() && !tail.starts_with(',') {
        return Some(GitCloneProgressLine {
            stage,
            percent: None,
            detail: None,
        });
    }
    let detail = tail.strip_prefix(',').unwrap_or("").trim();
    Some(GitCloneProgressLine {
        stage,
        percent: Some(c[1].parse::<u128>().unwrap_or(u128::MAX).min(100) as u8),
        detail: (!detail.is_empty() && detail != "done.").then(|| detail.to_owned()),
    })
}

/// Git LFS reports filtering as checkout progress.
pub fn is_git_filter_progress_line(line: &str) -> bool {
    line.trim_start().starts_with("Filtering content")
}

/// Classify trusted Git diagnostics, excluding remote hook output (v1 gitFailureClassification.ts).
pub fn classify_git_clone_failure(stderr: &str) -> ProjectCloneFailureReason {
    static TRUSTED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:(?:fatal|error):|!\s|\s+!\s)").expect("valid pattern"));
    static SSH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)permission denied \((?:publickey|password|keyboard-interactive)|permission denied, please try again|host key verification failed").expect("valid pattern")
    });
    static AUTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)authentication failed|could not read username|could not read password|permission denied \([a-z-]+(?:,[a-z-]+)*\)|permission denied, please try again").expect("valid pattern")
    });
    static HOST_KEY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)host key verification failed").expect("valid pattern"));
    static UNREACHABLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)could not read from remote repository|does not appear to be a git repository|repository .+ not found").expect("valid pattern")
    });
    static EXISTS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)fatal: '[^']+' already exists|destination path .+ already exists")
            .expect("valid pattern")
    });
    let trusted = stderr
        .lines()
        .filter(|line| {
            TRUSTED.is_match(line) || (!line.starts_with("remote:") && SSH.is_match(line))
        })
        .collect::<Vec<_>>()
        .join("\n");
    if AUTH.is_match(&trusted) {
        ProjectCloneFailureReason::AuthenticationFailed
    } else if HOST_KEY.is_match(&trusted) {
        ProjectCloneFailureReason::HostKeyUnverified
    } else if UNREACHABLE.is_match(&trusted) {
        ProjectCloneFailureReason::RemoteUnreachable
    } else if EXISTS.is_match(&trusted) {
        ProjectCloneFailureReason::PathAlreadyExists
    } else {
        ProjectCloneFailureReason::CloneFailed
    }
}

/// Whether a failed clone may have left anything behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneEffect {
    /// Refused before anything was written: no folder made, no git started.
    None,
    /// Failed after the parent folder was made or git started: a partial clone may be on disk.
    Unknown,
}

/// v1 SourceControlRepositoryError for `cloneRepository`: `detail` is shown to the person.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct CloneError {
    pub detail: String,
    pub reason: ProjectCloneFailureReason,
    /// Set when git refused over SSH (authentication or host key), so an HTTPS retry may help.
    pub ssh_rejection: bool,
    pub effect: CloneEffect,
}

impl CloneError {
    /// A refusal before any effect.
    fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            reason: ProjectCloneFailureReason::CloneFailed,
            ssh_rejection: false,
            effect: CloneEffect::None,
        }
    }

    /// A failure after the first effect.
    fn unknown(detail: impl Into<String>) -> Self {
        Self {
            effect: CloneEffect::Unknown,
            ..Self::new(detail)
        }
    }

    fn with_reason(mut self, reason: ProjectCloneFailureReason) -> Self {
        self.reason = reason;
        self
    }

    fn with_effect(mut self, effect: CloneEffect) -> Self {
        self.effect = effect;
        self
    }
}

/// How long a clone may run; `None` = no deadline (v1's MCP handler passes `timeoutMs: null`,
/// apps/server/src/mcp/toolkits/project/handlers.ts:237).
#[derive(Clone, Default)]
pub struct CloneOptions {
    pub timeout: Option<Duration>,
    /// The git program; `None` = `git` on PATH (tests use a stub).
    pub git: Option<PathBuf>,
    pub on_progress: Option<std::sync::Arc<dyn Fn(GitCloneProgressLine) + Send + Sync>>,
}

impl std::fmt::Debug for CloneOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloneOptions")
            .field("timeout", &self.timeout)
            .field("git", &self.git)
            .field("on_progress", &self.on_progress.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneProtocol {
    Ssh,
    Https,
}

struct ParsedUrl {
    protocol: CloneProtocol,
    host: String,
    path: String,
    custom_port: bool,
    scp: bool,
}

static SCP_LIKE_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:[^@/\s]+@)?(\[[^\]@/\s]+\]|[^:/\s\[\]]+):(.+)$").expect("valid pattern")
});
static SSH_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ssh://(?:[^/\s]*@)?(\[[^\]@/\s]+\]|[^@:/\s]+)(:\d+)?/(.+)$")
        .expect("valid pattern")
});
static HTTPS_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^https?://(?:[^/\s]*@)?(\[[^\]@/\s]+\]|[^@:/\s]+)(:\d+)?/(.+)$")
        .expect("valid pattern")
});

/// v1 parseCloneUrl (cloneUrl.ts:10-33). The SCP form's `(?!\/)` lookahead is checked by hand (the
/// regex crate has no lookaround).
fn parse_clone_url(url: &str) -> Option<ParsedUrl> {
    let trimmed = url.trim();
    if let Some(c) = SSH_URL.captures(trimmed) {
        return Some(ParsedUrl {
            protocol: CloneProtocol::Ssh,
            host: c[1].to_owned(),
            path: c[3].to_owned(),
            custom_port: c.get(2).is_some(),
            scp: false,
        });
    }
    if let Some(c) = HTTPS_URL.captures(trimmed) {
        return Some(ParsedUrl {
            protocol: CloneProtocol::Https,
            host: c[1].to_owned(),
            path: c[3].to_owned(),
            custom_port: c.get(2).is_some(),
            scp: false,
        });
    }
    let c = SCP_LIKE_URL.captures(trimmed)?;
    if c[2].starts_with('/') {
        return None;
    }
    Some(ParsedUrl {
        protocol: CloneProtocol::Ssh,
        host: c[1].to_owned(),
        path: c[2].to_owned(),
        custom_port: false,
        scp: true,
    })
}

/// v1 cloneUrlProtocol (cloneUrl.ts:35-37).
pub fn clone_url_protocol(url: &str) -> Option<CloneProtocol> {
    parse_clone_url(url).map(|p| p.protocol)
}

/// ECMAScript `decodeURIComponent`: `None` for a malformed escape or invalid UTF-8 (v1 then gives up).
fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// ECMAScript `encodeURIComponent`.
fn percent_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// v1 cloneUrlForProtocol (cloneUrl.ts:44-75): the same repository over the other protocol, or `None`
/// when that cannot be done safely (custom port, an Azure path of another shape, a bad escape).
pub fn clone_url_for_protocol(url: &str, protocol: CloneProtocol) -> Option<String> {
    let parsed = parse_clone_url(url)?;
    if parsed.protocol == protocol {
        return Some(url.trim().to_owned());
    }
    if parsed.custom_port {
        return None;
    }
    let host_lower = parsed.host.to_lowercase();
    if parsed.protocol == CloneProtocol::Ssh && host_lower == "ssh.dev.azure.com" {
        let p: Vec<&str> = parsed.path.split('/').collect();
        return match p.as_slice() {
            ["v3", org, project, repo] if [org, project, repo].iter().all(valid_azure) => {
                Some(format!("https://dev.azure.com/{org}/{project}/_git/{repo}"))
            }
            _ => None,
        };
    }
    if parsed.protocol == CloneProtocol::Https && host_lower == "dev.azure.com" {
        let p: Vec<&str> = parsed.path.split('/').collect();
        return match p.as_slice() {
            [org, project, "_git", repo] if [org, project, repo].iter().all(valid_azure) => {
                Some(format!("git@ssh.dev.azure.com:v3/{org}/{project}/{repo}"))
            }
            _ => None,
        };
    }
    static BITBUCKET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:(?:alt)?ssh\.)?bitbucket\.org$").expect("valid pattern")
    });
    let host = if BITBUCKET.is_match(&parsed.host) {
        match protocol {
            CloneProtocol::Ssh => "ssh.bitbucket.org".to_owned(),
            CloneProtocol::Https => "bitbucket.org".to_owned(),
        }
    } else {
        parsed.host.clone()
    };
    match protocol {
        CloneProtocol::Ssh => Some(format!("git@{host}:{}", percent_decode(&parsed.path)?)),
        CloneProtocol::Https => {
            let path = if parsed.scp {
                parsed
                    .path
                    .split('/')
                    .map(percent_encode_component)
                    .collect::<Vec<_>>()
                    .join("/")
            } else {
                parsed.path.replace('#', "%23").replace('?', "%3F")
            };
            Some(format!("https://{host}/{path}"))
        }
    }
}

/// An Azure path segment: v1's `[^/?#]+`.
fn valid_azure(segment: &&&str) -> bool {
    !segment.is_empty() && !segment.contains(['?', '#'])
}

/// v1 redactRemoteUrl (SourceControlRepositoryService.ts:120-135): user, password and query removed
/// from a URL (a clone URL has no legitimate query; one is a token). Stricter than v1: the fragment goes too, since
/// it can carry a token as well. Not a URL: unchanged.
pub fn redact_remote_url(remote_url: &str) -> String {
    static URL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^([a-zA-Z][a-zA-Z0-9+.-]*://)(?:[^/?#]*@)?([^/?#]*)([^?#]*)(?:\?[^#]*)?(?:#.*)?$",
        )
        .expect("valid pattern")
    });
    match URL.captures(remote_url) {
        Some(c) => format!("{}{}{}", &c[1], &c[2], &c[3]),
        None => remote_url.to_owned(),
    }
}

/// v1 redactUrlCredentials (SourceControlRepositoryService.ts:138-149) for git's own text, made stricter and
/// parse-free. Each whitespace-delimited token that holds a URL scheme is cut twice:
/// 1. everything from the first `?` or `#` after that scheme to the end of the token goes (a query or fragment may
///    hold a token and may contain anything: slashes, quotes, further URLs);
/// 2. in what is left, everything between the first `://` and the last `@` goes, so no userinfo of any URL in the
///    token survives, also when several URLs are glued together.
///
/// Then the shared `goat2-secret-redaction` ruleset runs over the result so non-URL secrets in git stderr
/// (headers, tokens, CLI flags, etc.) are redacted too.
///
/// Rare tokens lose some harmless text that way (an `@` in a path); none keeps a credential.
pub fn redact_url_credentials(text: &str) -> String {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\S+").expect("valid pattern"));
    let stripped = TOKEN
        .replace_all(text, |c: &regex::Captures| redact_token(&c[0]))
        .into_owned();
    goat2_secret_redaction::redact_text(&stripped)
}

fn redact_token(token: &str) -> String {
    static SCHEME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)[a-z][a-z0-9+.-]*://").expect("valid pattern"));
    let Some(scheme) = SCHEME.find(token) else {
        return token.to_owned();
    };
    let cut = token[scheme.end()..]
        .find(['?', '#'])
        .map_or(token.len(), |i| scheme.end() + i);
    let kept = &token[..cut];
    match kept[scheme.end()..].rfind('@') {
        Some(at) => format!(
            "{}{}",
            &kept[..scheme.end()],
            &kept[scheme.end() + at + 1..]
        ),
        None => kept.to_owned(),
    }
}

/// v1 gitFailureClassification.ts:11-15: git refused over SSH (bad key or unknown host key).
fn is_ssh_rejection(stderr: &str) -> bool {
    static AUTH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)authentication failed|could not read Username|could not read Password|permission denied \([a-z-]+(?:,[a-z-]+)*\)|permission denied, please try again")
            .expect("valid pattern")
    });
    static HOST_KEY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)host key verification failed").expect("valid pattern"));
    AUTH.is_match(stderr) || HOST_KEY.is_match(stderr)
}

/// v1 normalizeDestinationPath (SourceControlRepositoryService.ts:246-258): trimmed, `~` expanded,
/// made absolute.
fn normalize_destination(raw: &str, home: Option<&Path>) -> Result<PathBuf, CloneError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CloneError::new("Choose a destination path before cloning."));
    }
    let expanded = match home {
        Some(home) if trimmed == "~" => home.to_path_buf(),
        Some(home) if trimmed.starts_with("~/") => home.join(&trimmed[2..]),
        _ => PathBuf::from(trimmed),
    };
    std::path::absolute(&expanded).map_err(|e| CloneError::new(e.to_string()))
}

/// v1 prepareDestination (SourceControlRepositoryService.ts:260-298), read-only part: an existing destination must
/// be an empty folder. `true` when the destination already exists.
fn check_destination(destination: &Path) -> Result<bool, CloneError> {
    match std::fs::read_dir(destination) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(
                    CloneError::new("Destination path already exists and is not empty.")
                        .with_reason(ProjectCloneFailureReason::DestinationNotEmpty),
                );
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            destination
                .parent()
                .ok_or_else(|| CloneError::new("Choose a destination path before cloning."))?;
            Ok(false)
        }
        Err(_) => Err(
            CloneError::new("Destination path already exists and is not a directory.")
                .with_reason(ProjectCloneFailureReason::DestinationNotDirectory),
        ),
    }
}

/// A destination's folder identity (device and inode) once its clone runs.
type FolderId = (u64, u64);

/// One held destination.
struct ClaimEntry {
    /// The destination as admitted; its key is recomputed from the disk at every check ([claim_key_of]).
    path: PathBuf,
    /// Set when execution has made or confirmed the folder: the folder git works in, whatever it is called later. A
    /// rename above it (say, the parent renamed and replaced by a symlink) changes its path, never this.
    running: Option<FolderId>,
}

/// Destinations admitted clones hold in this host, by claim id, so two keys never clone into one folder at once.
/// Two claims conflict when their keys match as the disk is now, or when a new destination is the very folder a
/// running clone works in.
static CLAIMED: LazyLock<std::sync::Mutex<std::collections::HashMap<u64, ClaimEntry>>> =
    LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
static NEXT_PERMIT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn claimed() -> std::sync::MutexGuard<'static, std::collections::HashMap<u64, ClaimEntry>> {
    CLAIMED.lock().unwrap_or_else(|p| p.into_inner())
}

/// The folder identity of an existing directory (symlinks followed); `None` when it does not exist or off Unix.
fn folder_id(path: &Path) -> Option<FolderId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Whether another held claim addresses the same folder as `destination`, judged by the disk as it is now and by
/// the folders running clones work in.
fn conflicts(
    claims: &std::collections::HashMap<u64, ClaimEntry>,
    own: Option<u64>,
    destination: &Path,
) -> bool {
    let key = claim_key_of(destination);
    let folder = folder_id(destination);
    claims.iter().any(|(id, other)| {
        Some(*id) != own
            && (claim_key_of(&other.path) == key || (folder.is_some() && other.running == folder))
    })
}

fn in_progress(destination: &Path) -> CloneError {
    CloneError::new(format!(
        "Another clone into {} is in progress.",
        destination.display()
    ))
    .with_reason(ProjectCloneFailureReason::CloneInProgress)
}

/// A held claim; dropping it frees the destination.
struct Claim(u64);

impl Drop for Claim {
    fn drop(&mut self) {
        claimed().remove(&self.0);
    }
}

/// An admitted clone: checked, nothing written yet, and its destination held exclusively in this host until the
/// permit is dropped, or until its execution has ended and git's process group is gone. Admission has no side effect
/// beyond that in-memory claim.
pub struct ClonePermit {
    destination: PathBuf,
    claim: std::sync::Arc<Claim>,
    remote_url: String,
    https_fallback: Option<String>,
}

/// Only the destination: the URLs may carry credentials.
impl std::fmt::Debug for ClonePermit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClonePermit")
            .field("destination", &self.destination)
            .finish_non_exhaustive()
    }
}

/// The claim key of a destination: the real path of its nearest existing ancestor (symlinks resolved) plus the rest
/// as written, so two spellings of one folder claim the same key. On macOS and Windows, whose volumes are usually
/// case-insensitive, the key is lowercased; a wrong match there only refuses an admission (no effect).
fn claim_key_of(destination: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = destination;
    let base = loop {
        if let Ok(real) = std::fs::canonicalize(at) {
            break real;
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                at = parent;
            }
            _ => break at.to_path_buf(),
        }
    };
    let mut key = base;
    for part in rest.iter().rev() {
        key.push(part);
    }
    if cfg!(any(target_os = "macos", windows)) {
        PathBuf::from(key.to_string_lossy().to_lowercase())
    } else {
        key
    }
}

impl ClonePermit {
    /// The absolute destination this permit holds.
    pub fn destination(&self) -> &Path {
        &self.destination
    }
}

/// After this long waiting for git's process group to be gone (helpers finishing a kernel write after SIGKILL), a
/// warning is logged; the wait, and the claim, continue until the group is gone.
const GROUP_EXIT_WARN: Duration = Duration::from_secs(30);

/// The destination folder as opened under the claims lock. git is started inside this very folder (Unix: `fchdir` to
/// the handle before exec) and clones into `.`, so no rename above it, before or after the spawn, can point git at
/// another folder than the one whose identity the claim pinned.
struct PinnedFolder {
    #[cfg(not(unix))]
    path: PathBuf,
    #[cfg(unix)]
    handle: std::fs::File,
}

impl PinnedFolder {
    /// Open the folder and read its identity from the handle itself.
    fn open(path: &Path) -> std::io::Result<(Self, Option<FolderId>)> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let handle = std::fs::File::open(path)?;
            let meta = handle.metadata()?;
            if !meta.is_dir() {
                return Err(std::io::Error::other(
                    "the destination is no longer a folder",
                ));
            }
            let id = (meta.dev(), meta.ino());
            Ok((Self { handle }, Some(id)))
        }
        #[cfg(not(unix))]
        Ok((
            Self {
                path: path.to_path_buf(),
            },
            None,
        ))
    }

    /// Make `command` start inside this folder.
    fn enter(&self, command: &mut std::process::Command) {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            use std::os::unix::process::CommandExt;
            let fd = self.handle.as_raw_fd();
            // SAFETY: fchdir is async-signal-safe; the handle outlives the spawn (it is borrowed for this call and
            // spawn returns only after exec or failure).
            unsafe {
                command.pre_exec(move || {
                    if libc::fchdir(fd) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        #[cfg(not(unix))]
        command.current_dir(&self.path);
    }
}

/// The running git and its helpers (one process group on Unix), and the claim on the destination. git is started with
/// `std::process`, so nothing reaps it behind our back: its pid, which is also the group id, stays pinned until
/// [settle_git] has killed the group. Every attempt ends in [settle_git], on success, failure, timeout or (from
/// `Drop`, on a detached thread) a cancelled clone, and the claim is released only after it.
struct GitProcess {
    child: Option<std::process::Child>,
    claim: std::sync::Arc<Claim>,
}

impl GitProcess {
    /// Stop the current attempt (see [settle_git]) and return git's exit status.
    async fn settle(&mut self, abort: bool) -> Option<std::process::ExitStatus> {
        let child = self.child.take()?;
        let claim = self.claim.clone();
        // The claim clone travels with the blocking work, so a cancel while this awaits still holds the destination
        // until the group is gone.
        tokio::task::spawn_blocking(move || {
            let status = settle_git(child, abort);
            drop(claim);
            status
        })
        .await
        .ok()
        .flatten()
    }
}

impl Drop for GitProcess {
    fn drop(&mut self) {
        let Some(child) = self.child.take() else {
            return;
        };
        let claim = self.claim.clone();
        // Cancelled mid-clone: stop on a thread of its own, holding the claim until the group is gone. If no thread
        // can start, stop here instead.
        let slot = std::sync::Arc::new(std::sync::Mutex::new(Some((child, claim))));
        let stop = {
            let slot = slot.clone();
            move || {
                let taken = slot.lock().unwrap_or_else(|p| p.into_inner()).take();
                if let Some((child, claim)) = taken {
                    settle_git(child, true);
                    drop(claim);
                }
            }
        };
        if std::thread::Builder::new()
            .name("goat2-clone-stop".to_owned())
            .spawn(stop)
            .is_err()
        {
            let taken = slot.lock().unwrap_or_else(|p| p.into_inner()).take();
            if let Some((child, claim)) = taken {
                settle_git(child, true);
                drop(claim);
            }
        }
    }
}

/// Block until git has exited, without reaping it: its pid (and so its process group id) stays reserved.
#[cfg(unix)]
fn wait_exited_unreaped(pid: i32) {
    loop {
        // SAFETY: waitid with WNOWAIT only reads the state of our own child; a zeroed siginfo_t is a valid buffer.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let r = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if r == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return;
        }
    }
}

/// Stop one git attempt, blocking. On Unix: SIGKILL the whole group while git is still unreaped (a zombie leader keeps
/// the group id from being reused, so the signal cannot reach anyone else), then reap git, then wait until the group
/// is gone. Once the leader is reaped the group id still cannot be reused while any helper of it remains, so polling
/// with signal 0 (harmless whoever it reaches) shows when the last helper is gone. It fails closed: the wait (and so
/// the claim) lasts until the group is gone, with a warning after [GROUP_EXIT_WARN]. Off Unix: kill git when aborting,
/// then wait for it; its descendants are not tracked yet (Windows job objects come with the Windows checks, later).
fn settle_git(child: std::process::Child, abort: bool) -> Option<std::process::ExitStatus> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        let _ = abort;
        let pid = i32::try_from(child.id()).ok()?;
        let mut raw = 0;
        // SAFETY: plain syscalls on our own unreaped child and its process group.
        let reaped = unsafe {
            libc::kill(-pid, libc::SIGKILL);
            loop {
                let r = libc::waitpid(pid, &mut raw, 0);
                if r == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                break r == pid;
            }
        };
        let started = std::time::Instant::now();
        let mut warned = false;
        let mut pause = Duration::from_millis(5);
        loop {
            // SAFETY: signal 0 delivers nothing; it only asks whether the group still has members.
            let gone = unsafe { libc::kill(-pid, 0) } == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
            if gone {
                break;
            }
            if !warned && started.elapsed() >= GROUP_EXIT_WARN {
                warned = true;
                tracing::warn!(
                    pid,
                    "clone helpers still running after SIGKILL; the destination stays held until they are gone"
                );
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(200));
        }
        drop(child);
        reaped.then(|| std::process::ExitStatus::from_raw(raw))
    }
    #[cfg(not(unix))]
    {
        let mut child = child;
        if abort {
            let _ = child.kill();
        }
        child.wait().ok()
    }
}

/// Read git's stderr to its end, blocking: the redacted tail and the raw text (bounded) for the SSH check.
fn read_stderr(
    mut stderr: std::process::ChildStderr,
    callback: Option<std::sync::Arc<dyn Fn(GitCloneProgressLine) + Send + Sync>>,
) -> (Vec<String>, String) {
    use std::io::Read;
    let mut tail = Vec::new();
    let mut all = String::new();
    let mut pending = Vec::new();
    let mut bytes = [0u8; 4096];
    let mut consume = |piece: &[u8]| {
        let line = String::from_utf8_lossy(piece);
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        if let Some(mut progress) = parse_git_clone_progress_line(line) {
            progress.detail = progress.detail.map(|s| redact_url_credentials(&s));
            if let Some(callback) = &callback {
                callback(progress);
            }
            return;
        }
        if line.starts_with("Cloning into") || is_progress(line) {
            return;
        }
        if all.len() < 64 * 1024 {
            let available = (64 * 1024 - all.len()).min(line.len());
            let mut end = available;
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            all.push_str(&line[..end]);
            if all.len() < 64 * 1024 {
                all.push('\n');
            }
        }
        tail.push(redact_url_credentials(line));
        if tail.len() > STDERR_TAIL {
            tail.remove(0);
        }
    };
    loop {
        match stderr.read(&mut bytes) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                for &byte in &bytes[..n] {
                    if byte == b'\r' || byte == b'\n' {
                        consume(&pending);
                        pending.clear();
                    } else if pending.len() < 64 * 1024 {
                        pending.push(byte);
                    }
                }
            }
        }
    }
    consume(&pending);
    (tail, all)
}

/// Wait until git has exited, leaving it unreaped on Unix.
async fn git_exited(process: &mut GitProcess) {
    #[cfg(unix)]
    {
        let Some(pid) = process
            .child
            .as_ref()
            .and_then(|c| i32::try_from(c.id()).ok())
        else {
            return;
        };
        let _ = tokio::task::spawn_blocking(move || wait_exited_unreaped(pid)).await;
    }
    #[cfg(not(unix))]
    loop {
        match process.child.as_mut().map(|c| c.try_wait()) {
            Some(Ok(None)) => tokio::time::sleep(Duration::from_millis(50)).await,
            _ => return,
        }
    }
}

/// One `git clone` (v1 runClone, SourceControlRepositoryService.ts:366-448). git's stderr is read on a blocking
/// thread while git runs; when git exits (or the timeout hits) the attempt is settled ([settle_git]): the group is
/// killed, which also closes stderr copies held by helpers, so the read ends. The attempt has fully stopped before
/// this returns.
async fn run_clone(
    folder: &PinnedFolder,
    clone_url: &str,
    options: &CloneOptions,
    process: &mut GitProcess,
    mut cancel: Option<&mut tokio::sync::watch::Receiver<bool>>,
) -> Result<(), CloneError> {
    static QUERY_AFTER_HOST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^([a-z][a-z0-9+.-]*://[^/?#]+)\?").expect("valid pattern")
    });
    // Git misreads @ in a pathless URL's query as userinfo (v1 :389).
    let normalized = QUERY_AFTER_HOST.replace(clone_url, "$1/?").into_owned();
    if cancel.as_ref().is_some_and(|rx| *rx.borrow()) {
        return Err(CloneError::unknown("The clone was cancelled.")
            .with_reason(ProjectCloneFailureReason::Cancelled));
    }
    // A previous attempt (the SSH try before the HTTPS retry) is fully stopped first.
    process.settle(true).await;
    let program = options.git.clone().unwrap_or_else(|| PathBuf::from("git"));
    let mut command = std::process::Command::new(program);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    // git runs inside the pinned folder and clones into it as `.` (an existing empty folder, as v1 allows).
    folder.enter(&mut command);
    command
        .args([
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "protocol.fd.allow=never",
        ])
        .arg("clone")
        .arg("--progress")
        .arg("--")
        .arg(&normalized)
        .arg(".")
        .envs(CLONE_ENV)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().map_err(|e| {
        let reason = if e.kind() == std::io::ErrorKind::NotFound {
            ProjectCloneFailureReason::GitUnavailable
        } else {
            ProjectCloneFailureReason::CloneFailed
        };
        CloneError::new(format!("git could not start: {e}")).with_reason(reason)
    })?;
    let stderr = child.stderr.take().expect("stderr is piped");
    process.child = Some(child);
    let callback = options.on_progress.clone();
    let reader = tokio::task::spawn_blocking(move || read_stderr(stderr, callback));
    let wait = async {
        match options.timeout {
            Some(limit) => tokio::time::timeout(limit, git_exited(process))
                .await
                .is_err(),
            None => {
                git_exited(process).await;
                false
            }
        }
    };
    let outcome = tokio::select! {
        biased;
        timed_out = wait => if timed_out { Some(ProjectCloneFailureReason::Timeout) } else { None },
        _ = async {
            if let Some(rx) = cancel.as_mut() {
                loop {
                    if *rx.borrow() { return; }
                    if rx.changed().await.is_err() { break; }
                }
            }
            std::future::pending::<()>().await
        } => Some(ProjectCloneFailureReason::Cancelled),
    };
    let status = process.settle(outcome.is_some()).await;
    if status.is_some_and(|s| s.success()) {
        return Ok(());
    }
    if let Some(reason) = outcome {
        let detail = if reason == ProjectCloneFailureReason::Cancelled {
            "The clone was cancelled.".to_owned()
        } else {
            format!(
                "The clone timed out after {}s.",
                options.timeout.unwrap_or_default().as_secs()
            )
        };
        return Err(CloneError::unknown(detail).with_reason(reason));
    }
    // The group is gone, so stderr has closed unless a helper left the group; do not wait on such a helper forever.
    let (tail, all) = tokio::time::timeout(Duration::from_secs(5), reader)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    if status.is_some_and(|s| s.success()) {
        return Ok(());
    }
    Err(CloneError {
        detail: if tail.is_empty() {
            "The repository could not be cloned.".to_owned()
        } else {
            tail.join(" ")
        },
        ssh_rejection: is_ssh_rejection(&all),
        reason: classify_git_clone_failure(&all),
        effect: CloneEffect::Unknown,
    })
}

/// Git's progress counters (`Receiving objects:  12% (...)` and the like).
fn is_progress(line: &str) -> bool {
    static PROGRESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:remote: )?[A-Za-z][A-Za-z ]+:\s+\d+% \(").expect("valid pattern")
    });
    PROGRESS.is_match(line)
}

/// Admit a clone without any side effect (P5-M admits before it answers with an operation handle): the
/// destination is resolved and checked read-only, the URL is required, and the destination is claimed in this host.
/// Every error is `CloneEffect::None`. A second admission for the same destination while a permit holds it is refused.
pub fn admit_clone(
    input: &ProjectCloneInput,
    home: Option<&Path>,
) -> Result<ClonePermit, CloneError> {
    let destination = normalize_destination(input.destination_path.as_str(), home)?;
    check_destination(&destination)?;
    let remote_url = input
        .remote_url
        .as_ref()
        .map(|u| u.as_str().trim().to_owned())
        .filter(|u| !u.is_empty());
    let remote_url = match remote_url {
        Some(url) => url,
        None if input.provider.is_some() && input.repository.is_some() => {
            return Err(CloneError::new(
                "Looking up a repository by provider and name needs the forge module, which is not in this build yet; pass its clone URL instead.",
            ));
        }
        None => {
            return Err(
                CloneError::new("Enter a repository path or clone URL before cloning.")
                    .with_reason(ProjectCloneFailureReason::InvalidUrl),
            );
        }
    };
    let id = NEXT_PERMIT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    {
        let mut claims = claimed();
        if conflicts(&claims, None, &destination) {
            return Err(in_progress(&destination));
        }
        claims.insert(
            id,
            ClaimEntry {
                path: destination.clone(),
                running: None,
            },
        );
    }
    let claim = std::sync::Arc::new(Claim(id));
    let explicit_ssh = matches!(input.protocol, Some(SourceControlCloneProtocol::Ssh));
    let https_fallback = (!explicit_ssh
        && clone_url_protocol(&remote_url) == Some(CloneProtocol::Ssh))
    .then(|| clone_url_for_protocol(&remote_url, CloneProtocol::Https))
    .flatten();
    Ok(ClonePermit {
        destination,
        claim,
        remote_url,
        https_fallback,
    })
}

/// Run an admitted clone (v1 cloneRepository, SourceControlRepositoryService.ts:450-483). The destination is checked
/// again first (it may have changed since admission): a refusal there is `CloneEffect::None`. After that the parent
/// folder is made and git runs, so any failure is `CloneEffect::Unknown`; the destination is never deleted (v1
/// `discardClone` is separate). An SSH URL that git refuses (authentication or host key) is tried once over HTTPS,
/// unless SSH was asked for (v1 httpsFallbackUrl, :175-184).
pub async fn execute_admitted_clone(
    permit: ClonePermit,
    options: CloneOptions,
) -> Result<ProjectCloneResult, CloneError> {
    execute_admitted_clone_with_cancel(permit, options, None)
        .await
        .map(|(result, _)| result)
        .map_err(|(error, _)| error)
}

pub async fn execute_admitted_clone_with_cancel(
    permit: ClonePermit,
    options: CloneOptions,
    mut cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<(ProjectCloneResult, bool), (CloneError, bool)> {
    let mut created = false;
    let result = execute_clone_inner(permit, options, &mut cancel, &mut created).await;
    result
        .map(|result| (result, created))
        .map_err(|error| (error, created))
}

pub(crate) async fn execute_ws_clone_with_cleanup(
    permit: ClonePermit,
    options: CloneOptions,
    cancel: tokio::sync::watch::Receiver<bool>,
    roots: Vec<PathBuf>,
    data: PathBuf,
    named: PathBuf,
) -> Result<(ProjectCloneResult, bool), (CloneError, bool)> {
    let claim = permit.claim.clone();
    let destination = permit.destination.clone();
    let result = execute_admitted_clone_with_cancel(permit, options, Some(cancel)).await;
    if let Err((error, created)) = &result
        && error.effect != CloneEffect::None
    {
        let expected = claimed().get(&claim.0).and_then(|entry| entry.running);
        let created = *created;
        let cleanup = tokio::task::spawn_blocking(move || {
            let _claim = claim;
            discard_pinned_partial_clone(&destination, created, &roots, &data, &named, expected)
        })
        .await;
        if !matches!(cleanup, Ok(Ok(()))) {
            tracing::warn!("Could not clean up partial clone");
        }
    }
    result
}

async fn execute_clone_inner(
    permit: ClonePermit,
    options: CloneOptions,
    cancel: &mut Option<tokio::sync::watch::Receiver<bool>>,
    created: &mut bool,
) -> Result<ProjectCloneResult, CloneError> {
    let ClonePermit {
        destination,
        claim,
        remote_url,
        https_fallback,
    } = permit;
    let folder = {
        // Under the claims lock: recheck against the other claims as the disk is now, make the destination folder,
        // open it and pin the opened folder's identity, so no later spelling of it (a rename above it included) is
        // admitted, and git later works in exactly that folder.
        let mut claims = claimed();
        if conflicts(&claims, Some(claim.0), &destination) {
            return Err(in_progress(&destination));
        }
        let existed = check_destination(&destination)?;
        if !existed {
            let parent = destination
                .parent()
                .ok_or_else(|| CloneError::new("Choose a destination path before cloning."))?;
            std::fs::create_dir_all(parent).map_err(|e| CloneError::unknown(e.to_string()))?;
            std::fs::create_dir(&destination).map_err(|e| CloneError::unknown(e.to_string()))?;
            *created = true;
        }
        let effect = if existed {
            CloneEffect::None
        } else {
            CloneEffect::Unknown
        };
        let (folder, running) = PinnedFolder::open(&destination)
            .map_err(|e| CloneError::new(e.to_string()).with_effect(effect))?;
        if running.is_some()
            && claims
                .iter()
                .any(|(id, other)| *id != claim.0 && other.running == running)
        {
            return Err(in_progress(&destination).with_effect(effect));
        }
        if let Some(entry) = claims.get_mut(&claim.0) {
            entry.running = running;
        }
        folder
    };
    // The process guard owns the claim from here: whether this ends normally or is cancelled, the destination is
    // released only once git's group is gone.
    let mut process = GitProcess { child: None, claim };
    let cloned_url = match run_clone(
        &folder,
        &remote_url,
        &options,
        &mut process,
        cancel.as_mut(),
    )
    .await
    {
        Ok(()) => remote_url.clone(),
        Err(ssh_error) if ssh_error.ssh_rejection && https_fallback.is_some() => {
            let https = https_fallback.clone().expect("checked above");
            match run_clone(&folder, &https, &options, &mut process, cancel.as_mut()).await {
                Ok(()) => https,
                Err(https_error) => {
                    return Err(CloneError::unknown(format!(
                        "{} Cloning over HTTPS instead also failed: {}",
                        ssh_error.detail, https_error.detail
                    ))
                    .with_reason(https_error.reason));
                }
            }
        }
        Err(error) => return Err(error.with_effect(CloneEffect::Unknown)),
    };
    drop(process);
    let text = |s: String| {
        ProjectText::parse(&s).map_err(|_| CloneError::unknown("Invalid clone result."))
    };
    Ok(ProjectCloneResult {
        cwd: text(destination.to_string_lossy().into_owned())?,
        remote_url: text(redact_remote_url(&cloned_url))?,
        repository: None,
    })
}

/// Admit and run in one call (v1 cloneRepository).
pub async fn clone_repository(
    input: &ProjectCloneInput,
    home: Option<&Path>,
    options: CloneOptions,
) -> Result<ProjectCloneResult, CloneError> {
    execute_admitted_clone(admit_clone(input, home)?, options).await
}

/// A URL accepted from the clone UI, with credentials removed for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedWsCloneUrl {
    pub clone_url: String,
    pub redacted_url: String,
    pub repo_name: String,
}

pub fn validate_and_normalize_ws_clone_url(
    raw: &str,
    protocol: Option<SourceControlCloneProtocol>,
) -> Result<NormalizedWsCloneUrl, CloneError> {
    let invalid = || {
        CloneError::new("Invalid repository URL.")
            .with_reason(ProjectCloneFailureReason::InvalidUrl)
    };
    if raw.is_empty()
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        || raw.starts_with('-')
        || raw.contains("::")
        || raw.contains('\\')
    {
        return Err(invalid());
    }
    let allowed_segment = |s: &str| {
        !s.is_empty()
            && !s.starts_with('-')
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    };
    let (clone_url, path) = if raw.contains("://") {
        let url = url::Url::parse(raw).map_err(|_| invalid())?;
        let scheme = url.scheme();
        if !matches!(scheme, "http" | "https" | "ssh" | "file") {
            return Err(invalid());
        }
        // Examine the original path before URL normalization can erase dot segments.
        let authority_and_path = raw.split_once("://").ok_or_else(invalid)?.1;
        let raw_path = authority_and_path
            .find('/')
            .map(|i| &authority_and_path[i..])
            .ok_or_else(invalid)?;
        let raw_path = raw_path.split(['?', '#']).next().unwrap_or("");
        let decoded = percent_decode(raw_path).ok_or_else(invalid)?;
        if decoded.contains('\\')
            || decoded.chars().any(char::is_control)
            || decoded.split('/').any(|p| p == "." || p == "..")
            || decoded.trim_matches('/').is_empty()
        {
            return Err(invalid());
        }
        if scheme == "file" {
            if !authority_and_path.starts_with('/')
                || url.host_str().is_some()
                || !decoded.starts_with('/')
                || decoded.starts_with("/-")
            {
                return Err(invalid());
            }
        } else {
            let host = url
                .host_str()
                .filter(|h| !h.is_empty() && !h.starts_with('-'))
                .ok_or_else(invalid)?;
            let _ = host;
            if scheme == "ssh"
                && percent_decode(url.username())
                    .ok_or_else(invalid)?
                    .starts_with('-')
            {
                return Err(invalid());
            }
        }
        (raw.to_owned(), decoded)
    } else if let Some((authority, path)) = raw.split_once(':') {
        let (user, host) = authority.split_once('@').ok_or_else(invalid)?;
        if !allowed_segment(user)
            || !allowed_segment(host)
            || host.contains("..")
            || path.starts_with('/')
            || path.starts_with('-')
            || path.contains("..")
            || path.split('/').any(|s| !allowed_segment(s))
        {
            return Err(invalid());
        }
        (raw.to_owned(), path.to_owned())
    } else {
        let parts: Vec<_> = raw.split('/').collect();
        if parts.len() != 2 || !parts.iter().all(|s| allowed_segment(s)) {
            return Err(invalid());
        }
        let repo = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
        if repo.is_empty() {
            return Err(invalid());
        }
        let url = if matches!(protocol, Some(SourceControlCloneProtocol::Ssh)) {
            format!("git@github.com:{}/{repo}.git", parts[0])
        } else {
            format!("https://github.com/{}/{repo}.git", parts[0])
        };
        (url, parts[1].to_owned())
    };
    let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let name = name.strip_suffix(".git").unwrap_or(name);
    if name.is_empty() {
        return Err(invalid());
    }
    Ok(NormalizedWsCloneUrl {
        redacted_url: redact_remote_url(&clone_url),
        clone_url,
        repo_name: name.to_owned(),
    })
}

/// Canonicalize the closest existing ancestor without accepting missing symlinks or traversal.
pub fn canonicalize_with_nonexistent_tail(path: &Path) -> Result<PathBuf, String> {
    use std::path::Component;
    if !path.is_absolute()
        || path
            .to_string_lossy()
            .split('/')
            .any(|part| part == "." || part == "..")
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err("Path must be absolute and contain no traversal.".into());
    }
    let mut ancestor = path;
    let mut tail = Vec::new();
    loop {
        match std::fs::symlink_metadata(ancestor) {
            Ok(_) => {
                let mut result = std::fs::canonicalize(ancestor).map_err(|e| e.to_string())?;
                for part in tail.iter().rev() {
                    result.push(part);
                }
                return Ok(result);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tail.push(
                    ancestor
                        .file_name()
                        .ok_or_else(|| "No existing ancestor.".to_owned())?
                        .to_os_string(),
                );
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| "No existing ancestor.".to_owned())?;
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

pub fn default_clone_allowed_roots(
    named_projects_root: &Path,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots = vec![named_projects_root.to_path_buf()];
    if let Some(home) = home
        && !roots.iter().any(|r| r == home)
    {
        roots.push(home.to_path_buf());
    }
    roots
}

pub(crate) const CASE_INSENSITIVE_PATHS: bool = cfg!(any(target_os = "macos", windows));

fn component_equal(a: &std::ffi::OsStr, b: &std::ffi::OsStr, insensitive: bool) -> bool {
    if insensitive {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

pub(crate) fn path_components_equal(a: &Path, b: &Path, insensitive: bool) -> bool {
    let a: Vec<_> = a.components().collect();
    let b: Vec<_> = b.components().collect();
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(a, b)| component_equal(a.as_os_str(), b.as_os_str(), insensitive))
}

fn path_is_same_or_within(dest: &Path, root: &Path, insensitive: bool) -> bool {
    let mut d = dest.components();
    root.components().all(|r| {
        d.next()
            .is_some_and(|c| component_equal(c.as_os_str(), r.as_os_str(), insensitive))
    })
}

fn path_is_strictly_within(dest: &Path, root: &Path, insensitive: bool) -> bool {
    path_is_same_or_within(dest, root, insensitive)
        && !path_components_equal(dest, root, insensitive)
}

fn resolve_case_conflicting_existing_path(
    path: &Path,
    insensitive: bool,
) -> std::io::Result<PathBuf> {
    if !insensitive {
        return Ok(path.to_path_buf());
    }
    let mut result = PathBuf::new();
    for component in path.components() {
        if let std::path::Component::Normal(name) = component {
            let exact = result.join(name);
            if std::fs::symlink_metadata(&exact).is_ok() {
                result = exact;
                continue;
            }
            match std::fs::read_dir(&result) {
                Ok(entries) => {
                    let mut found = None;
                    for entry in entries {
                        let entry = entry?;
                        if component_equal(&entry.file_name(), name, true) {
                            found = Some(entry.path());
                            break;
                        }
                    }
                    result = found.unwrap_or(exact);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    result = exact
                }
                Err(e) => return Err(e),
            }
        } else {
            result.push(component.as_os_str());
        }
    }
    Ok(result)
}

fn canonicalize_for_policy(path: &Path, insensitive: bool) -> Result<PathBuf, String> {
    let resolved =
        resolve_case_conflicting_existing_path(path, insensitive).map_err(|e| e.to_string())?;
    canonicalize_with_nonexistent_tail(&resolved)
}

pub fn validate_ws_clone_destination(
    raw: &str,
    home: Option<&Path>,
    allowed_roots: &[PathBuf],
    data_dir: &Path,
    named_projects_root: &Path,
) -> Result<PathBuf, CloneError> {
    validate_ws_clone_destination_with_policy(
        raw,
        home,
        allowed_roots,
        data_dir,
        named_projects_root,
        CASE_INSENSITIVE_PATHS,
    )
}

pub(crate) fn validate_ws_clone_destination_with_policy(
    raw: &str,
    home: Option<&Path>,
    allowed_roots: &[PathBuf],
    data_dir: &Path,
    named_projects_root: &Path,
    insensitive: bool,
) -> Result<PathBuf, CloneError> {
    let dest = validate_clone_path_with_policy(
        raw,
        home,
        allowed_roots,
        data_dir,
        named_projects_root,
        insensitive,
    )?;
    check_destination(&dest)?;
    Ok(dest)
}

pub(crate) fn validate_clone_path(
    raw: &str,
    home: Option<&Path>,
    allowed_roots: &[PathBuf],
    data_dir: &Path,
    named_projects_root: &Path,
) -> Result<PathBuf, CloneError> {
    validate_clone_path_with_policy(
        raw,
        home,
        allowed_roots,
        data_dir,
        named_projects_root,
        CASE_INSENSITIVE_PATHS,
    )
}

fn validate_clone_path_with_policy(
    raw: &str,
    home: Option<&Path>,
    allowed_roots: &[PathBuf],
    data_dir: &Path,
    named_projects_root: &Path,
    insensitive: bool,
) -> Result<PathBuf, CloneError> {
    let allowed = allowed_roots
        .iter()
        .map(|root| root.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let invalid = || {
        CloneError::new(format!("Destination is not permitted. Allowed roots: {allowed}. Within hidden home and Library folders, use an explicit allowed root or the projects folder; host data outside the projects folder is excluded."))
            .with_reason(ProjectCloneFailureReason::DestinationOutsideAllowedRoots)
    };
    if raw.trim().is_empty() || raw.chars().any(char::is_control) || raw.starts_with('-') {
        return Err(invalid());
    }
    let path = if raw == "~" {
        home.ok_or_else(invalid)?.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.ok_or_else(invalid)?.join(rest)
    } else {
        PathBuf::from(raw)
    };
    if !path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::CurDir
            )
        })
        || std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink())
    {
        return Err(invalid());
    }
    let dest = canonicalize_for_policy(&path, insensitive).map_err(|_| invalid())?;
    let mut permitted = false;
    let mut canonical_roots = Vec::new();
    for root in allowed_roots {
        let root = canonicalize_for_policy(root, insensitive).map_err(|_| invalid())?;
        permitted |= path_is_strictly_within(&dest, &root, insensitive);
        canonical_roots.push(root);
    }
    let data = canonicalize_for_policy(data_dir, insensitive).map_err(|_| invalid())?;
    let named = canonicalize_for_policy(named_projects_root, insensitive).map_err(|_| invalid())?;
    if !permitted
        || (path_is_same_or_within(&dest, &data, insensitive)
            && !path_is_strictly_within(&dest, &named, insensitive))
    {
        return Err(invalid());
    }
    if let Some(home) = home {
        let home = canonicalize_for_policy(home, insensitive).map_err(|_| invalid())?;
        if path_is_strictly_within(&dest, &home, insensitive) {
            let first = dest
                .components()
                .nth(home.components().count())
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .unwrap_or_default();
            let hidden = first.starts_with('.') || first.eq_ignore_ascii_case("library");
            let explicit = canonical_roots.iter().any(|root| {
                path_is_strictly_within(root, &home, insensitive)
                    && path_is_strictly_within(&dest, root, insensitive)
            });
            if hidden && !path_is_strictly_within(&dest, &named, insensitive) && !explicit {
                return Err(invalid());
            }
        }
    }
    Ok(dest)
}

/// Explicitly discard only a clone-owned folder or contents, after validating its path again.
pub fn discard_partial_clone(
    destination: &Path,
    created_by_clone: bool,
    allowed_roots: &[PathBuf],
    data_dir: &Path,
    named_projects_root: &Path,
) -> Result<(), CloneError> {
    discard_pinned_partial_clone(
        destination,
        created_by_clone,
        allowed_roots,
        data_dir,
        named_projects_root,
        None,
    )
}

fn discard_pinned_partial_clone(
    destination: &Path,
    created_by_clone: bool,
    allowed_roots: &[PathBuf],
    data_dir: &Path,
    named_projects_root: &Path,
    expected: Option<FolderId>,
) -> Result<(), CloneError> {
    let raw = destination
        .to_str()
        .ok_or_else(|| CloneError::new("Invalid destination."))?;
    let path = validate_clone_path(raw, None, allowed_roots, data_dir, named_projects_root)?;
    if expected.is_some() && path.exists() && folder_id(&path) != expected {
        return Err(CloneError::new(
            "Refusing to remove a replaced clone destination.",
        ));
    }
    let entries = match std::fs::read_dir(&path) {
        Ok(entries) => entries
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| CloneError::new(e.to_string()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            return Err(CloneError::new(e.to_string())
                .with_reason(ProjectCloneFailureReason::DestinationNotDirectory));
        }
    };
    if !entries.is_empty() && !entries.iter().any(|e| e.file_name() == ".git") {
        return Err(CloneError::new("Refusing to remove unrelated files.")
            .with_reason(ProjectCloneFailureReason::DestinationNotEmpty));
    }
    let remove = || -> std::io::Result<()> {
        if created_by_clone {
            std::fs::remove_dir_all(&path)
        } else {
            for entry in std::fs::read_dir(&path)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    std::fs::remove_dir_all(entry.path())?;
                } else {
                    std::fs::remove_file(entry.path())?;
                }
            }
            Ok(())
        }
    };
    for attempt in 0..5 {
        match remove() {
            Ok(()) => {
                #[cfg(test)]
                super::clone_race_tests::pause_at(&path, "cleanup");
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) if attempt == 4 => return Err(CloneError::new(e.to_string())),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod redaction_tests {
    use super::{
        classify_git_clone_failure, is_git_filter_progress_line, parse_git_clone_progress_line,
        redact_remote_url, redact_url_credentials,
    };
    use goat2_contracts::{ProjectCloneFailureReason as Reason, ProjectCloneStage as Stage};

    #[test]
    fn progress_lines_follow_git_stages_and_trim_done() {
        for (line, stage) in [
            ("remote: Enumerating objects: 2, done.", Stage::Counting),
            (
                "Receiving objects: 101% (2/2), 1 MiB | 1 MiB/s, done.",
                Stage::Receiving,
            ),
            ("Resolving deltas: 50% (1/2)", Stage::Resolving),
            ("Filtering content: 10% (1/10)", Stage::Checkout),
        ] {
            assert_eq!(parse_git_clone_progress_line(line).unwrap().stage, stage);
        }
        let progress =
            parse_git_clone_progress_line("Receiving objects: 101% (2/2), 1 MiB | 1 MiB/s, done.")
                .unwrap();
        assert_eq!(progress.percent, Some(100));
        assert_eq!(progress.detail.as_deref(), Some("1 MiB | 1 MiB/s"));
        assert!(is_git_filter_progress_line(" Filtering content: 1%"));
        assert!(parse_git_clone_progress_line("remote: unrelated").is_none());
    }

    #[test]
    fn classification_ignores_remote_hook_diagnostics() {
        for (text, reason) in [
            ("fatal: Authentication failed", Reason::AuthenticationFailed),
            ("Host key verification failed", Reason::HostKeyUnverified),
            (
                "fatal: Could not read from remote repository",
                Reason::RemoteUnreachable,
            ),
            (
                "fatal: destination path 'x' already exists",
                Reason::PathAlreadyExists,
            ),
            ("remote: fatal: Authentication failed", Reason::CloneFailed),
        ] {
            assert_eq!(classify_git_clone_failure(text), reason);
        }
    }

    #[test]
    fn redact_url_credentials_applies_shared_ruleset_alongside_url_stripping() {
        assert_eq!(
            redact_url_credentials("Authorization: Bearer secret-token-12345"),
            "Authorization: [REDACTED]"
        );
        assert_eq!(
            redact_url_credentials("remote: Authorization: Bearer secret-token-12345"),
            "remote: Authorization: Bearer [REDACTED]"
        );
        assert_eq!(
            redact_url_credentials(
                "fatal: token ghp_0123456789abcdefghij on 'https://u:p@h.com/o/r?t=1'"
            ),
            "fatal: token [REDACTED] on 'https://h.com/o/r"
        );
        assert_eq!(
            redact_url_credentials("helper --auth-token=secret123456 failed"),
            "helper --auth-token=[REDACTED] failed"
        );
        // Benign repository names (e.g. `sk-learn-...`) are never mangled by `redact_remote_url`.
        assert_eq!(
            redact_remote_url("https://u:p@github.com/o/sk-learn-something-long.git?token=secret"),
            "https://github.com/o/sk-learn-something-long.git"
        );
        assert_eq!(
            redact_remote_url("https://github.com/o/r.git"),
            "https://github.com/o/r.git"
        );
        assert_eq!(
            redact_remote_url("git@github.com:o/r.git"),
            "git@github.com:o/r.git"
        );
    }
}

#[cfg(all(test, unix))]
mod cleanup_identity_tests {
    use super::*;

    #[test]
    fn cleanup_refuses_a_replaced_destination() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("clone");
        std::fs::create_dir(&path).unwrap();
        let expected = folder_id(&path);
        std::fs::rename(&path, tmp.path().join("old")).unwrap();
        std::fs::create_dir_all(path.join(".git")).unwrap();
        std::fs::write(path.join("keep"), "keep").unwrap();
        let roots = vec![tmp.path().to_path_buf()];
        assert!(
            discard_pinned_partial_clone(
                &path,
                true,
                &roots,
                &tmp.path().join("data"),
                &tmp.path().join("data/projects"),
                expected
            )
            .is_err()
        );
        assert!(path.join("keep").exists());
    }
}
