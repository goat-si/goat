//! Unified filesystem access policy for workspace document reads, directory listings,
//! host media assets, and agent attachments.
//!
//! Centralizes:
//! - [`AccessPurpose`]: distinguishes workspace-confined writes/tools from owner document reads
//!   and capability-URL media serving.
//! - [`is_sensitive_path`]: canonical, cross-platform credential/secret denylist checked both
//!   lexically (pre-`canonicalize`, preventing existence/permission oracles) and on canonical paths.
//! - [`ThreadInternalScope`] & [`classify_internal_subpath`]: splits GOAT's own data directory
//!   into strictly blocked host secrets vs read-only user-readable zones (globally `skills/`,
//!   `memory/`, `docs/`, `plans/`, `notes/`, and thread-scoped `threads/<tid>/artifacts/` plus
//!   live Antigravity `brain/<uuid>/` minus `.system_generated/{logs,subagents}`).

use std::ffi::OsStr;
use std::path::{Component, Path};

use goat2_contracts::{EngineDriver, ThreadCard, ThreadId};

/// Explicit purpose of a filesystem read, listing, or asset minting operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessPurpose {
    /// Owner opened a document or listed a folder strictly inside the active workspace (`cwd`).
    /// Keeps in-workspace `.env` readable (GOAT 1 parity) while blocking all credentials/keys/stores.
    WorkspaceDocumentRead,
    /// Owner opened an out-of-workspace document, `~/` path, or external symlink target.
    /// Blocks non-template `.env`/`.env.*` in addition to all credential/secret paths.
    ExternalDocumentRead,
    /// Capability-URL media/preview asset (`workspace_asset_url`, `HostMediaFile`, `agent_files`).
    /// Blocks non-template `.env`/`.env.*` and all credential/secret paths everywhere.
    MediaAsset,
    /// Strictly workspace-confined operations (`workspace_write_file`, MCP `read_anchored`,
    /// workspace-only `list`, `search`, `watch`).
    WorkspaceConfined,
}

/// Thread-scoped read-only internal zones under GOAT's own data directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadInternalScope {
    /// Exact plain folder name of the requesting thread (`<internal>/threads/<tid>/artifacts/**`).
    pub thread_id: Option<String>,
    /// Exact path components under `<internal>` for the requesting thread's live Antigravity brain
    /// (`["providers", "antigravity", <sha256>, "antigravity-acp", "brain", <uuid>]`).
    pub antigravity_brain_rel: Option<Vec<String>>,
}

impl ThreadInternalScope {
    /// Builds a thread-scoped internal read policy from a live thread card.
    pub fn from_card(thread_id: &ThreadId, card: Option<&ThreadCard>) -> Self {
        let tid = thread_id.as_str();
        let plain_tid = !tid.is_empty()
            && tid.len() <= 128
            && !tid.starts_with('.')
            && tid
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        let thread_id = plain_tid.then(|| tid.to_owned());

        let antigravity_brain_rel = card.and_then(|card| {
            let engine_ref = card.engine_ref.as_ref()?;
            if engine_ref.driver != EngineDriver::Antigravity {
                return None;
            }
            let id = &engine_ref.id;
            let is_uuid = id.len() == 36
                && id.bytes().enumerate().all(|(i, b)| {
                    if [8, 13, 18, 23].contains(&i) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    }
                });
            if !is_uuid {
                return None;
            }
            use sha2::Digest;
            let hash: String =
                sha2::Sha256::digest(card.engine.provider_instance_id.as_str().as_bytes())
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect();
            Some(vec![
                "providers".to_owned(),
                "antigravity".to_owned(),
                hash,
                "antigravity-acp".to_owned(),
                "brain".to_owned(),
                id.to_ascii_lowercase(),
            ])
        });

        Self {
            thread_id,
            antigravity_brain_rel,
        }
    }
}

/// Classification of a relative path inside GOAT's internal data directory (`<internal>/...`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InternalSubpathKind {
    /// Read-only user-facing documentation/artifact/memory/skill/brain content.
    UserReadable,
    /// Intermediate directory leading to a thread-scoped `UserReadable` zone (allowed ONLY as an
    /// intermediate component while walking forward, never as a final read/list target).
    AllowedPrefix,
    /// Host-owned state, credentials, logs, databases, or another thread's data.
    Secret,
}

const GLOBAL_READABLE_INTERNAL_DIRS: &[&str] = &["skills", "memory", "docs", "plans", "notes"];

