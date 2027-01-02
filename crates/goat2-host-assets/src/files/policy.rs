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
    "gh",
    "github-copilot",
    "gcloud",
    "git",
    "op",
    "stripe",
    "hub",
    "netlify",
    "vercel",
    "sops",
    "age",
];

const MULTI_ACCOUNT_CONFIG_DIRS: &[&str] = &["github-copilot"];
const MULTI_ACCOUNT_HOME_PRIVATE_DIRS: &[&str] =
    &[".cursor", ".grok", ".pi", ".hermes", ".devin", ".kimi"];
const ACCOUNT_PROFILE_EXEMPT_NAMES: &[&str] = &[".pi-hole", "pi-hole"];

/// Matches `base` or a numbered/suffixed account-profile variant (e.g. `.pi-2`, `.grok_work`,
/// `.kimi2`, `gh-work`) without matching unrelated prefixes like `.pip`, `.pi-hole`, or
/// `.cursorrules`.
fn is_account_profile_variant(seg: &str, base: &str) -> bool {
    if ACCOUNT_PROFILE_EXEMPT_NAMES.contains(&seg) {
        return false;
    }
    let Some(rest) = seg.strip_prefix(base) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let bytes = rest.as_bytes();
    if matches!(bytes[0], b'-' | b'_' | b'.') {
        return bytes.len() > 1;
    }
    bytes.iter().all(u8::is_ascii_digit)
}

const SECRET_FILES: &[&str] = &[
    ".netrc",
    "_netrc",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    ".enpassdb",
    ".macaroon",
    ".psafe3",
    "1password-credentials",
    ".sops.yaml",
];
const SECRET_FILE_MARKERS: &[&str] = &[".macaroon", ".psafe3", ".enpassdb"];
const SECRET_FILE_SUBSTRINGS: &[&str] = &["-firebase-adminsdk-", "-recovery-codes"];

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
    let two_part_homes: &[(&str, &str)] = &[
        (".codex", "auth.json"),
        (".claude", ".credentials.json"),
        (".gemini", "oauth_creds.json"),
    ];
    let matches_two = parts.len() >= 2
        && two_part_homes.iter().any(|(dir, file)| {
            is_account_profile_variant(&parts[parts.len() - 2], dir)
                && parts[parts.len() - 1] == *file
        });
    let matches_omo = parts.len() >= 3
        && is_account_profile_variant(&parts[parts.len() - 3], ".omo")
        && parts[parts.len() - 2] == "agent"
        && parts[parts.len() - 1] == "auth.json";
    let matches_opencode = parts.len() >= 4
        && parts[parts.len() - 4] == ".local"
        && parts[parts.len() - 3] == "share"
        && is_account_profile_variant(&parts[parts.len() - 2], "opencode")
        && parts[parts.len() - 1] == "auth.json";
    let matches_gh_hosts = parts.len() >= 3
        && parts[parts.len() - 3] == ".config"
        && is_account_profile_variant(&parts[parts.len() - 2], "gh")
        && parts[parts.len() - 1] == "hosts.yml";
    matches_two
        || matches_omo
        || matches_opencode
        || matches_gh_hosts
        || parts.windows(3).any(|w| {
            is_account_profile_variant(&w[0], ".gemini")
                && w[1].starts_with("antigravity")
                && matches!(
                    w[2].as_str(),
                    "antigravity-oauth-token"
                        | "antigravity-oauth-token-unified"
                        | "jetski-standalone-oauth-token"
                )
        })
}

fn is_home_private_dir_name(dir: &str) -> bool {
    MULTI_ACCOUNT_HOME_PRIVATE_DIRS
        .iter()
        .any(|base| is_account_profile_variant(dir, base))
}

fn is_home_private_dir(path: &Path, parts: &[String]) -> bool {
    if !path.has_root() {
        return false;
    }
    if is_private_cli_dir_in_homes(parts, account_homes()) {
        return true;
    }
    match parts {
        [first, dir, ..] if first == "root" => is_home_private_dir_name(dir),
        [first, _, dir, ..] if first == "home" || first == "users" => is_home_private_dir_name(dir),
        _ => false,
    }
}

/// Whether `parts` sits in a private CLI home directory (`.cursor`, `.grok`, `.pi`, `.hermes`,
/// `.devin`, `.kimi`, or numbered/suffixed account-profile variants) directly inside one of
/// `homes` (normalized segments), so a home on another volume or non-standard path is covered too.
fn is_private_cli_dir_in_homes(parts: &[String], homes: &[Vec<String>]) -> bool {
    homes.iter().any(|home| {
        !home.is_empty()
            && parts.len() > home.len()
            && parts.starts_with(home)
            && is_home_private_dir_name(&parts[home.len()])
    })
}

