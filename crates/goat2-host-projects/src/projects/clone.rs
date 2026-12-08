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

/// v1 CLONE_ENV (SourceControlRepositoryService.ts:82-88) + `worktree/git.rs` NON_INTERACTIVE_ENV:
/// piped progress at once, no credential/askpass prompt that would hang without a terminal,
/// English messages.
const CLONE_ENV: [(&str, &str); 7] = [
    ("GCM_INTERACTIVE", "never"),
    ("GIT_ASKPASS", ""),
    ("GIT_PROGRESS_DELAY", "0"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("LANGUAGE", "C"),
    ("SSH_ASKPASS", ""),
    ("SSH_ASKPASS_REQUIRE", "never"),
];
/// Inherited Git repository selectors that would redirect `git clone` away from the pinned
/// destination folder (matching `worktree/git.rs` and `projects/named.rs`).
const REPOSITORY_SELECTORS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_QUARANTINE_PATH",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];
/// Default stderr-silence stall timeout for `git clone`. Active clones that emit progress reset
/// this deadline; wedged/silent clones abort cleanly and release the `CLAIMED` permit.
pub const DEFAULT_CLONE_STALL_TIMEOUT: Duration = Duration::from_secs(180);
/// Non-progress stderr lines kept for the failure text (v1 :373-376).
const STDERR_TAIL: usize = 4;

fn should_scrub_clone_env_key(key: &std::ffi::OsStr) -> bool {
    let text = key.to_string_lossy();
    CLONE_ENV
        .iter()
        .any(|(name, _)| text.eq_ignore_ascii_case(name))
        || REPOSITORY_SELECTORS
            .iter()
            .any(|name| text.eq_ignore_ascii_case(name))
        || goat2_engine_api::process::is_host_runtime_env_key(&text)
        || text
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("GOAT2_"))
        || text.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
}

fn build_clone_env(
    inherited: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let mut env: Vec<(std::ffi::OsString, std::ffi::OsString)> = inherited
        .into_iter()
        .filter(|(key, _)| !should_scrub_clone_env_key(key))
        .collect();
    for (name, value) in CLONE_ENV {
        env.push((
            std::ffi::OsString::from(name),
            std::ffi::OsString::from(value),
        ));
    }
    env
}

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
    /// Structured redacted notice when cleanup could not remove a partial clone staging directory.
    pub leftover_notice: Option<String>,
}

#[cfg(test)]
pub use super::clone_policy::validate_ws_clone_destination_with_policy;
pub use super::clone_policy::{
    CASE_INSENSITIVE_PATHS, path_components_equal, validate_clone_path_with_policy_struct,
};
pub use super::clone_policy::{
    ClonePathPolicy, canonicalize_with_nonexistent_tail, check_hard_denylist,
    default_clone_allowed_roots, validate_ws_clone_destination,
    validate_ws_clone_destination_with_policy_struct,
};

impl CloneError {
    /// A refusal before any effect.
    pub fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            reason: ProjectCloneFailureReason::CloneFailed,
            ssh_rejection: false,
            effect: CloneEffect::None,
            leftover_notice: None,
        }
    }

    /// A failure after the first effect.
    pub fn unknown(detail: impl Into<String>) -> Self {
        Self {
            effect: CloneEffect::Unknown,
            ..Self::new(detail)
        }
    }

    pub fn with_reason(mut self, reason: ProjectCloneFailureReason) -> Self {
        self.reason = reason;
        self
    }

    pub fn with_effect(mut self, effect: CloneEffect) -> Self {
        self.effect = effect;
        self
    }

    pub fn with_leftover_notice(mut self, notice: impl Into<String>) -> Self {
        self.leftover_notice = Some(notice.into());
        self
    }
}

/// How long a clone may run; `timeout: None` = no total deadline (v1's MCP handler passes
/// `timeoutMs: null`, apps/server/src/mcp/toolkits/project/handlers.ts:237), while `stall_timeout`
/// defaults to [`DEFAULT_CLONE_STALL_TIMEOUT`] so wedged clones abort cleanly and release the
/// `CLAIMED` destination permit.
#[derive(Clone)]
pub struct CloneOptions {
    pub timeout: Option<Duration>,
    /// Maximum silence without stderr bytes before aborting a stalled clone.
    pub stall_timeout: Option<Duration>,
    /// The git program; `None` = `git` on PATH (tests use a stub).
    pub git: Option<PathBuf>,
    pub on_progress: Option<std::sync::Arc<dyn Fn(GitCloneProgressLine) + Send + Sync>>,
    /// Test-only readiness gate so fake-child stall tests wait for child startup before arming
    /// a short deadline.
    #[cfg(test)]
    pub(crate) stall_arm: Option<tokio::sync::watch::Receiver<bool>>,
}

impl Default for CloneOptions {
    fn default() -> Self {
        Self {
            timeout: None,
            stall_timeout: Some(DEFAULT_CLONE_STALL_TIMEOUT),
            git: None,
            on_progress: None,
            #[cfg(test)]
            stall_arm: None,
        }
    }
}