/// Classifies normalized path segments strictly below `<internal>` (excluding `worktrees`, which
/// `InternalGuard` classifies separately).
pub(crate) fn classify_internal_subpath(
    segments: &[String],
    scope: Option<&ThreadInternalScope>,
) -> InternalSubpathKind {
    if segments.is_empty() {
        return InternalSubpathKind::Secret;
    }
    let first = segments[0].as_str();
    if GLOBAL_READABLE_INTERNAL_DIRS.contains(&first) {
        return InternalSubpathKind::UserReadable;
    }

    let Some(scope) = scope else {
        return InternalSubpathKind::Secret;
    };

    // Thread-scoped artifacts: `threads/<tid>/artifacts/**`
    if first == "threads"
        && let Some(expected_tid) = scope.thread_id.as_deref()
    {
        let expected_tid_norm = normalize_segment(expected_tid);
        match segments.len() {
            1 => return InternalSubpathKind::AllowedPrefix,
            2 => {
                if segments[1] == expected_tid_norm {
                    return InternalSubpathKind::AllowedPrefix;
                }
            }
            _ => {
                if segments[1] == expected_tid_norm && segments[2] == "artifacts" {
                    return InternalSubpathKind::UserReadable;
                }
            }
        }
    }

    // Thread-scoped live Antigravity brain:
    // `providers/antigravity/<sha256>/antigravity-acp/brain/<uuid>/**`
    // excluding `.system_generated/logs` and `.system_generated/subagents`.
    if let Some(prefix) = scope.antigravity_brain_rel.as_deref() {
        let matches_len = segments.len().min(prefix.len());
        let matches_prefix = segments
            .iter()
            .take(matches_len)
            .zip(prefix.iter())
            .all(|(seg, expected)| *seg == normalize_segment(expected));
        if matches_prefix {
            if segments.len() < prefix.len() {
                return InternalSubpathKind::AllowedPrefix;
            }
            let tail = &segments[prefix.len()..];
            if tail.len() >= 2
                && tail[0] == ".system_generated"
                && (tail[1] == "logs" || tail[1] == "subagents")
            {
                return InternalSubpathKind::Secret;
            }
            return InternalSubpathKind::UserReadable;
        }
    }

    InternalSubpathKind::Secret
}

/// Normalizes one path segment across POSIX/APFS/NTFS: strips NTFS `:stream` suffixes, trims
/// trailing dots and spaces (Windows name canonicalization), and lowercases.
pub(crate) fn normalize_segment(raw: &str) -> String {
    let without_stream = raw.split(':').next().unwrap_or("");
    without_stream.trim_end_matches(['.', ' ']).to_lowercase()
}

/// Normalizes a path's `Component::Normal` segments via [`normalize_segment`].
pub(crate) fn normalized_normal_segments(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(normalize_segment(&s.to_string_lossy())),
            _ => None,
        })
        .collect()
}

const SECRET_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".azure",
    ".password-store",
    ".1password",
    "keychains",
    "keyrings",
    "wallet",
    ".git",
    "git~1",
    ".vault-token",
];

const SECRET_CONFIG_DIRS: &[&str] = &[
    "gh", "gcloud", "git", "op", "stripe", "hub", "netlify", "vercel", "sops", "age",
];

const SECRET_FILES: &[&str] = &[".netrc", "_netrc", ".git-credentials", ".npmrc", ".pypirc"];