/// The account's home folder as this process sees it (`HOME`, or `USERPROFILE` on Windows), both
/// as written and canonicalized, read once.
fn account_homes() -> &'static [Vec<String>] {
    static HOMES: std::sync::OnceLock<Vec<Vec<String>>> = std::sync::OnceLock::new();
    HOMES.get_or_init(|| {
        let mut homes = Vec::new();
        for home in goat2_engine_api::home::protected_homes() {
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
const DIFF_SECRET_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".azure",
    ".password-store",
    ".1password",
    ".vault-token",
];

const DIFF_PRIVATE_CLI_DIR_BASES: &[&str] = &[".pi", ".grok", ".hermes", ".devin", ".kimi"];

fn short_name_could_be_secret_in(dirs: &[&str], stem: &str, ext: &str, block_env: bool) -> bool {
    let abbreviates = |long: &str| {
        long.chars()
            .filter(|c| !matches!(c, '.' | ' '))
            .take(6)
            .eq(stem.chars())
    };
    if dirs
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

fn short_name_could_be_secret(stem: &str, ext: &str, block_env: bool) -> bool {
    short_name_could_be_secret_in(SECRET_DIRS, stem, ext, block_env)
}

fn is_always_secret_filename(seg: &str) -> bool {
    if SECRET_FILES.contains(&seg)
        || SECRET_FILE_MARKERS
            .iter()
            .any(|marker| seg.ends_with(marker))
        || SECRET_FILE_SUBSTRINGS
            .iter()
            .any(|marker| seg.contains(marker))
        || SECRET_PREFIXES.iter().any(|p| seg.starts_with(p))
    {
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
            && parts.get(i + 1).is_some_and(|next| {
                SECRET_CONFIG_DIRS.contains(&next.as_str())
                    || MULTI_ACCOUNT_CONFIG_DIRS
                        .iter()
                        .any(|base| is_account_profile_variant(next, base))
            })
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

fn root_is_home_or_ancestor(root: &Path) -> bool {
    let root_parts = normalized_normal_segments(root);
    if root_parts.is_empty() {
        return true;
    }
    if account_homes()
        .iter()
        .any(|home| home.starts_with(&root_parts))
    {
        return true;
    }
    matches!(
        root_parts.as_slice(),
        [first] if matches!(first.as_str(), "home" | "users" | "root")
    ) || matches!(
        root_parts.as_slice(),
        [first, _] if matches!(first.as_str(), "home" | "users")
    )
}

/// Screens a repository-relative diff/status path under `root` against the credential denylist
/// without inspecting `root`'s own parent directories (so repos under `~/code/wallet` or
/// `~/.cursor/worktrees/...` are never blanket-withheld) and omitting generic source folder names
/// such as `wallet` or `keychains`.
pub fn is_secret_repo_relative_path(root: &Path, rel_path: &str) -> bool {
    let trimmed = rel_path.trim().trim_start_matches("./");
    if trimmed.is_empty() {
        return false;
    }
    let normalized = trimmed.replace('\\', "/");
    let parts = normalized_normal_segments(Path::new(&normalized));
    if parts.is_empty() {
        return false;
    }
    if is_coding_credential(&parts) || is_browser_secret(&parts) {
        return true;
    }
    if root_is_home_or_ancestor(root) {
        let joined = root.join(&normalized);
        let full_parts = normalized_normal_segments(&joined);
        if is_home_private_dir(&joined, &full_parts) {
            return true;
        }
    }

    for (i, part) in parts.iter().enumerate() {
        let seg = part.as_str();
        if seg.is_empty() {
            continue;
        }
        if DIFF_SECRET_DIRS.contains(&seg)
            || DIFF_PRIVATE_CLI_DIR_BASES
                .iter()
                .any(|base| is_account_profile_variant(seg, base))
        {
            return true;
        }
        if let Some((stem, ext)) = windows_short_name(seg)
            && short_name_could_be_secret_in(DIFF_SECRET_DIRS, stem, ext, true)
        {
            return true;
        }
        let config_dir = seg == ".config"
            || windows_short_name(seg)
                .is_some_and(|(stem, ext)| stem == "config" && ext.is_empty());
        if config_dir
            && parts.get(i + 1).is_some_and(|next| {
                SECRET_CONFIG_DIRS.contains(&next.as_str())
                    || MULTI_ACCOUNT_CONFIG_DIRS
                        .iter()
                        .any(|base| is_account_profile_variant(next, base))
            })
        {
            return true;
        }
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
        if is_always_secret_filename(seg) || is_env_secret_name(seg) {
            return true;
        }
    }
    false
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