impl std::fmt::Debug for CloneOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloneOptions")
            .field("timeout", &self.timeout)
            .field("stall_timeout", &self.stall_timeout)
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
pub fn check_destination(destination: &Path) -> Result<bool, CloneError> {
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
pub type FolderId = (u64, u64);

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
pub struct Claim(u64);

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
    policy: Option<ClonePathPolicy>,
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
#[cfg(unix)]
const GROUP_EXIT_WARN: Duration = Duration::from_secs(30);

/// The destination folder as opened under the claims lock. git is started inside this very folder (Unix: a
/// `posix_spawn` fchdir action on the handle) and clones into `.`, so no rename above it, before or after the spawn,
/// can point git at another folder than the one whose identity the claim pinned.
pub struct PinnedFolder {
    #[cfg(not(unix))]
    path: PathBuf,
    #[cfg(unix)]
    handle: std::fs::File,
}

impl PinnedFolder {
    /// Wrap an already-opened and verified directory descriptor (from `open_pinned_destination`).
    #[cfg(unix)]
    pub fn from_owned_fd(fd: std::os::fd::OwnedFd) -> Self {
        Self {
            handle: std::fs::File::from(fd),
        }
    }

    /// Open the folder without following a final symlink (`O_NOFOLLOW | O_DIRECTORY`) and read its
    /// identity from the handle itself.
    pub fn open(path: &Path) -> std::io::Result<(Self, Option<FolderId>)> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
            let handle = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(path)?;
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

    /// Start git inside this folder with `args`, CLONE_ENV on top of the host's environment, stdin and stdout on
    /// /dev/null and stderr piped back. Unix: in a new process group, by `posix_spawn` with
    /// `posix_spawn_file_actions_addfchdir_np` on the handle (macOS 10.15+, glibc 2.29+). std's Command has no fchdir,
    /// and a pre_exec hook would make it fork instead of posix_spawn: on macOS a fork while another host thread is
    /// inside a libSystem once-initializer can abort the child before exec (goat2-engine-acp `process.rs`).
    #[cfg(unix)]
    fn spawn_git(
        &self,
        program: &Path,
        args: &[&std::ffi::OsStr],
    ) -> std::io::Result<(GitChild, std::io::PipeReader)> {
        self.spawn_git_on_path(program, args, std::env::var_os("PATH"))
    }

    /// [Self::spawn_git] with \`path_var\` as the PATH a bare program name is looked up in.
    #[cfg(unix)]
    fn spawn_git_on_path(
        &self,
        program: &Path,
        args: &[&std::ffi::OsStr],
        path_var: Option<std::ffi::OsString>,
    ) -> std::io::Result<(GitChild, std::io::PipeReader)> {
        use std::ffi::{CString, OsStr};
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let nul = |_| std::io::Error::from(std::io::ErrorKind::InvalidInput);
        let c = |s: &OsStr| CString::new(s.as_bytes()).map_err(nul);
        // posix_spawn runs the fchdir action before exec, so the program must not depend on the cwd, and a bare name is
        // looked up in the host's PATH here, as posix_spawnp would without reading the environment unlocked.
        let candidates = resolve_git(program, path_var)?;
        let argv: Vec<CString> = std::iter::once(program.as_os_str())
            .chain(args.iter().copied())
            .map(c)
            .collect::<Result<_, _>>()?;
        let mut env = Vec::new();
        for (key, value) in build_clone_env(std::env::vars_os()) {
            let mut pair = key.into_vec();
            pair.push(b'=');
            pair.extend(value.into_vec());
            env.push(CString::new(pair).map_err(nul)?);
        }
        let pointers = |list: &[CString]| -> Vec<*mut libc::c_char> {
            list.iter()
                .map(|s| s.as_ptr().cast_mut())
                .chain([std::ptr::null_mut()])
                .collect()
        };
        let (argv_ptrs, env_ptrs) = (pointers(&argv), pointers(&env));
        // macOS has no pipe2: std makes the pipe and marks each end close-on-exec in later calls. Made under the
        // host's spawn lock, so no guarded spawn on another thread inherits the write end (our reader would then wait
        // for that unrelated child to exit) (fuck-powershell macos-nonatomic-cloexec-spawn-race).
        let (reader, writer) = goat2_engine_api::spawn_guard::create_locked(std::io::pipe)?;
        let spawn = |path: &CString, pid: &mut libc::pid_t| -> libc::c_int {
            #[cfg(target_os = "macos")]
            {
                // SAFETY: `path`, `argv_ptrs`, `env_ptrs`, `self.handle`, and `writer` outlive the call.
                unsafe {
                    spawn_with_posix_spawn(
                        path,
                        &argv_ptrs,
                        &env_ptrs,
                        self.handle.as_raw_fd(),
                        writer.as_raw_fd(),
                        libc::posix_spawn_file_actions_addfchdir_np,
                        pid,
                    )
                }
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                match resolve_addfchdir_np() {
                    Some(addfchdir) => {
                        // SAFETY: `path`, `argv_ptrs`, `env_ptrs`, `self.handle`, and `writer` outlive the call.
                        unsafe {
                            spawn_with_posix_spawn(
                                path,
                                &argv_ptrs,
                                &env_ptrs,
                                self.handle.as_raw_fd(),
                                writer.as_raw_fd(),
                                addfchdir,
                                pid,
                            )
                        }
                    }
                    None => {
                        // SAFETY: `path`, `argv_ptrs`, `env_ptrs`, `self.handle`, and `writer` outlive the call.
                        unsafe {
                            spawn_with_fork_fchdir(
                                path,
                                &argv_ptrs,
                                &env_ptrs,
                                self.handle.as_raw_fd(),
                                writer.as_raw_fd(),
                                pid,
                            )
                        }
                    }
                }
            }
        };
        // As execvp: a candidate that cannot be run (EACCES: not executable or a noexec mount; ENOEXEC;
        // gone meanwhile) passes the turn to the next one on PATH; when none runs, an EACCES seen on
        // the way wins, so a git that is there but not executable is not reported as missing.
        let mut refused = None;
        for candidate in &candidates {
            let mut pid: libc::pid_t = 0;
            let path = c(candidate.as_os_str())?;
            // Each attempt spawns under the spawn lock: git never inherits a descriptor another guarded site has made
            // but not yet marked close-on-exec, and the fork fallback's own pipe is made inside it.
            let rc = goat2_engine_api::spawn_guard::spawn_locked(|| spawn(&path, &mut pid));
            if rc == 0 {
                drop(writer);
                return Ok((GitChild(pid as u32), reader));
            }
            let passes = [
                libc::EACCES,
                libc::ENOEXEC,
                libc::ENOENT,
                libc::ENOTDIR,
                libc::ELOOP,
            ];
            if !passes.contains(&rc) {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            if refused != Some(libc::EACCES) {
                refused = Some(rc);
            }
        }
        Err(std::io::Error::from_raw_os_error(
            refused.unwrap_or(libc::ENOENT),
        ))
    }

    /// Start git inside this folder (see the Unix version; here by path, with no process group).
    #[cfg(not(unix))]
    fn spawn_git(
        &self,
        program: &Path,
        args: &[&std::ffi::OsStr],
    ) -> std::io::Result<(GitChild, std::process::ChildStderr)> {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut command = std::process::Command::new(program);
        command
            .no_console_window()
            .args(args)
            .current_dir(&self.path)
            .env_clear()
            .envs(build_clone_env(std::env::vars_os()))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())?;
        let stderr = child.stderr.take().expect("stderr is piped");
        Ok((child, stderr))
    }
}

/// The absolute path posix_spawn runs for `program`: a path with a slash taken from the host's cwd, a bare name
/// searched in `path_var` (the host's PATH) as posix_spawnp would, with relative or empty entries taken from the
/// host's cwd too, since the spawn changes directory before it runs the program.
#[cfg(unix)]
fn resolve_git(
    program: &Path,
    path_var: Option<std::ffi::OsString>,
) -> std::io::Result<Vec<PathBuf>> {
    if program.components().count() > 1 || program.is_absolute() {
        return Ok(vec![std::path::absolute(program)?]);
    }
    // With PATH unset, execvp searches confstr(_CS_PATH): /bin:/usr/bin (glibc), /usr/bin:/bin (macOS).
    let default = if cfg!(target_os = "macos") {
        "/usr/bin:/bin"
    } else {
        "/bin:/usr/bin"
    };
    let found =
        goat2_engine_api::path_env::executable_folders(&path_var.unwrap_or_else(|| default.into()))
            .filter_map(|dir| std::path::absolute(dir.join(program)).ok())
            .filter(|path| std::fs::metadata(path).is_ok_and(|m| m.is_file()))
            .collect::<Vec<_>>();
    if found.is_empty() {
        return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
    }
    Ok(found)
}

#[cfg(unix)]
type AddFchdirFn =
    unsafe extern "C" fn(*mut libc::posix_spawn_file_actions_t, libc::c_int) -> libc::c_int;

#[cfg(all(unix, not(target_os = "macos")))]
fn resolve_addfchdir_np() -> Option<AddFchdirFn> {
    static SYM: std::sync::OnceLock<Option<AddFchdirFn>> = std::sync::OnceLock::new();
    *SYM.get_or_init(|| {
        // SAFETY: `RTLD_DEFAULT` and a static NUL-terminated symbol name are valid inputs to
        // `dlsym`. A non-null pointer has the standard `posix_spawn_file_actions_addfchdir_np`
        // signature (`int (*)(posix_spawn_file_actions_t *, int)`).
        unsafe {
            let ptr = libc::dlsym(
                libc::RTLD_DEFAULT,
                c"posix_spawn_file_actions_addfchdir_np".as_ptr(),
            );
            if ptr.is_null() {
                None
            } else {
                Some(std::mem::transmute::<*mut libc::c_void, AddFchdirFn>(ptr))
            }
        }
    })
}

#[cfg(unix)]
unsafe fn spawn_with_posix_spawn(
    path: &std::ffi::CString,
    argv_ptrs: &[*mut libc::c_char],
    env_ptrs: &[*mut libc::c_char],
    dir_fd: libc::c_int,
    stderr_fd: libc::c_int,
    addfchdir: AddFchdirFn,
    pid: &mut libc::pid_t,
) -> libc::c_int {
    // SAFETY: the actions and attributes are initialized before use and destroyed after; every pointer handed to
    // posix_spawn (paths, argv, envp and their NUL-terminated arrays) outlives the call; the folder handle and the
    // pipe's write end are open until it returns. The child gets SIGPIPE back at its default, as std gives it.
    unsafe {
        let mut actions: libc::posix_spawn_file_actions_t = std::mem::zeroed();
        let mut attr: libc::posix_spawnattr_t = std::mem::zeroed();
        let mut defaults: libc::sigset_t = std::mem::zeroed();
        let mut rc = libc::posix_spawn_file_actions_init(&mut actions);
        if rc == 0 {
            rc = libc::posix_spawnattr_init(&mut attr);
            if rc == 0 {
                libc::sigemptyset(&mut defaults);
                libc::sigaddset(&mut defaults, libc::SIGPIPE);
                #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
                let mut flags = libc::POSIX_SPAWN_SETPGROUP | libc::POSIX_SPAWN_SETSIGDEF;
                // macOS: git inherits only what the file actions set up (stdin, stdout, stderr), never a descriptor
                // another thread made with pipe()/socketpair() and has not marked close-on-exec yet; the actions
                // themselves (dup2 of the stderr pipe, fchdir to the pinned folder) still run first
                // (fuck-powershell macos-nonatomic-cloexec-spawn-race).
                #[cfg(target_os = "macos")]
                {
                    flags |= libc::POSIX_SPAWN_CLOEXEC_DEFAULT;
                }
                let flags = flags as _;
                rc = [
                    libc::posix_spawn_file_actions_addopen(
                        &mut actions,
                        0,
                        c"/dev/null".as_ptr(),
                        libc::O_RDONLY,
                        0,
                    ),
                    libc::posix_spawn_file_actions_addopen(
                        &mut actions,
                        1,
                        c"/dev/null".as_ptr(),
                        libc::O_WRONLY,
                        0,
                    ),
                    libc::posix_spawn_file_actions_adddup2(&mut actions, stderr_fd, 2),
                    addfchdir(&mut actions, dir_fd),
                    libc::posix_spawnattr_setpgroup(&mut attr, 0),
                    libc::posix_spawnattr_setsigdefault(&mut attr, &defaults),
                    libc::posix_spawnattr_setflags(&mut attr, flags),
                ]
                .into_iter()
                .find(|&step| step != 0)
                .unwrap_or_else(|| {
                    libc::posix_spawn(
                        pid,
                        path.as_ptr(),
                        &actions,
                        &attr,
                        argv_ptrs.as_ptr(),
                        env_ptrs.as_ptr(),
                    )
                });
                libc::posix_spawnattr_destroy(&mut attr);
            }
            libc::posix_spawn_file_actions_destroy(&mut actions);
        }
        rc
    }
}

#[cfg(all(unix, any(not(target_os = "macos"), test)))]
fn last_raw_errno() -> libc::c_int {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}

#[cfg(all(unix, any(not(target_os = "macos"), test)))]
unsafe fn close_no_eintr(fd: libc::c_int) {
    // Do not retry close on EINTR: POSIX leaves fd state unspecified and Linux closes it.
    unsafe {
        libc::close(fd);
    }
}

#[cfg(all(unix, any(not(target_os = "macos"), test)))]
unsafe fn write_errno_and_exit(pipe_w: libc::c_int, err: libc::c_int) -> ! {
    let bytes = err.to_ne_bytes();
    let mut written = 0usize;
    while written < bytes.len() {
        // SAFETY: `bytes[written..]` is a valid stack slice and `pipe_w` is an open pipe fd.
        let rc = unsafe {
            libc::write(
                pipe_w,
                bytes[written..].as_ptr().cast::<libc::c_void>(),
                bytes.len() - written,
            )
        };
        if rc > 0 {
            written += rc as usize;
        } else if rc < 0 && last_raw_errno() == libc::EINTR {
            continue;
        } else {
            break;
        }
    }
    // SAFETY: `pipe_w` is owned by the failed child and `_exit(127)` terminates without stdio flush.
    unsafe {
        libc::close(pipe_w);
        libc::_exit(127);
    }
}

/// Async-signal-safe `fork` + `fchdir` + `execve` fallback for Unix targets where
/// `posix_spawn_file_actions_addfchdir_np` is unavailable at runtime (e.g. glibc < 2.29).
#[cfg(all(unix, any(not(target_os = "macos"), test)))]
unsafe fn spawn_with_fork_fchdir(
    path: &std::ffi::CString,
    argv_ptrs: &[*mut libc::c_char],
    env_ptrs: &[*mut libc::c_char],
    dir_fd: libc::c_int,
    stderr_fd: libc::c_int,
    pid: &mut libc::pid_t,
) -> libc::c_int {
    let mut fds = [-1 as libc::c_int; 2];
    #[cfg(target_os = "linux")]
    let mut err = {
        // SAFETY: `fds` points to a valid 2-element stack array.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return last_raw_errno();
        }
        0
    };
    #[cfg(not(target_os = "linux"))]
    let mut err = {
        // SAFETY: `fds` points to a valid 2-element stack array.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return last_raw_errno();
        }
        let set_cloexec = |fd: libc::c_int| -> libc::c_int {
            // SAFETY: `fd` is an open pipe descriptor owned by this call.
            if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
                last_raw_errno()
            } else {
                0
            }
        };
        let r_err = set_cloexec(fds[0]);
        if r_err == 0 {
            set_cloexec(fds[1])
        } else {
            r_err
        }
    };
    let (pipe_r, mut pipe_w) = (fds[0], fds[1]);
    if err == 0 && pipe_w <= 2 {
        // SAFETY: `pipe_w` is open; `F_DUPFD_CLOEXEC` duplicates it to >= 3 so 0/1/2 dup2 cannot clobber it.
        let moved = unsafe { libc::fcntl(pipe_w, libc::F_DUPFD_CLOEXEC, 3) };
        if moved < 0 {
            err = last_raw_errno();
        } else {
            // SAFETY: `pipe_w` was replaced by `moved`.
            unsafe { close_no_eintr(pipe_w) };
            pipe_w = moved;
        }
    }
    if err != 0 {
        // SAFETY: both pipe descriptors are owned by this call and not yet shared.
        unsafe {
            close_no_eintr(pipe_r);
            close_no_eintr(pipe_w);
        }
        return err;
    }

    // SAFETY: between `fork()` and `execve()`/`_exit(127)`, the child calls only async-signal-safe
    // POSIX functions using pre-allocated C strings and pointer arrays that outlive the fork.
    let child_pid = unsafe { libc::fork() };
    if child_pid < 0 {
        let err = last_raw_errno();
        // SAFETY: fork failed, so only the parent owns `pipe_r` and `pipe_w`.
        unsafe {
            close_no_eintr(pipe_r);
            close_no_eintr(pipe_w);
        }
        return err;
    }
    if child_pid == 0 {
        // SAFETY: child owns its copies of `pipe_r`, `pipe_w`, `dir_fd`, `stderr_fd`, and pointer arrays.
        unsafe {
            close_no_eintr(pipe_r);
            if libc::setpgid(0, 0) != 0 {
                write_errno_and_exit(pipe_w, last_raw_errno());
            }
            if libc::fchdir(dir_fd) != 0 {
                write_errno_and_exit(pipe_w, last_raw_errno());
            }
            if stderr_fd != 2 {
                while libc::dup2(stderr_fd, 2) < 0 {
                    let e = last_raw_errno();
                    if e != libc::EINTR {
                        write_errno_and_exit(pipe_w, e);
                    }
                }
            } else if libc::fcntl(2, libc::F_SETFD, 0) < 0 {
                write_errno_and_exit(pipe_w, last_raw_errno());
            }
            let mut devnull_in = loop {
                let fd = libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY);
                if fd >= 0 {
                    break fd;
                }
                let e = last_raw_errno();
                if e != libc::EINTR {
                    write_errno_and_exit(pipe_w, e);
                }
            };
            if devnull_in != 0 {
                while libc::dup2(devnull_in, 0) < 0 {
                    let e = last_raw_errno();
                    if e != libc::EINTR {
                        write_errno_and_exit(pipe_w, e);
                    }
                }
                close_no_eintr(devnull_in);
                devnull_in = 0;
            }
            let _ = devnull_in;
            let mut devnull_out = loop {
                let fd = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
                if fd >= 0 {
                    break fd;
                }
                let e = last_raw_errno();
                if e != libc::EINTR {
                    write_errno_and_exit(pipe_w, e);
                }
            };
            if devnull_out != 1 {
                while libc::dup2(devnull_out, 1) < 0 {
                    let e = last_raw_errno();
                    if e != libc::EINTR {
                        write_errno_and_exit(pipe_w, e);
                    }
                }
                close_no_eintr(devnull_out);
                devnull_out = 1;
            }
            let _ = devnull_out;
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = libc::SIG_DFL;
            libc::sigemptyset(&mut sa.sa_mask);
            sa.sa_flags = 0;
            if libc::sigaction(libc::SIGPIPE, &sa, std::ptr::null_mut()) != 0 {
                write_errno_and_exit(pipe_w, last_raw_errno());
            }
            libc::execve(
                path.as_ptr(),
                argv_ptrs.as_ptr().cast::<*const libc::c_char>(),
                env_ptrs.as_ptr().cast::<*const libc::c_char>(),
            );
            write_errno_and_exit(pipe_w, last_raw_errno());
        }
    }

    // SAFETY: parent closes write end so `read` receives EOF when child's `execve` closes `pipe_w`.
    unsafe { close_no_eintr(pipe_w) };
    let mut err_buf = [0u8; std::mem::size_of::<libc::c_int>()];
    let mut total_read = 0usize;
    while total_read < err_buf.len() {
        // SAFETY: `err_buf[total_read..]` is a valid stack slice.
        let rc = unsafe {
            libc::read(
                pipe_r,
                err_buf[total_read..].as_mut_ptr().cast::<libc::c_void>(),
                err_buf.len() - total_read,
            )
        };
        if rc == 0 {
            break;
        } else if rc > 0 {
            total_read += rc as usize;
        } else if last_raw_errno() != libc::EINTR {
            total_read = usize::MAX;
            break;
        }
    }
    // SAFETY: done reading from `pipe_r`.
    unsafe { close_no_eintr(pipe_r) };

    if total_read == 0 {
        *pid = child_pid;
        return 0;
    }

    let mut status: libc::c_int = 0;
    loop {
        // SAFETY: child failed before/at `execve` and exited; reap it so no zombie remains.
        let waited = unsafe { libc::waitpid(child_pid, &mut status, 0) };
        if waited >= 0 || last_raw_errno() != libc::EINTR {
            break;
        }
    }

    if total_read == err_buf.len() {
        libc::c_int::from_ne_bytes(err_buf)
    } else {
        libc::EIO
    }
}