const SECRET_PREFIXES: &[&str] = &["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "id_xmss"];

const SECRET_EXTENSIONS: &[&str] = &[
    "pem",
    "key",
    "p12",
    "pfx",
    "jks",
    "keystore",
    "kdbx",
    "ppk",
    "keychain",
    "keychain-db",
    "agekey",
];

const ENV_ALLOWED: &[&str] = &[".env.example", ".env.sample", ".env.template"];

const BROWSER_SECRET_FILES: &[&str] = &[
    "cookies",
    "login data",
    "login data for account",
    "web data",
    "local state",
];
const FIREFOX_SECRET_FILES: &[&str] = &[
    "logins.json",
    "key4.db",
    "key3.db",
    "cookies.sqlite",
    "signons.sqlite",
];

fn is_coding_credential(parts: &[String]) -> bool {
    let suffixes: &[&[&str]] = &[
        &[".codex", "auth.json"],
        &[".claude", ".credentials.json"],
        &[".gemini", "oauth_creds.json"],
        &[".local", "share", "opencode", "auth.json"],
    ];
    suffixes.iter().any(|suffix| {
        parts.len() >= suffix.len()
            && parts[parts.len() - suffix.len()..]
                .iter()
                .map(String::as_str)
                .eq(suffix.iter().copied())
    }) || parts.windows(3).any(|w| {
        w[0] == ".gemini"
            && w[1].starts_with("antigravity")
            && matches!(
                w[2].as_str(),
                "antigravity-oauth-token" | "jetski-standalone-oauth-token"
            )
    })
}

fn is_home_private_dir(path: &Path, parts: &[String]) -> bool {
    if !path.has_root() {
        return false;
    }
    if is_private_cli_dir_in_homes(parts, account_homes()) {
        return true;
    }
    match parts {
        [first, dir, ..] if first == "root" => matches!(dir.as_str(), ".cursor" | ".grok"),
        [first, _, dir, ..] if first == "home" || first == "users" => {
            matches!(dir.as_str(), ".cursor" | ".grok")
        }
        _ => false,
    }
}

/// Whether `parts` sits in `.cursor` or `.grok` directly inside one of `homes` (normalized
/// segments), so a home on another volume or in a non-standard place is covered too.
fn is_private_cli_dir_in_homes(parts: &[String], homes: &[Vec<String>]) -> bool {
    homes.iter().any(|home| {
        !home.is_empty()
            && parts.len() > home.len()
            && parts.starts_with(home)
            && matches!(parts[home.len()].as_str(), ".cursor" | ".grok")
    })
}

/// The account's home folder as this process sees it (`HOME`, or `USERPROFILE` on Windows), both
/// as written and canonicalized, read once.
fn account_homes() -> &'static [Vec<String>] {
    static HOMES: std::sync::OnceLock<Vec<Vec<String>>> = std::sync::OnceLock::new();
    HOMES.get_or_init(|| {
        let mut homes = Vec::new();
        for name in ["HOME", "USERPROFILE"] {
            let Some(raw) = std::env::var_os(name) else {
                continue;
            };
            let home = std::path::PathBuf::from(raw);
            if !home.is_absolute() {
                continue;
            }
            if let Ok(canonical) = home.canonicalize() {
                homes.push(normalized_normal_segments(&canonical));
            }
            homes.push(normalized_normal_segments(&home));
        }
        homes.retain(|home| !home.is_empty());
        homes.sort();
        homes.dedup();
        homes
    })
}