/// git started by [PinnedFolder::spawn_git]: on Unix only its pid, which is also its group id. Nothing reaps it but
/// [settle_git].
#[cfg(unix)]
struct GitChild(u32);

#[cfg(unix)]
impl GitChild {
    fn id(&self) -> u32 {
        self.0
    }
}

#[cfg(not(unix))]
type GitChild = std::process::Child;

/// The running git and its helpers (one process group on Unix), and the claim on the destination. git is started with
/// [PinnedFolder::spawn_git], so nothing reaps it behind our back: its pid, which is also the group id, stays pinned until
/// [settle_git] has killed the group. Every attempt ends in [settle_git], on success, failure, timeout or (from
/// `Drop`, on a detached thread) a cancelled clone, and the claim is released only after it.
struct GitProcess {
    child: Option<GitChild>,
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
fn settle_git(child: GitChild, abort: bool) -> Option<std::process::ExitStatus> {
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
/// Signals `activity` whenever bytes arrive so the progress-aware stall timer resets.
fn read_stderr(
    mut stderr: impl std::io::Read,
    callback: Option<std::sync::Arc<dyn Fn(GitCloneProgressLine) + Send + Sync>>,
    activity: tokio::sync::watch::Sender<u64>,
) -> (Vec<String>, String) {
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
                activity.send_modify(|ticks| *ticks = ticks.wrapping_add(1));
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

/// Resolves after `limit` elapses with no stderr activity ticks. Each tick resets the deadline;
/// if `activity` closes (stderr EOF), the timer keeps counting until `limit` so a wedged process
/// that closed stderr early is still stopped.
async fn wait_for_stall(
    limit: Duration,
    mut activity: tokio::sync::watch::Receiver<u64>,
    #[cfg(test)] mut arm: Option<tokio::sync::watch::Receiver<bool>>,
) -> Duration {
    #[cfg(test)]
    if let Some(arm_rx) = arm.as_mut() {
        while !*arm_rx.borrow_and_update() {
            if arm_rx.changed().await.is_err() {
                return std::future::pending().await;
            }
        }
        let _ = activity.borrow_and_update();
    }
    let mut deadline = tokio::time::Instant::now() + limit;
    let mut eof = false;
    loop {
        tokio::select! {
            biased;
            changed = activity.changed(), if !eof => {
                match changed {
                    Ok(()) => {
                        deadline = tokio::time::Instant::now() + limit;
                    }
                    Err(_) => {
                        eof = true;
                    }
                }
            }
            () = tokio::time::sleep_until(deadline) => {
                return limit;
            }
        }
    }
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
    // git runs inside the pinned folder and clones into it as `.` (an existing empty folder, as v1 allows).
    let args = [
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "protocol.fd.allow=never",
        "clone",
        "--progress",
        "--",
        &normalized,
        ".",
    ]
    .map(std::ffi::OsStr::new);
    // A git written a moment ago can be "busy" (ETXTBSY) while another thread of this process forks
    // and briefly holds the writer's descriptor: retry a few times, as the host's other Git spawns do.
    // ETXTBSY is a Unix errno (libc is a Unix-only dependency here); Windows spawns once.
    #[cfg(unix)]
    let spawned = {
        let mut attempts = 0u64;
        loop {
            match folder.spawn_git(&program, &args) {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                    attempts += 1;
                    tokio::time::sleep(Duration::from_millis(20 * attempts)).await;
                }
                spawned => break spawned,
            }
        }
    };
    #[cfg(not(unix))]
    let spawned = folder.spawn_git(&program, &args);
    let (child, stderr) = spawned.map_err(|e| {
        let reason = if e.kind() == std::io::ErrorKind::NotFound {
            ProjectCloneFailureReason::GitUnavailable
        } else {
            ProjectCloneFailureReason::CloneFailed
        };
        CloneError::new(format!("git could not start: {e}")).with_reason(reason)
    })?;
    process.child = Some(child);
    let callback = options.on_progress.clone();
    let (activity_tx, activity_rx) = tokio::sync::watch::channel(0u64);
    let reader = tokio::task::spawn_blocking(move || read_stderr(stderr, callback, activity_tx));
    enum WaitOutcome {
        Exited,
        TimedOut(Duration),
        Stalled(Duration),
        Cancelled,
    }
    let total_wait = async {
        match options.timeout {
            Some(limit) => {
                tokio::time::sleep(limit).await;
                limit
            }
            None => std::future::pending().await,
        }
    };
    #[cfg(test)]
    let stall_arm = options.stall_arm.clone();
    let stall_wait = async {
        match options.stall_timeout {
            Some(limit) => {
                #[cfg(test)]
                {
                    wait_for_stall(limit, activity_rx, stall_arm).await
                }
                #[cfg(not(test))]
                {
                    wait_for_stall(limit, activity_rx).await
                }
            }
            None => std::future::pending().await,
        }
    };
    let outcome = tokio::select! {
        biased;
        () = git_exited(process) => WaitOutcome::Exited,
        limit = total_wait => WaitOutcome::TimedOut(limit),
        limit = stall_wait => WaitOutcome::Stalled(limit),
        () = async {
            if let Some(rx) = cancel.as_mut() {
                loop {
                    if *rx.borrow() { return; }
                    if rx.changed().await.is_err() { break; }
                }
            }
            std::future::pending::<()>().await
        } => WaitOutcome::Cancelled,
    };
    let abort = !matches!(outcome, WaitOutcome::Exited);
    let status = process.settle(abort).await;
    if status.is_some_and(|s| s.success()) {
        return Ok(());
    }
    match outcome {
        WaitOutcome::Cancelled => {
            return Err(CloneError::unknown("The clone was cancelled.")
                .with_reason(ProjectCloneFailureReason::Cancelled));
        }
        WaitOutcome::TimedOut(limit) => {
            return Err(CloneError::unknown(format!(
                "The clone timed out after {}s.",
                limit.as_secs()
            ))
            .with_reason(ProjectCloneFailureReason::Timeout));
        }
        WaitOutcome::Stalled(limit) => {
            let detail = if limit.as_secs() > 0 {
                format!("The clone stalled with no output for {}s.", limit.as_secs())
            } else {
                format!(
                    "The clone stalled with no output for {}ms.",
                    limit.as_millis()
                )
            };
            return Err(CloneError::unknown(detail).with_reason(ProjectCloneFailureReason::Timeout));
        }
        WaitOutcome::Exited => {}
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
        leftover_notice: None,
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
pub(super) fn admit_clone(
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
        policy: None,
    })
}

/// Admit a clone bound to a [`ClonePathPolicy`]: at execution time the allowed root is pinned
/// first and each relative path component is created/opened beneath it with `O_NOFOLLOW`, verified
/// by handle, and checked against the hard denylist on the pinned realpath.
pub fn admit_clone_with_policy(
    input: &ProjectCloneInput,
    policy: ClonePathPolicy,
) -> Result<ClonePermit, CloneError> {
    let dest =
        validate_ws_clone_destination_with_policy_struct(input.destination_path.as_str(), &policy)?;
    let normalized_input = ProjectCloneInput {
        destination_path: ProjectText::parse(&dest.to_string_lossy())
            .map_err(|_| CloneError::new("Invalid destination."))?,
        ..input.clone()
    };
    let mut permit = admit_clone(&normalized_input, policy.home.as_deref())?;
    permit.policy = Some(policy);
    Ok(permit)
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

/// Completed staged clone awaiting atomic publish into its destination (MCP path).
pub struct StagedCloneResult {
    pub result: ProjectCloneResult,
    pub staged: Option<super::clone_cleanup::StagedCloneHandle>,
    pub claim: std::sync::Arc<Claim>,
}

/// Run an admitted clone inside its private sibling staging directory WITHOUT publishing it yet,
/// returning the pinned staging handle and claim so MCP callers can run post-clone checks (run
/// liveness fence, title validation, idempotency key, project conflict pre-check) BEFORE the
/// clone ever touches the user-visible destination.
pub async fn execute_admitted_clone_staged(
    permit: ClonePermit,
    options: CloneOptions,
) -> Result<
    StagedCloneResult,
    (
        CloneError,
        Option<super::clone_cleanup::StagedCloneHandle>,
        std::sync::Arc<Claim>,
    ),
> {
    let claim = permit.claim.clone();
    let mut created = false;
    let mut cancel = None;
    let mut staged_handle = None;
    match execute_clone_inner(
        permit,
        options,
        &mut cancel,
        &mut created,
        &mut staged_handle,
        false,
    )
    .await
    {
        Ok(result) => Ok(StagedCloneResult {
            result,
            staged: staged_handle,
            claim,
        }),
        Err(error) => Err((error, staged_handle, claim)),
    }
}

pub async fn execute_admitted_clone_with_cancel(
    permit: ClonePermit,
    options: CloneOptions,
    mut cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<(ProjectCloneResult, bool), (CloneError, bool)> {
    let policy = permit.policy.clone();
    let claim = permit.claim.clone();
    let mut created = false;
    let mut staged_handle = None;
    let result = execute_clone_inner(
        permit,
        options,
        &mut cancel,
        &mut created,
        &mut staged_handle,
        true,
    )
    .await;
    if result.is_err()
        && let Some(handle) = staged_handle
        && let Some(policy) = policy
    {
        let _ = tokio::task::spawn_blocking(move || {
            let _claim = claim;
            handle.discard(&policy)
        })
        .await;
    }
    result
        .map(|result| (result, created))
        .map_err(|error| (error, created))
}

pub async fn execute_ws_clone_with_cleanup(
    mut permit: ClonePermit,
    options: CloneOptions,
    cancel: tokio::sync::watch::Receiver<bool>,
    roots: Vec<PathBuf>,
    data: PathBuf,
    named: PathBuf,
) -> Result<(ProjectCloneResult, bool), (CloneError, bool)> {
    let policy = permit.policy.clone().unwrap_or_else(|| {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        let worktrees = crate::worktree::directory::managed_worktrees_directories(
            "",
            &[],
            &data.join("worktrees"),
            home.as_deref(),
        );
        ClonePathPolicy::new(home, roots.clone(), data.clone(), named.clone(), worktrees)
    });
    permit.policy = Some(policy.clone());
    let claim = permit.claim.clone();
    let mut created = false;
    let mut cancel_opt = Some(cancel);
    let mut staged_handle = None;
    let mut result = execute_clone_inner(
        permit,
        options,
        &mut cancel_opt,
        &mut created,
        &mut staged_handle,
        true,
    )
    .await
    .map(|r| (r, created))
    .map_err(|e| (e, created));
    if let Err((error, _)) = &mut result
        && error.effect != CloneEffect::None
        && let Some(handle) = staged_handle
        && !handle.is_published()
    {
        #[cfg(test)]
        super::clone_race_tests::pause_at(handle.dest_display_path(), "before_cleanup");
        let cleanup = tokio::task::spawn_blocking(move || {
            let _claim = claim;
            handle.discard(&policy)
        })
        .await;
        match cleanup {
            Ok(Ok(())) => {}
            Ok(Err(cleanup_err)) => {
                let redacted_notice = redact_url_credentials(
                    cleanup_err
                        .leftover_notice
                        .as_deref()
                        .unwrap_or(&cleanup_err.detail),
                );
                tracing::warn!(detail = %redacted_notice, "Could not clean up partial clone staging directory");
                error.detail = super::clone_cleanup::format_error_with_leftover(
                    &error.detail,
                    &redacted_notice,
                    goat2_contracts::PROJECT_CLONE_ERROR_MAX_LENGTH,
                );
                error.leftover_notice = Some(redacted_notice);
            }
            Err(_) => {
                tracing::warn!("Could not clean up partial clone staging directory");
            }
        }
    }
    result
}

async fn execute_clone_inner(
    permit: ClonePermit,
    options: CloneOptions,
    cancel: &mut Option<tokio::sync::watch::Receiver<bool>>,
    created: &mut bool,
    staged_handle: &mut Option<super::clone_cleanup::StagedCloneHandle>,
    auto_publish: bool,
) -> Result<ProjectCloneResult, CloneError> {
    let ClonePermit {
        mut destination,
        claim,
        remote_url,
        https_fallback,
        policy,
    } = permit;
    #[cfg(test)]
    super::clone_race_tests::pause_at(&destination, "before_create");
    let folder = {
        // Under the claims lock: recheck against the other claims as the disk is now, and prepare
        // the pinned folder. When a `ClonePathPolicy` is present (all WS and MCP clones), pin the
        // allowed root first, walk/create parent components with `openat(O_NOFOLLOW | O_DIRECTORY)`
        // + `mkdirat`, verify the destination leaf is absent or an empty real directory, and create
        // a private sibling staging directory (`.goat-clone-staging-<uuid>`, mode `0o700`) so `git`
        // never runs inside the user-visible destination.
        let mut claims = claimed();
        if conflicts(&claims, Some(claim.0), &destination) {
            return Err(in_progress(&destination));
        }
        let (folder, running, effect, pending_staged) = if let Some(policy) = &policy {
            let pinned = super::clone_policy::open_pinned_destination(&destination, policy)?;
            *created = pinned.created;
            destination = pinned.real_path;
            (
                pinned.folder,
                pinned.id,
                CloneEffect::Unknown,
                Some(pinned.staged),
            )
        } else {
            let existed = check_destination(&destination)?;
            if !existed {
                let parent = destination
                    .parent()
                    .ok_or_else(|| CloneError::new("Choose a destination path before cloning."))?;
                std::fs::create_dir_all(parent).map_err(|e| CloneError::unknown(e.to_string()))?;
                std::fs::create_dir(&destination)
                    .map_err(|e| CloneError::unknown(e.to_string()))?;
                *created = true;
            }
            let effect = if existed {
                CloneEffect::None
            } else {
                CloneEffect::Unknown
            };
            let (folder, running) = PinnedFolder::open(&destination)
                .map_err(|e| CloneError::new(e.to_string()).with_effect(effect))?;
            (folder, running, effect, None)
        };
        if running.is_some()
            && claims
                .iter()
                .any(|(id, other)| *id != claim.0 && other.running == running)
        {
            if let Some(handle) = pending_staged {
                handle.remove_empty_staging();
                return Err(in_progress(&destination).with_effect(CloneEffect::None));
            }
            return Err(in_progress(&destination).with_effect(effect));
        }
        *staged_handle = pending_staged;
        if let Some(entry) = claims.get_mut(&claim.0) {
            entry.running = running;
        }
        folder
    };
    // Keep the claim alive through `run_clone` AND atomic publish.
    let claim_guard = claim.clone();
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
    if auto_publish
        && let Some(policy_ref) = &policy
        && let Some(mut handle) = staged_handle.take()
    {
        let publish_policy = policy_ref.clone();
        let publish_result = tokio::task::spawn_blocking(move || {
            let res = handle.publish(&publish_policy);
            (res, handle)
        })
        .await;
        match publish_result {
            Ok((Ok(published_path), _handle)) => {
                destination = published_path;
            }
            Ok((Err(err), handle)) => {
                *staged_handle = Some(handle);
                return Err(err.with_effect(CloneEffect::Unknown));
            }
            Err(join_err) => {
                return Err(CloneError::unknown(format!(
                    "Clone publish task failed: {join_err}"
                )));
            }
        }
    }
    drop(claim_guard);
    let text = |s: String| {
        ProjectText::parse(&s).map_err(|_| CloneError::unknown("Invalid clone result."))
    };
    Ok(ProjectCloneResult {
        // Plain on Windows (canonicalize-verbatim-path): the client registers and shows this folder.
        cwd: text(
            goat2_engine_api::verbatim::plain_path(&destination)
                .to_string_lossy()
                .into_owned(),
        )?,
        remote_url: text(redact_remote_url(&cloned_url))?,
        repository: None,
    })
}

/// Admit and run in one call (test helper; production callers use `admit_clone_with_policy`).
#[cfg(test)]
pub(super) async fn clone_repository(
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

#[cfg(test)]
mod env_and_stall_tests {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::OsString;

    #[test]
    fn build_clone_env_scrubs_selectors_and_host_vars_and_sets_non_interactive() {
        let inherited = vec![
            ("PATH", "/usr/bin:/bin"),
            ("HOME", "/Users/dev"),
            ("GIT_SSH_COMMAND", "ssh -i /tmp/key"),
            ("GIT_SSL_CAINFO", "/etc/ssl/ca.pem"),
            ("GIT_DIR", "/wrong/.git"),
            ("git_work_tree", "/wrong"),
            ("GIT_COMMON_DIR", "/wrong/.git"),
            ("GIT_INDEX_FILE", "/wrong/index"),
            ("GIT_OBJECT_DIRECTORY", "/wrong/objects"),
            ("GIT_QUARANTINE_PATH", "/wrong/quarantine"),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES", "/wrong/alt"),
            ("GOAT2_HOST_TOKEN", "secret-host-token"),
            ("GOAT2_DATA_DIR", "/tmp/goat2-data"),
            ("goat2_passkey_bridge_token", "secret-passkey"),
            ("GOAT2_CUSTOM_INTERNAL", "secret-custom"),
            ("ELECTRON_RUN_AS_NODE", "1"),
            ("GCM_INTERACTIVE", "always"),
            ("GIT_ASKPASS", "/usr/bin/askpass"),
            ("SSH_ASKPASS", "/usr/bin/ssh-askpass"),
            ("SSH_ASKPASS_REQUIRE", "force"),
            ("GIT_TERMINAL_PROMPT", "1"),
        ]
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));

        let built = build_clone_env(inherited);
        let map: HashMap<String, String> = built
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect();

        // No duplicate keys for overridden non-interactive variables.
        assert_eq!(
            built.len(),
            map.len(),
            "clone env must not contain duplicate keys"
        );

        // Preserved user environment (zero UX friction).
        assert_eq!(map.get("PATH").map(String::as_str), Some("/usr/bin:/bin"));
        assert_eq!(map.get("HOME").map(String::as_str), Some("/Users/dev"));
        assert_eq!(
            map.get("GIT_SSH_COMMAND").map(String::as_str),
            Some("ssh -i /tmp/key")
        );
        assert_eq!(
            map.get("GIT_SSL_CAINFO").map(String::as_str),
            Some("/etc/ssl/ca.pem")
        );

        // Scrubbed Git repository selectors and GOAT2/Electron host runtime vars.
        for scrubbed in [
            "GIT_DIR",
            "git_work_tree",
            "GIT_COMMON_DIR",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_QUARANTINE_PATH",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GOAT2_HOST_TOKEN",
            "GOAT2_DATA_DIR",
            "goat2_passkey_bridge_token",
            "GOAT2_CUSTOM_INTERNAL",
            "ELECTRON_RUN_AS_NODE",
        ] {
            assert!(
                !map.contains_key(scrubbed),
                "{scrubbed} must be scrubbed from clone environment"
            );
        }

        // Enforced non-interactive variables.
        assert_eq!(
            map.get("GCM_INTERACTIVE").map(String::as_str),
            Some("never")
        );
        assert_eq!(map.get("GIT_ASKPASS").map(String::as_str), Some(""));
        assert_eq!(map.get("GIT_PROGRESS_DELAY").map(String::as_str), Some("0"));
        assert_eq!(
            map.get("GIT_TERMINAL_PROMPT").map(String::as_str),
            Some("0")
        );
        assert_eq!(map.get("LANGUAGE").map(String::as_str), Some("C"));
        assert_eq!(map.get("SSH_ASKPASS").map(String::as_str), Some(""));
        assert_eq!(
            map.get("SSH_ASKPASS_REQUIRE").map(String::as_str),
            Some("never")
        );
        assert_eq!(
            CloneOptions::default().stall_timeout,
            Some(DEFAULT_CLONE_STALL_TIMEOUT)
        );
    }

    #[tokio::test]
    async fn wait_for_stall_resets_on_activity_and_fires_on_silence_or_eof() {
        let limit = Duration::from_millis(200);
        let (tx, rx) = tokio::sync::watch::channel(0u64);
        let task = tokio::spawn(wait_for_stall(limit, rx, None));

        // Four activity ticks spaced 75ms apart (300ms total > 200ms limit) must keep resetting the timer.
        for _ in 0..4 {
            tokio::time::sleep(Duration::from_millis(75)).await;
            assert!(
                !task.is_finished(),
                "stall timer must not fire while activity ticks arrive"
            );
            tx.send_modify(|n| *n += 1);
        }

        // Dropping stderr sender (EOF) must still let the stall timer fire after `limit`.
        drop(tx);
        let elapsed_limit = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("stall timer must fire after EOF")
            .unwrap();
        assert_eq!(elapsed_limit, limit);
    }
}
#[cfg(all(test, unix))]
mod spawn_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// git starts in the pinned folder even after its path was renamed and replaced, with the clone environment, its
    /// own process group, /dev/null on stdin and stdout, and its stderr read back as the failure text (posix_spawn
    /// with an fchdir action).
    #[tokio::test]
    async fn git_starts_in_the_pinned_folder_after_a_rename() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("dest");
        std::fs::create_dir(&destination).unwrap();
        let (folder, _) = PinnedFolder::open(&destination).unwrap();
        std::fs::rename(&destination, dir.path().join("moved")).unwrap();
        std::fs::create_dir(&destination).unwrap();
        let git = dir.path().join("fake-git");
        let script = "#!/bin/sh\n[ -c /dev/fd/0 ] && [ -c /dev/fd/1 ] && n=null-stdio\n\
            { echo \"$GIT_PROGRESS_DELAY $GIT_TERMINAL_PROMPT $LANGUAGE\"\necho $n\n\
            [ \"$(ps -o pgid= -p $$ | tr -d ' ')\" = $$ ] && echo own-group\necho \"$@\"; } > report\n\
            echo 'fatal: stub failure' >&2\nexit 1\n";
        std::fs::write(&git, script).unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        // No deadline: the fake exits by itself (AGENTS.md rule for fake children and deadlines).
        let options = CloneOptions {
            timeout: None,
            stall_timeout: None,
            git: Some(git),
            on_progress: None,
            stall_arm: None,
        };
        let claim = std::sync::Arc::new(Claim(u64::MAX));
        let mut process = GitProcess { child: None, claim };
        let failed = run_clone(
            &folder,
            "https://example.com/o/r.git",
            &options,
            &mut process,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(failed.detail, "fatal: stub failure");
        assert!(!destination.join("report").exists());
        let report = std::fs::read_to_string(dir.path().join("moved/report")).unwrap();
        assert_eq!(
            report,
            "0 0 C\nnull-stdio\nown-group\n-c protocol.ext.allow=never -c protocol.fd.allow=never clone \
             --progress -- https://example.com/o/r.git .\n"
        );
        let missing = CloneOptions {
            git: Some(dir.path().join("no-such-git")),
            ..options
        };
        let error = run_clone(
            &folder,
            "https://example.com/o/r.git",
            &missing,
            &mut process,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(error.reason, ProjectCloneFailureReason::GitUnavailable);
    }

    #[tokio::test]
    async fn spawn_git_sets_non_interactive_askpass_and_gcm_env() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("dest");
        std::fs::create_dir(&destination).unwrap();
        let (folder, _) = PinnedFolder::open(&destination).unwrap();
        let git = dir.path().join("fake-git");
        let script = "#!/bin/sh\n\
            printf 'GCM=%s\\nGIT_ASKPASS=%s:%s\\nSSH_ASKPASS=%s:%s\\nSSH_ASKPASS_REQUIRE=%s\\nGIT_TERMINAL_PROMPT=%s\\n' \
            \"${GCM_INTERACTIVE:-<unset>}\" \
            \"${GIT_ASKPASS+set}\" \"${GIT_ASKPASS:-}\" \
            \"${SSH_ASKPASS+set}\" \"${SSH_ASKPASS:-}\" \
            \"${SSH_ASKPASS_REQUIRE:-<unset>}\" \
            \"${GIT_TERMINAL_PROMPT:-<unset>}\" > env.txt\n\
            exit 0\n";
        std::fs::write(&git, script).unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        let options = CloneOptions {
            timeout: None,
            stall_timeout: None,
            git: Some(git),
            on_progress: None,
            stall_arm: None,
        };
        let claim = std::sync::Arc::new(Claim(u64::MAX - 10));
        let mut process = GitProcess { child: None, claim };
        run_clone(
            &folder,
            "https://example.com/o/r.git",
            &options,
            &mut process,
            None,
        )
        .await
        .unwrap();
        let report = std::fs::read_to_string(destination.join("env.txt")).unwrap();
        assert_eq!(
            report,
            "GCM=never\nGIT_ASKPASS=set:\nSSH_ASKPASS=set:\nSSH_ASKPASS_REQUIRE=never\nGIT_TERMINAL_PROMPT=0\n"
        );
    }

    #[tokio::test]
    async fn stalled_clone_aborts_kills_helpers_and_releases_claimed_permit() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("clones");
        std::fs::create_dir_all(&parent).unwrap();
        let dest = parent.join("hung-app");
        let pid_file = dir.path().join("helper.pid");
        let stub = dir.path().join("git-stub");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\nsleep 30 &\necho $! > '{}'\necho 'Receiving objects:  10% (1/10)' >&2\nwait\n",
                pid_file.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

        let args: ProjectCloneInput = serde_json::from_value(serde_json::json!({
            "remoteUrl": "https://example.invalid/o/r.git",
            "destinationPath": dest.display().to_string(),
        }))
        .unwrap();
        let permit = admit_clone(&args, None).unwrap();
        let (arm_tx, arm_rx) = tokio::sync::watch::channel(false);
        let options = CloneOptions {
            timeout: None,
            stall_timeout: Some(Duration::from_millis(150)),
            git: Some(stub),
            on_progress: None,
            stall_arm: Some(arm_rx),
        };
        let task = tokio::spawn(execute_admitted_clone(permit, options));

        // Wait (bounded, up to 10s) for fake git + background helper to prove startup before arming deadline.
        let mut waited = 0;
        while !pid_file.exists()
            || std::fs::read_to_string(&pid_file)
                .unwrap_or_default()
                .trim()
                .is_empty()
        {
            assert!(waited < 500, "fake git never started");
            tokio::time::sleep(Duration::from_millis(20)).await;
            waited += 1;
        }
        let helper: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();

        // While running, the destination permit is held in CLAIMED.
        assert_eq!(
            admit_clone(&args, None).unwrap_err().reason,
            ProjectCloneFailureReason::CloneInProgress
        );

        // Arm the short stall deadline now that the child is running and silent.
        arm_tx.send_replace(true);
        let err = task.await.unwrap().unwrap_err();
        assert_eq!(err.reason, ProjectCloneFailureReason::Timeout);
        assert!(
            err.detail.contains("stalled"),
            "expected stall error detail, got: {}",
            err.detail
        );
        // Helper process group is killed before returning.
        // SAFETY: signal 0 only checks whether the process exists.
        assert_ne!(
            unsafe { libc::kill(helper, 0) },
            0,
            "stalled clone left a helper running"
        );
        // CLAIMED permit is released immediately once the stalled clone settles.
        let re_admitted = admit_clone(&args, None).expect("CLAIMED permit must be released");
        drop(re_admitted);
    }

    #[tokio::test]
    async fn active_progress_resets_stall_timeout_and_completes() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("clones");
        std::fs::create_dir_all(&parent).unwrap();
        let dest = parent.join("active-app");
        let started_file = dir.path().join("started");
        let tick1_file = dir.path().join("tick1");
        let tick2_file = dir.path().join("tick2");
        let finish_file = dir.path().join("finish");
        let stub = dir.path().join("git-stub");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\n\
                 touch '{started}'\n\
                 while [ ! -f '{tick1}' ]; do sleep 0.02; done\n\
                 echo 'Receiving objects:  33% (1/3)' >&2\n\
                 while [ ! -f '{tick2}' ]; do sleep 0.02; done\n\
                 echo 'Receiving objects:  66% (2/3)' >&2\n\
                 while [ ! -f '{finish}' ]; do sleep 0.02; done\n\
                 echo 'Receiving objects: 100% (3/3), done.' >&2\n\
                 exit 0\n",
                started = started_file.display(),
                tick1 = tick1_file.display(),
                tick2 = tick2_file.display(),
                finish = finish_file.display(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

        let args: ProjectCloneInput = serde_json::from_value(serde_json::json!({
            "remoteUrl": "https://example.invalid/o/r.git",
            "destinationPath": dest.display().to_string(),
        }))
        .unwrap();
        let permit = admit_clone(&args, None).unwrap();
        let (arm_tx, arm_rx) = tokio::sync::watch::channel(false);
        let (progress_tx, mut progress_rx) = tokio::sync::watch::channel(0u32);
        let options = CloneOptions {
            timeout: None,
            stall_timeout: Some(Duration::from_millis(600)),
            git: Some(stub),
            on_progress: Some(std::sync::Arc::new(move |_| {
                progress_tx.send_modify(|n| *n += 1);
            })),
            stall_arm: Some(arm_rx),
        };
        let task = tokio::spawn(execute_admitted_clone(permit, options));

        let mut waited = 0;
        while !started_file.exists() {
            assert!(waited < 500, "fake git never started");
            tokio::time::sleep(Duration::from_millis(20)).await;
            waited += 1;
        }
        arm_tx.send_replace(true);

        // Emit three progress pulses spaced 220ms apart (> 600ms total runtime, each gap < 600ms).
        for (expected, gate) in [(1, &tick1_file), (2, &tick2_file), (3, &finish_file)] {
            tokio::time::sleep(Duration::from_millis(220)).await;
            std::fs::write(gate, "").unwrap();
            tokio::time::timeout(Duration::from_secs(5), async {
                while *progress_rx.borrow_and_update() < expected {
                    progress_rx.changed().await.unwrap();
                }
            })
            .await
            .expect("progress tick observed");
        }

        let result = task.await.unwrap().expect("active clone must not stall");
        assert_eq!(result.cwd.as_str(), dest.display().to_string());
    }

    /// A bare git found through a relative PATH entry is run by its absolute path, never relative to the pinned
    /// folder posix_spawn changes into first.
    #[test]
    fn a_bare_git_on_a_relative_path_entry_resolves_from_the_host_cwd() {
        let cwd = std::env::current_dir().unwrap();
        let dir = tempfile::tempdir_in(&cwd).unwrap();
        let git = dir.path().join("git");
        std::fs::write(
            &git,
            "#!/bin/sh
",
        )
        .unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        let relative = dir
            .path()
            .strip_prefix(&cwd)
            .unwrap()
            .as_os_str()
            .to_owned();
        let mut path_var = std::ffi::OsString::from("/nonexistent-dir:");
        path_var.push(&relative);
        assert_eq!(
            resolve_git(Path::new("git"), Some(path_var)).unwrap(),
            vec![git]
        );
        let missing = resolve_git(Path::new("git"), Some("/nonexistent-dir".into()));
        assert_eq!(missing.unwrap_err().kind(), std::io::ErrorKind::NotFound);
        let sh = resolve_git(Path::new("sh"), None).unwrap().remove(0);
        assert!(
            sh == Path::new("/bin/sh") || sh == Path::new("/usr/bin/sh"),
            "{}",
            sh.display()
        );
    }
    /// As execvp: a git on PATH that cannot be run (here ENOEXEC: no interpreter line) passes the
    /// turn to the next one, and when none runs the error says why.
    #[tokio::test]
    async fn an_unrunnable_git_on_path_gives_way_to_the_next() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("first"), dir.path().join("second"));
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let destination = dir.path().join("dest");
        std::fs::create_dir(&destination).unwrap();
        let (folder, _) = PinnedFolder::open(&destination).unwrap();
        for (bin, body) in [
            (&first, "\u{1}\u{2} not a program\n"),
            (&second, "#!/bin/sh\n: > ran\n"),
        ] {
            let git = bin.join("git");
            std::fs::write(&git, body).unwrap();
            std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // The fakes were just written: retry ETXTBSY as run_clone does (another test may be forking).
        let spawn = |path_var: std::ffi::OsString| {
            for attempt in 1.. {
                match folder.spawn_git_on_path(Path::new("git"), &[], Some(path_var.clone())) {
                    Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && attempt < 10 => {
                        std::thread::sleep(Duration::from_millis(20 * attempt));
                    }
                    result => return result,
                }
            }
            unreachable!()
        };
        let path_var = std::env::join_paths([&first, &second]).unwrap();
        let (child, _stderr) = spawn(path_var).unwrap();
        let mut process = GitProcess {
            child: Some(child),
            claim: std::sync::Arc::new(Claim(u64::MAX - 1)),
        };
        git_exited(&mut process).await;
        assert!(process.settle(false).await.is_some_and(|s| s.success()));
        assert!(destination.join("ran").exists());
        let only_first = std::env::join_paths([&first]).unwrap();
        let error = spawn(only_first).err().unwrap();
        assert_eq!(error.raw_os_error(), Some(libc::ENOEXEC));
        // A git that is there but not executable is EACCES, not a missing git.
        let third = dir.path().join("third");
        std::fs::create_dir(&third).unwrap();
        std::fs::write(
            third.join("git"),
            "#!/bin/sh
",
        )
        .unwrap();
        let only_third = std::env::join_paths([&third]).unwrap();
        let error = spawn(only_third).err().unwrap();
        assert_eq!(error.raw_os_error(), Some(libc::EACCES));
    }

    #[tokio::test]
    async fn fork_fchdir_fallback_runs_in_pinned_folder_passes_env_captures_stderr_and_reports_enoent()
     {
        use std::ffi::CString;
        use std::io::Read as _;
        use std::os::fd::AsRawFd as _;

        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("dest");
        std::fs::create_dir(&destination).unwrap();
        let (folder, _) = PinnedFolder::open(&destination).unwrap();
        std::fs::rename(&destination, dir.path().join("moved")).unwrap();
        std::fs::create_dir(&destination).unwrap();

        let script = dir.path().join("fake-git");
        let body = "#!/bin/sh\n\
            [ -c /dev/fd/0 ] && [ -c /dev/fd/1 ] && n=null-stdio\n\
            { echo \"$GOAT2_FORK_ENV\"\n\
              echo \"$n\"\n\
              [ \"$(ps -o pgid= -p $$ | tr -d ' ')\" = $$ ] && echo own-group\n\
              echo \"$@\"; } > report\n\
            echo 'fork fallback stderr' >&2\n\
            exit 0\n";
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let path_c = CString::new(script.to_str().unwrap()).unwrap();
        let arg0 = CString::new("fake-git").unwrap();
        let arg1 = CString::new("--flag").unwrap();
        let argv = [arg0, arg1];
        let argv_ptrs: Vec<*mut libc::c_char> = argv
            .iter()
            .map(|s| s.as_ptr().cast_mut())
            .chain([std::ptr::null_mut()])
            .collect();
        let env0 = CString::new("GOAT2_FORK_ENV=hello-from-fallback").unwrap();
        let env = [env0];
        let env_ptrs: Vec<*mut libc::c_char> = env
            .iter()
            .map(|s| s.as_ptr().cast_mut())
            .chain([std::ptr::null_mut()])
            .collect();

        // Retry ETXTBSY briefly because the script was just written while other tests may fork.
        let (child, mut reader) = {
            let mut spawned = None;
            for attempt in 1.. {
                let (reader, writer) = std::io::pipe().unwrap();
                let mut pid: libc::pid_t = 0;
                // SAFETY: all CStrings, pointer arrays, and open fds live through the call.
                let rc = unsafe {
                    spawn_with_fork_fchdir(
                        &path_c,
                        &argv_ptrs,
                        &env_ptrs,
                        folder.handle.as_raw_fd(),
                        writer.as_raw_fd(),
                        &mut pid,
                    )
                };
                drop(writer);
                if rc == 0 {
                    spawned = Some((GitChild(pid as u32), reader));
                    break;
                }
                if rc == libc::ETXTBSY && attempt < 10 {
                    std::thread::sleep(Duration::from_millis(20 * attempt));
                    continue;
                }
                panic!("spawn_with_fork_fchdir failed unexpectedly with errno {rc}");
            }
            spawned.unwrap()
        };

        let mut stderr = String::new();
        reader.read_to_string(&mut stderr).unwrap();
        assert_eq!(stderr, "fork fallback stderr\n");

        let mut process = GitProcess {
            child: Some(child),
            claim: std::sync::Arc::new(Claim(u64::MAX - 2)),
        };
        git_exited(&mut process).await;
        let status = process.settle(false).await.unwrap();
        assert!(status.success(), "expected clean exit 0, got {status}");

        assert!(!destination.join("report").exists());
        let report = std::fs::read_to_string(dir.path().join("moved/report")).unwrap();
        assert_eq!(
            report,
            "hello-from-fallback\nnull-stdio\nown-group\n--flag\n"
        );

        // A missing binary returns ENOENT cleanly without leaving a zombie child.
        let missing = CString::new(dir.path().join("no-such-binary").to_str().unwrap()).unwrap();
        let (_reader2, writer2) = std::io::pipe().unwrap();
        let mut missing_pid: libc::pid_t = 0;
        // SAFETY: all CStrings, pointer arrays, and open fds live through the call.
        let rc = unsafe {
            spawn_with_fork_fchdir(
                &missing,
                &argv_ptrs,
                &env_ptrs,
                folder.handle.as_raw_fd(),
                writer2.as_raw_fd(),
                &mut missing_pid,
            )
        };
        drop(writer2);
        assert_eq!(rc, libc::ENOENT);
        assert_eq!(missing_pid, 0);
    }