fn is_browser_secret(parts: &[String]) -> bool {
    // SQLite keeps recent writes in `-wal`/`-journal` files and an index in `-shm` beside the
    // database, so they hold the same records.
    let chromium = [
        &["appdata", "local", "google", "chrome", "user data"][..],
        &["appdata", "local", "microsoft", "edge", "user data"],
        &[
            "appdata",
            "local",
            "bravesoftware",
            "brave-browser",
            "user data",
        ],
        &["appdata", "local", "chromium", "user data"],
        &[".config", "google-chrome"],
        &[".config", "chromium"],
        &[".config", "bravesoftware"],
        &[".config", "microsoft-edge"],
        &["library", "application support", "google", "chrome"],
        &["library", "application support", "microsoft edge"],
        &["library", "application support", "bravesoftware"],
        &["library", "application support", "chromium"],
    ];
    let firefox = [
        &["appdata", "roaming", "mozilla", "firefox"][..],
        &[".mozilla", "firefox"],
        &["library", "application support", "firefox"],
    ];
    for roots in [
        (&chromium[..], BROWSER_SECRET_FILES),
        (&firefox[..], FIREFOX_SECRET_FILES),
    ] {
        for root in roots.0 {
            for (i, window) in parts.windows(root.len()).enumerate() {
                if window.iter().map(String::as_str).eq(root.iter().copied())
                    && parts[i + root.len()..]
                        .iter()
                        .any(|s| roots.1.contains(&without_sqlite_sidecar(s)))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// A segment with any SQLite sidecar suffix removed (`cookies-wal` -> `cookies`).
fn without_sqlite_sidecar(seg: &str) -> &str {
    ["-wal", "-journal", "-shm"]
        .iter()
        .find_map(|suffix| seg.strip_suffix(suffix))
        .unwrap_or(seg)
}

fn is_env_secret_name(seg: &str) -> bool {
    (seg == ".env" || seg.starts_with(".env.")) && !ENV_ALLOWED.contains(&seg)
}

/// A Windows 8.3 alias segment (`ssh~1`, `id_ed2~1.pub`, `env~1.loc`, lowercased): its stem (at
/// most six characters before `~`) and extension (at most three characters).
fn windows_short_name(seg: &str) -> Option<(&str, &str)> {
    let (base, ext) = seg.split_once('.').unwrap_or((seg, ""));
    let (stem, number) = base.rsplit_once('~')?;
    let valid = !stem.is_empty()
        && stem.len() <= 6
        && !number.is_empty()
        && number.len() <= 6
        && number.bytes().all(|b| b.is_ascii_digit())
        && ext.len() <= 3
        && !ext.contains('.');
    valid.then_some((stem, ext))
}

/// Whether an 8.3 alias could stand for a secret directory or file name (NTFS opens `SSH~1` as
/// `.ssh`). Windows keeps the first six characters left after dropping dots and spaces, so the
/// alias of `.git-credentials` is `GIT-CR~1` and that of `.env.local` is `ENV~1.LOC`; the `.env`
/// templates (`.EXA`, `.SAM`, `.TEM`) stay readable and `.env` itself follows [AccessPurpose].
fn short_name_could_be_secret(stem: &str, ext: &str, block_env: bool) -> bool {
    let abbreviates = |long: &str| {
        long.chars()
            .filter(|c| !matches!(c, '.' | ' '))
            .take(6)
            .eq(stem.chars())
    };
    if SECRET_DIRS
        .iter()
        .chain(SECRET_FILES)
        .chain(SECRET_PREFIXES)
        .any(|name| abbreviates(name))
    {
        return true;
    }
    // 8.3 keeps three characters of an extension: `.kdbx` shows as `.KDB`, `.agekey` as `.AGE`
    // (whole three-letter extensions such as `.PEM` are refused by [is_always_secret_filename]).
    if !ext.is_empty()
        && SECRET_EXTENSIONS
            .iter()
            .any(|secret| secret.len() > 3 && secret.starts_with(ext) && ext.len() == 3)
    {
        return true;
    }
    block_env && abbreviates(".env") && !matches!(ext, "exa" | "sam" | "tem")
}

fn is_always_secret_filename(seg: &str) -> bool {
    if SECRET_FILES.contains(&seg) || SECRET_PREFIXES.iter().any(|p| seg.starts_with(p)) {
        return true;
    }
    Path::new(seg)
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| SECRET_EXTENSIONS.contains(&ext))
}

/// System pseudo-paths (`/dev/fd`, `/proc/...`) that must never be read or listed.
pub(crate) fn is_forbidden_system_path(path: &Path) -> bool {
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
    #[cfg(unix)]
    {
        let mut comps = path.components();
        if !matches!(comps.next(), Some(Component::RootDir)) {
            return false;
        }
        let Some(Component::Normal(first)) = comps.next() else {
            return false;
        };
        let Some(Component::Normal(second)) = comps.next() else {
            return false;
        };
        let first = normalize_segment(&first.to_string_lossy());
        let second = normalize_segment(&second.to_string_lossy());
        if first == "dev" && second == "fd" {
            return true;
        }
        if first == "proc"
            && (second == "self" || second == "thread-self" || second.parse::<u32>().is_ok())
            && let Some(Component::Normal(third)) = comps.next()
        {
            let third = normalize_segment(&third.to_string_lossy());
            if matches!(third.as_str(), "fd" | "fdinfo" | "environ" | "mem" | "maps") {
                return true;
            }
        }
        false
    }
}

/// OS shadow password databases (`/etc/shadow`, `/etc/master.passwd`, and macOS `/private/etc/...`).
fn is_os_password_store_path(path: &Path) -> bool {
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
    #[cfg(unix)]
    {
        let mut comps = path.components();
        if !matches!(comps.next(), Some(Component::RootDir)) {
            return false;
        }
        let Some(Component::Normal(first)) = comps.next() else {
            return false;
        };
        let Some(Component::Normal(second)) = comps.next() else {
            return false;
        };
        let first = normalize_segment(&first.to_string_lossy());
        let second = normalize_segment(&second.to_string_lossy());
        if first == "etc" && matches!(second.as_str(), "shadow" | "master.passwd") {
            return true;
        }
        if first == "private"
            && second == "etc"
            && let Some(Component::Normal(third)) = comps.next()
        {
            let third = normalize_segment(&third.to_string_lossy());
            if matches!(third.as_str(), "shadow" | "master.passwd") {
                return true;
            }
        }
        false
    }
}

/// Returns `true` if `path` touches any credential store, private key, OS vault, or secret file
/// disallowed under `purpose`.
///
/// Checked across **every** segment (not only the leaf) after stripping NTFS `:stream` suffixes
/// and trailing dots/spaces so probes like `id_rsa/..` or `.env.` fail before `canonicalize`
/// with zero existence or `ENOTDIR` oracle.
pub fn is_sensitive_path(path: &Path, purpose: AccessPurpose) -> bool {
    if is_forbidden_system_path(path) || is_os_password_store_path(path) {
        return true;
    }
    let parts = normalized_normal_segments(path);
    let block_env = purpose != AccessPurpose::WorkspaceDocumentRead;
    if is_coding_credential(&parts)
        || is_home_private_dir(path, &parts)
        || is_browser_secret(&parts)
    {
        return true;
    }

    for (i, part) in parts.iter().enumerate() {
        let seg = part.as_str();
        if seg.is_empty() {
            continue;
        }
        if SECRET_DIRS.contains(&seg) {
            return true;
        }
        if let Some((stem, ext)) = windows_short_name(seg)
            && short_name_could_be_secret(stem, ext, block_env)
        {
            return true;
        }
        // `.config` or its 8.3 alias `CONFIG~1`.
        let config_dir = seg == ".config"
            || windows_short_name(seg)
                .is_some_and(|(stem, ext)| stem == "config" && ext.is_empty());
        if config_dir
            && parts
                .get(i + 1)
                .is_some_and(|next| SECRET_CONFIG_DIRS.contains(&next.as_str()))
        {
            return true;
        }
        // macOS user Library secret subtrees: `Library/Keychains`, `Library/Cookies`,
        // and browser Cookies / Login Data under `Library/Application Support/...`.
        if seg == "library" {
            if parts
                .get(i + 1)
                .is_some_and(|next| matches!(next.as_str(), "keychains" | "cookies"))
            {
                return true;
            }
            if parts
                .get(i + 1)
                .is_some_and(|next| next.as_str() == "application support")
                && parts
                    .iter()
                    .skip(i + 2)
                    .any(|tail| BROWSER_SECRET_FILES.contains(&without_sqlite_sidecar(tail)))
            {
                return true;
            }
        }
        // Windows credential vaults: `AppData/{Local,Roaming}/Microsoft/{Credentials,Protect}`.
        if seg == "appdata"
            && parts
                .get(i + 1)
                .is_some_and(|next| matches!(next.as_str(), "local" | "roaming"))
            && parts
                .get(i + 2)
                .is_some_and(|next| next.as_str() == "microsoft")
            && parts
                .get(i + 3)
                .is_some_and(|next| matches!(next.as_str(), "credentials" | "protect"))
        {
            return true;
        }
        if is_always_secret_filename(seg) {
            return true;
        }
        if block_env && is_env_secret_name(seg) {
            return true;
        }
    }
    false
}

/// Strict secret check (blocks `.env`/`.env.*` non-template everywhere) used by agent attachments
/// and capability-URL media minting.
pub fn is_secret_path_strict(path: &Path) -> bool {
    is_sensitive_path(path, AccessPurpose::MediaAsset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coding_credentials_are_blocked_for_every_purpose() {
        let paths = [
            "/Users/u/.codex/auth.json",
            "/tmp/.CODEX/AUTH.JSON.",
            "/tmp/.codex/auth.json::$DATA",
            "/tmp/.claude/.credentials.json",
            "/tmp/.gemini/oauth_creds.json",
            "/tmp/.gemini/antigravity/antigravity-oauth-token",
            "/tmp/.gemini/antigravity-extra/jetski-standalone-oauth-token",
            "/tmp/.local/share/opencode/auth.json",
            "/Users/u/.cursor/rules/a.mdc",
            "/home/u/.grok/config",
            "/root/.cursor/config",
        ];
        let purposes = [
            AccessPurpose::WorkspaceDocumentRead,
            AccessPurpose::ExternalDocumentRead,
            AccessPurpose::MediaAsset,
            AccessPurpose::WorkspaceConfined,
        ];
        let mut failures = Vec::new();
        for path in paths {
            for purpose in purposes {
                if !is_sensitive_path(Path::new(path), purpose) {
                    failures.push(format!("{path}: {purpose:?}"));
                }
            }
        }
        assert!(failures.is_empty(), "unblocked credentials: {failures:?}");
        for path in [
            "/repo/.cursor/rules/x.mdc",
            "/repo/.grok/config",
            "/tmp/.codex/settings.json",
            "/tmp/.gemini/other/oauth_creds.json",
            "repo/.cursor/rules/x.mdc",
        ] {
            for purpose in purposes {
                assert!(
                    !is_sensitive_path(Path::new(path), purpose),
                    "unexpected block: {path}"
                );
            }
        }
        #[cfg(windows)]
        assert!(is_sensitive_path(
            Path::new(r"C:\Users\u\.cursor\config"),
            AccessPurpose::MediaAsset
        ));
    }

    #[test]
    fn private_cli_dirs_are_blocked_under_the_account_home_wherever_it_is_mounted() {
        let homes = vec![normalized_normal_segments(Path::new(
            "/Volumes/Data/Users/alice",
        ))];
        for path in [
            "/Volumes/Data/Users/alice/.cursor/mcp.json",
            "/Volumes/Data/Users/Alice/.GROK/config",
        ] {
            assert!(
                is_private_cli_dir_in_homes(&normalized_normal_segments(Path::new(path)), &homes),
                "expected blocked: {path}"
            );
        }
        for path in [
            "/Volumes/Data/Users/alice/repo/.cursor/rules/x.mdc",
            "/Volumes/Data/Users/bob/.cursor/mcp.json",
            "/Volumes/Data/Users/alice/.cursorrules",
        ] {
            assert!(
                !is_private_cli_dir_in_homes(&normalized_normal_segments(Path::new(path)), &homes),
                "unexpected block: {path}"
            );
        }
    }

    #[test]
    fn browser_profile_secrets_are_blocked() {
        let chromium_roots = [
            "/Users/u/AppData/Local/Google/Chrome/User Data",
            "/Users/u/AppData/Local/Microsoft/Edge/User Data",
            "/Users/u/AppData/Local/BraveSoftware/Brave-Browser/User Data",
            "/Users/u/AppData/Local/Chromium/User Data",
            "/home/u/.config/google-chrome",
            "/home/u/.config/chromium",
            "/home/u/.config/BraveSoftware",
            "/home/u/.config/microsoft-edge",
            "/Users/u/Library/Application Support/Google/Chrome",
        ];
        let firefox_roots = [
            "/Users/u/AppData/Roaming/Mozilla/Firefox",
            "/home/u/.mozilla/firefox",
            "/Users/u/Library/Application Support/Firefox",
        ];
        let mut failures = Vec::new();
        for (roots, names) in [
            (
                &chromium_roots[..],
                &[
                    "Cookies",
                    "Network/Cookies",
                    "Login Data",
                    "Login Data For Account",
                    "Web Data",
                    "Local State",
                ][..],
            ),
            (
                &firefox_roots[..],
                &[
                    "logins.json",
                    "key4.db",
                    "key3.db",
                    "cookies.sqlite",
                    "signons.sqlite",
                ][..],
            ),
        ] {
            for root in roots {
                for name in names {
                    for sidecar in ["", "-wal", "-journal", "-shm"] {
                        let path = format!("{root}/Default/{name}{sidecar}");
                        for purpose in [
                            AccessPurpose::ExternalDocumentRead,
                            AccessPurpose::MediaAsset,
                        ] {
                            if !is_sensitive_path(Path::new(&path), purpose) {
                                failures.push(format!("{path}: {purpose:?}"));
                            }
                        }
                    }
                }
                for name in ["Bookmarks", "Preferences"] {
                    let path = format!("{root}/Default/{name}");
                    for purpose in [
                        AccessPurpose::ExternalDocumentRead,
                        AccessPurpose::MediaAsset,
                    ] {
                        assert!(
                            !is_sensitive_path(Path::new(&path), purpose),
                            "unexpected block: {path}"
                        );
                    }
                }
            }
        }
        assert!(is_sensitive_path(
            Path::new("/home/u/.config/chromium/Local State"),
            AccessPurpose::MediaAsset
        ));
        assert!(!is_sensitive_path(
            Path::new("/tmp/cookies"),
            AccessPurpose::MediaAsset
        ));
        assert!(
            failures.is_empty(),
            "unblocked browser secrets: {failures:?}"
        );
    }

    #[test]
    fn sensitive_policy_blocks_credentials_and_ntfs_suffix_tricks() {
        for path in [
            "/Users/u/.ssh/id_ed25519",
            "/Users/u/.ssh/missing",
            "/Users/u/.aws/credentials",
            "/Users/u/.gnupg/secring.gpg",
            "/Users/u/.kube/config",
            "/Users/u/.docker/config.json",
            "/Users/u/.config/gh/hosts.yml",
            "/Users/u/.config/gcloud/credentials.db",
            "/Users/u/Library/Keychains/login.keychain-db",
            "/Users/u/Library/Cookies/Cookies.binarycookies",
            "/Users/u/Library/Application Support/Google/Chrome/Default/Login Data",
            "/Users/u/AppData/Roaming/Microsoft/Credentials/vault",
            "/Users/u/AppData/Local/Microsoft/Protect/key",
            "/tmp/server.pem",
            "/tmp/tls.key",
            "/tmp/id_rsa/..",
            "/tmp/.env.",
            "/tmp/.env::$DATA",
            "/tmp/id_ed25519:stream",
            "/tmp/.SSH /config",
            "/Users/u/.netrc",
            "/Users/u/.npmrc",
        ] {
            assert!(
                is_sensitive_path(Path::new(path), AccessPurpose::ExternalDocumentRead),
                "expected sensitive path blocked: {path}"
            );
            assert!(
                is_sensitive_path(Path::new(path), AccessPurpose::MediaAsset),
                "expected media asset blocked: {path}"
            );
        }
        #[cfg(unix)]
        for sys in [
            "/dev/fd/3",
            "/proc/self/environ",
            "/proc/1/fd/0",
            "/etc/shadow",
            "/etc/master.passwd",
        ] {
            assert!(
                is_sensitive_path(Path::new(sys), AccessPurpose::WorkspaceDocumentRead),
                "expected system path blocked: {sys}"
            );
        }
    }

    #[test]
    fn env_policy_allows_in_workspace_doc_read_and_templates_everywhere() {
        let env_path = Path::new("/repo/.env");
        assert!(!is_sensitive_path(
            env_path,
            AccessPurpose::WorkspaceDocumentRead
        ));
        assert!(is_sensitive_path(
            env_path,
            AccessPurpose::ExternalDocumentRead
        ));
        assert!(is_sensitive_path(env_path, AccessPurpose::MediaAsset));

        for template in [
            "/other/.env.example",
            "/other/.env.sample",
            "/other/.env.template",
        ] {
            assert!(!is_sensitive_path(
                Path::new(template),
                AccessPurpose::ExternalDocumentRead
            ));
            assert!(!is_sensitive_path(
                Path::new(template),
                AccessPurpose::MediaAsset
            ));
        }

        // Hidden non-secret dot-folders like `.gestalt/` are always allowed.
        for ok in [
            "/Users/u/.gestalt/doc.md",
            "/Users/u/.gestalt/shot.png",
            "/Users/u/Developer/iosforge/preview.png",
            "/tmp/rendered-sheet.png",
        ] {
            assert!(!is_sensitive_path(
                Path::new(ok),
                AccessPurpose::ExternalDocumentRead
            ));
            assert!(!is_sensitive_path(Path::new(ok), AccessPurpose::MediaAsset));
        }
    }

    /// RC-DOC (Windows normalization, before realpath): NTFS answers an 8.3 alias (`SSH~1` for
    /// `.ssh`, `ID_ED2~1.PUB` for `id_ed25519.pub`) as the long name, so the lexical check refuses an
    /// alias that could stand for a secret name instead of leaving it to the canonical check (which
    /// would make the refusal an existence oracle). Segments are lowercased before the check.
    #[test]
    fn windows_short_name_aliases_of_secrets_are_refused_before_realpath() {
        for path in [
            "/Users/u/SSH~1/config",
            "/Users/u/ssh~2/known_hosts",
            "/Users/u/AWS~1/credentials",
            "/Users/u/GNUPG~1/pubring.kbx",
            "/Users/u/DOCKER~1/config.json",
            "/Users/u/PASSWO~1/x.gpg",
            "/Users/u/1PASSW~1/data",
            "/tmp/ID_ED2~1",
            "/tmp/ID_ED2~1.PUB",
            "/tmp/ID_ECD~1",
            "/Users/u/GIT-CR~1",
            "/Users/u/NETRC~1",
            "/repo/GIT~2/config",
            "/other/ENV~1.LOC",
            "/other/ENV~1",
            "/Users/u/CONFIG~1/gh/hosts.yml",
            "/tmp/SOMETH~1.PEM",
            "/tmp/LOGIN~1.KEY",
            "/tmp/VAULT~1.KDB",
            "/tmp/RECIPI~1.AGE",
        ] {
            for purpose in [
                AccessPurpose::ExternalDocumentRead,
                AccessPurpose::MediaAsset,
            ] {
                assert!(
                    is_sensitive_path(Path::new(path), purpose),
                    "expected alias blocked: {path} {purpose:?}"
                );
            }
        }
        // An in-workspace `.env` alias reads like the `.env` it names; template aliases stay readable.
        assert!(!is_sensitive_path(
            Path::new("/repo/ENV~1.LOC"),
            AccessPurpose::WorkspaceDocumentRead
        ));
        for ok in [
            "/Users/u/PROGRA~1/x.png",
            "/Users/u/DOCUME~1/report.txt",
            "/tmp/README~1.MD",
            "/tmp/name~x/a.png",
            "/tmp/SSHFOO~1/a.png",
            "/tmp/IMAGE~1.PNG",
            "/other/ENV~1.EXA",
            "/other/ENV~1.SAM",
            "/other/ENV~1.TEM",
        ] {
            assert!(
                !is_sensitive_path(Path::new(ok), AccessPurpose::MediaAsset),
                "unexpected block: {ok}"
            );
        }
    }

    #[test]
    fn internal_subpath_classification_is_thread_scoped() {
        let scope = ThreadInternalScope {
            thread_id: Some("thr-a".into()),
            antigravity_brain_rel: Some(vec![
                "providers".into(),
                "antigravity".into(),
                "deadbeef".into(),
                "antigravity-acp".into(),
                "brain".into(),
                "01234567-89ab-cdef-0123-456789abcdef".into(),
            ]),
        };
        let segs = |parts: &[&str]| {
            parts
                .iter()
                .map(|s| normalize_segment(s))
                .collect::<Vec<_>>()
        };

        assert_eq!(
            classify_internal_subpath(&segs(&["skills", "dev", "SKILL.md"]), None),
            InternalSubpathKind::UserReadable
        );
        assert_eq!(
            classify_internal_subpath(&segs(&["memory", "USER.md"]), None),
            InternalSubpathKind::UserReadable
        );
        assert_eq!(
            classify_internal_subpath(&segs(&["secrets", "token"]), Some(&scope)),
            InternalSubpathKind::Secret
        );
        assert_eq!(
            classify_internal_subpath(
                &segs(&["threads", "thr-a", "artifacts", "plan.md"]),
                Some(&scope)
            ),
            InternalSubpathKind::UserReadable
        );
        assert_eq!(
            classify_internal_subpath(&segs(&["threads", "thr-a", "card.json"]), Some(&scope)),
            InternalSubpathKind::Secret
        );
        assert_eq!(
            classify_internal_subpath(
                &segs(&["threads", "thr-b", "artifacts", "plan.md"]),
                Some(&scope)
            ),
            InternalSubpathKind::Secret
        );
        assert_eq!(
            classify_internal_subpath(&segs(&["threads", "thr-a"]), Some(&scope)),
            InternalSubpathKind::AllowedPrefix
        );
        assert_eq!(
            classify_internal_subpath(
                &segs(&[
                    "providers",
                    "antigravity",
                    "deadbeef",
                    "antigravity-acp",
                    "brain",
                    "01234567-89ab-cdef-0123-456789abcdef",
                    "spec.md"
                ]),
                Some(&scope)
            ),
            InternalSubpathKind::UserReadable
        );
        assert_eq!(
            classify_internal_subpath(
                &segs(&[
                    "providers",
                    "antigravity",
                    "deadbeef",
                    "antigravity-acp",
                    "brain",
                    "01234567-89ab-cdef-0123-456789abcdef",
                    ".system_generated",
                    "logs",
                    "transcript.jsonl"
                ]),
                Some(&scope)
            ),
            InternalSubpathKind::Secret
        );
        assert_eq!(
            classify_internal_subpath(
                &segs(&[
                    "providers",
                    "antigravity",
                    "deadbeef",
                    "antigravity-acp",
                    "acp_token.json"
                ]),
                Some(&scope)
            ),
            InternalSubpathKind::Secret
        );
    }
}