    /// R-FP-8a macos-nonatomic-cloexec-spawn-race: spawn_git takes the host's spawn lock (for its stderr pipe and for
    /// the spawn), so on macOS (pipe + a separate FD_CLOEXEC) no other guarded spawn can inherit the pipe's write end
    /// and git cannot inherit another site's half-made pipe. This shows spawn_git waits for the lock; it does not tell
    /// the pipe's guard from the spawn's (both are visible in spawn_git_on_path).
    #[test]
    fn spawn_git_waits_for_the_spawn_lock() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("dest");
        std::fs::create_dir(&destination).unwrap();
        let (folder, _) = PinnedFolder::open(&destination).unwrap();
        let git = dir.path().join("fake-git");
        std::fs::write(&git, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();

        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            goat2_engine_api::spawn_guard::spawn_locked(|| {
                held_tx.send(()).unwrap();
                let _ = release_rx.recv_timeout(Duration::from_secs(30));
            });
        });
        held_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the holder takes the spawn lock");

        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let spawner = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let mut attempts = 0u64;
            let result = loop {
                match folder.spawn_git(&git, &[]) {
                    Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                        attempts += 1;
                        std::thread::sleep(Duration::from_millis(20 * attempts));
                    }
                    other => break other,
                }
            };
            done_tx.send(result.map(|(child, _)| child.0)).unwrap();
        });
        // The spawner runs before the window is measured (bounded wait), so a late-scheduled thread cannot pass it.
        started_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the spawner thread starts");
        // While another thread holds the lock, spawn_git must not get past its pipe or its spawn.
        assert!(
            done_rx.recv_timeout(Duration::from_millis(500)).is_err(),
            "spawn_git made its pipe or spawned git while another thread held the spawn lock"
        );
        release_tx.send(()).unwrap();
        let pid = done_rx
            .recv_timeout(Duration::from_secs(30))
            .expect("spawn_git finishes once the lock is free")
            .expect("fake git starts");
        holder.join().unwrap();
        spawner.join().unwrap();
        let mut status = 0;
        // SAFETY: `pid` is our own unreaped child.
        assert_eq!(
            unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) },
            pid as libc::pid_t
        );
    }

    /// R-FP-8a: on macOS posix_spawn runs git with POSIX_SPAWN_CLOEXEC_DEFAULT, so a descriptor another host thread
    /// made without close-on-exec (or has not marked yet) never reaches git; only stdin, stdout and stderr do.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn git_inherits_only_stdio_descriptors_on_macos() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("dest");
        std::fs::create_dir(&destination).unwrap();
        let (folder, _) = PinnedFolder::open(&destination).unwrap();
        let mut fds = [-1 as libc::c_int; 2];
        // SAFETY: `fds` is a valid 2-element array; plain pipe() leaves both ends inheritable on purpose.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        // Owned, so both ends close even when an assertion below fails. Another test's child may inherit them while
        // they are open; nothing reads the pipe, so that holds up no one.
        use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
        // SAFETY: pipe() just returned these two open descriptors and nothing else owns them.
        let (read_end, write_end) =
            unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        let leaked = write_end.as_raw_fd();
        let git = dir.path().join("fake-git");
        let script = format!(
            "#!/bin/sh\nif [ -e /dev/fd/{leaked} ]; then echo inherited > report; else echo closed > report; fi\nexit 0\n"
        );
        std::fs::write(&git, script).unwrap();
        std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
        let options = CloneOptions {
            timeout: None,
            stall_timeout: None,
            git: Some(git),
            on_progress: None,
            stall_arm: None,
        };
        let claim = std::sync::Arc::new(Claim(u64::MAX - 20));
        let mut process = GitProcess { child: None, claim };
        let _ = run_clone(
            &folder,
            "https://example.com/o/r.git",
            &options,
            &mut process,
            None,
        )
        .await;
        drop((read_end, write_end));
        let report = std::fs::read_to_string(destination.join("report")).unwrap();
        assert_eq!(report, "closed\n");
    }
}
