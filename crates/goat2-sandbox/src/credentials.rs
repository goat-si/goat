//! Mask credential paths and environment keys while keeping GOAT worktrees and Cargo tools usable.

use std::path::{Path, PathBuf};

/// Classification of a masked credential path target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CredentialMaskKind {
    /// Directory masked as a whole subtree (`(subpath ...)` on Seatbelt, `--tmpfs` on bwrap).
    Directory,
    /// Regular file masked individually (`(literal ...)` on Seatbelt, `--ro-bind-data` on bwrap).
    File,
}

/// One resolved credential masking target.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CredentialMaskTarget {
    pub path: PathBuf,
    pub kind: CredentialMaskKind,
}

/// Mask sensitive subtrees individually so `.goat2*` worktrees remain usable.
pub const UNIX_CREDENTIAL_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".azure",
    ".password-store",
    ".1password",
    ".pi",
    ".grok",
    ".hermes",
    ".devin",
    ".kimi",
    ".config/gh",
    ".config/github-copilot",
    ".config/gcloud",
    ".config/op",
    ".config/sops",
    ".config/age",
    ".local/share/keyrings",
    ".goat2/secrets",
    ".goat2/secret-files",
    ".goat2/auth",
    ".goat2/tokens",
    ".goat2/state",
    ".goat2/providers",
    ".goat2/keys",
    ".goat2/audit",
    ".goat2/pen",
    ".goat2/mesh",
    ".goat2/forge-credentials",
    ".goat2/mcp-keys",
    ".goat2/claude-home",
    ".goat2/provider-homes",
    ".goat2/owh-secrets",
    ".goat2/chrome-bridge",
    ".goat2/cloud",
    ".goat2/run",
    ".goat2/cache/mcp-lazy",
    ".goat2-dev/secrets",
    ".goat2-dev/secret-files",
    ".goat2-dev/auth",
    ".goat2-dev/tokens",
    ".goat2-dev/state",
    ".goat2-dev/providers",
    ".goat2-dev/keys",
    ".goat2-dev/audit",
    ".goat2-dev/pen",
    ".goat2-dev/mesh",
    ".goat2-dev/forge-credentials",
    ".goat2-dev/mcp-keys",
    ".goat2-dev/claude-home",
    ".goat2-dev/provider-homes",
    ".goat2-dev/owh-secrets",
    ".goat2-dev/chrome-bridge",
    ".goat2-dev/cloud",
    ".goat2-dev/run",
    ".goat2-dev/cache/mcp-lazy",
    ".goat2-release/secrets",
    ".goat2-release/secret-files",
    ".goat2-release/auth",
    ".goat2-release/tokens",
    ".goat2-release/state",
    ".goat2-release/providers",
    ".goat2-release/keys",
    ".goat2-release/audit",
    ".goat2-release/pen",
    ".goat2-release/mesh",
    ".goat2-release/forge-credentials",
    ".goat2-release/mcp-keys",
    ".goat2-release/claude-home",
    ".goat2-release/provider-homes",
    ".goat2-release/owh-secrets",
    ".goat2-release/chrome-bridge",
    ".goat2-release/cloud",
    ".goat2-release/run",
    ".goat2-release/cache/mcp-lazy",
];

/// macOS-specific home-relative credential directories.
pub const MACOS_CREDENTIAL_DIRS: &[&str] = &[
    "Library/Keychains",
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Chromium",
    "Library/Application Support/BraveSoftware",
    "Library/Application Support/Firefox/Profiles",
];

/// Mask only Cargo's two credentials files within `.cargo` so binaries and registries work.
pub const UNIX_CREDENTIAL_FILES: &[&str] = &[
    ".netrc",
    "_netrc",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    ".vault-token",
    ".enpassdb",
    ".keychain-db",
    ".macaroon",
    ".psafe3",
    "1password-credentials",
    ".sops.yaml",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".codex/auth.json",
    ".claude/.credentials.json",
    ".gemini/oauth_creds.json",
    ".omo/agent/auth.json",
    ".config/gh/hosts.yml",
    ".local/share/opencode/auth.json",
    ".goat2/host.json",
    ".goat2/secrets/mcp-oauth.sealed",
    ".goat2/client-tokens.json",
    ".goat2/client-tokens.lock",
    ".goat2/provider-secrets.json",
    ".goat2/provider-secrets.json.wal",
    ".goat2/bot-api.json",
    ".goat2/managed-secrets.json",
    ".goat2/secret-providers.json",
    ".goat2/vault-state.json",
    ".goat2/secret-burn.current",
    ".goat2/push-seal.json",
    ".goat2/push-seal.used",
    ".goat2/push-relay.json",
    ".goat2/peer-request-key-salt",
    ".goat2/release-keyring.json",
    ".goat2/github-app.json",
    ".goat2/service.env",
    ".goat2/remote_mcp.json",
    ".goat2/mcp-keys.sqlite",
    ".goat2/mcp-keys.sqlite-wal",
    ".goat2/mcp-keys.sqlite-shm",
    ".goat2/mcp-keys.refused",
    ".goat2/phones.json",
    ".goat2/gateway.sqlite",
    ".goat2/gateway.sqlite-wal",
    ".goat2/gateway.sqlite-shm",
    ".goat2/statev2.sqlite",
    ".goat2/statev2.sqlite-wal",
    ".goat2/statev2.sqlite-shm",
    ".goat2-dev/host.json",
    ".goat2-dev/secrets/mcp-oauth.sealed",
    ".goat2-dev/client-tokens.json",
    ".goat2-dev/client-tokens.lock",
    ".goat2-dev/provider-secrets.json",
    ".goat2-dev/provider-secrets.json.wal",
    ".goat2-dev/bot-api.json",
    ".goat2-dev/managed-secrets.json",
    ".goat2-dev/secret-providers.json",
    ".goat2-dev/vault-state.json",
    ".goat2-dev/secret-burn.current",
    ".goat2-dev/push-seal.json",
    ".goat2-dev/push-seal.used",
    ".goat2-dev/push-relay.json",
    ".goat2-dev/peer-request-key-salt",
    ".goat2-dev/release-keyring.json",
    ".goat2-dev/github-app.json",
    ".goat2-dev/service.env",
    ".goat2-dev/remote_mcp.json",
    ".goat2-dev/mcp-keys.sqlite",
    ".goat2-dev/mcp-keys.sqlite-wal",
    ".goat2-dev/mcp-keys.sqlite-shm",
    ".goat2-dev/mcp-keys.refused",
    ".goat2-dev/phones.json",
    ".goat2-dev/gateway.sqlite",
    ".goat2-dev/gateway.sqlite-wal",
    ".goat2-dev/gateway.sqlite-shm",
    ".goat2-dev/statev2.sqlite",
    ".goat2-dev/statev2.sqlite-wal",
    ".goat2-dev/statev2.sqlite-shm",
    ".goat2-release/host.json",
    ".goat2-release/secrets/mcp-oauth.sealed",
    ".goat2-release/client-tokens.json",
    ".goat2-release/client-tokens.lock",
    ".goat2-release/provider-secrets.json",
    ".goat2-release/provider-secrets.json.wal",
    ".goat2-release/bot-api.json",
    ".goat2-release/managed-secrets.json",
    ".goat2-release/secret-providers.json",
    ".goat2-release/vault-state.json",
    ".goat2-release/secret-burn.current",
    ".goat2-release/push-seal.json",
    ".goat2-release/push-seal.used",
    ".goat2-release/push-relay.json",
    ".goat2-release/peer-request-key-salt",
    ".goat2-release/release-keyring.json",
    ".goat2-release/github-app.json",
    ".goat2-release/service.env",
    ".goat2-release/remote_mcp.json",
    ".goat2-release/mcp-keys.sqlite",
    ".goat2-release/mcp-keys.sqlite-wal",
    ".goat2-release/mcp-keys.sqlite-shm",
    ".goat2-release/mcp-keys.refused",
    ".goat2-release/phones.json",
    ".goat2-release/gateway.sqlite",
    ".goat2-release/gateway.sqlite-wal",
    ".goat2-release/gateway.sqlite-shm",
    ".goat2-release/statev2.sqlite",
    ".goat2-release/statev2.sqlite-wal",
    ".goat2-release/statev2.sqlite-shm",
];

/// Windows `%USERPROFILE%`-relative credential directories.
pub const WINDOWS_CREDENTIAL_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".azure",
    ".pi",
    ".grok",
    ".hermes",
    ".devin",
    ".kimi",
    ".config\\gh",
    ".config\\github-copilot",
    ".goat2\\secrets",
    ".goat2\\secret-files",
    ".goat2\\auth",
    ".goat2\\tokens",
    ".goat2\\state",
    ".goat2\\providers",
    ".goat2\\keys",
    ".goat2\\audit",
    ".goat2\\pen",
    ".goat2\\mesh",
    ".goat2\\forge-credentials",
    ".goat2\\mcp-keys",
    ".goat2\\claude-home",
    ".goat2\\provider-homes",
    ".goat2\\owh-secrets",
    ".goat2\\chrome-bridge",
    ".goat2\\cloud",
    ".goat2\\run",
    ".goat2\\cache\\mcp-lazy",
    ".goat2-dev\\secrets",
    ".goat2-dev\\secret-files",
    ".goat2-dev\\auth",
    ".goat2-dev\\tokens",
    ".goat2-dev\\state",
    ".goat2-dev\\providers",
    ".goat2-dev\\keys",
    ".goat2-dev\\audit",
    ".goat2-dev\\pen",
    ".goat2-dev\\mesh",
    ".goat2-dev\\forge-credentials",
    ".goat2-dev\\mcp-keys",
    ".goat2-dev\\claude-home",
    ".goat2-dev\\provider-homes",
    ".goat2-dev\\owh-secrets",
    ".goat2-dev\\chrome-bridge",
    ".goat2-dev\\cloud",
    ".goat2-dev\\run",
    ".goat2-dev\\cache\\mcp-lazy",
    ".goat2-release\\secrets",
    ".goat2-release\\secret-files",
    ".goat2-release\\auth",
    ".goat2-release\\tokens",
    ".goat2-release\\state",
    ".goat2-release\\providers",
    ".goat2-release\\keys",
    ".goat2-release\\audit",
    ".goat2-release\\pen",
    ".goat2-release\\mesh",
    ".goat2-release\\forge-credentials",
    ".goat2-release\\mcp-keys",
    ".goat2-release\\claude-home",
    ".goat2-release\\provider-homes",
    ".goat2-release\\owh-secrets",
    ".goat2-release\\chrome-bridge",
    ".goat2-release\\cloud",
    ".goat2-release\\run",
    ".goat2-release\\cache\\mcp-lazy",
    "AppData\\Roaming\\gh",
    "AppData\\Roaming\\github-copilot",
    "AppData\\Local\\github-copilot",
    "AppData\\Roaming\\gcloud",
    "AppData\\Roaming\\Microsoft\\Credentials",
    "AppData\\Roaming\\Microsoft\\Protect",
    "AppData\\Local\\Microsoft\\Credentials",
    "AppData\\Local\\Microsoft\\Vault",
];

/// Windows `%USERPROFILE%`-relative individual credential files.
pub const WINDOWS_CREDENTIAL_FILES: &[&str] = &[
    ".netrc",
    "_netrc",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    ".vault-token",
    ".enpassdb",
    ".keychain-db",
    ".macaroon",
    ".psafe3",
    "1password-credentials",
    ".sops.yaml",
    ".cargo\\credentials",
    ".cargo\\credentials.toml",
    ".codex\\auth.json",
    ".claude\\.credentials.json",
    ".gemini\\oauth_creds.json",
    ".omo\\agent\\auth.json",
    ".config\\gh\\hosts.yml",
    "AppData\\Roaming\\gh\\hosts.yml",
    ".goat2\\host.json",
    ".goat2\\secrets\\mcp-oauth.sealed",
    ".goat2\\client-tokens.json",
    ".goat2\\client-tokens.lock",
    ".goat2\\provider-secrets.json",
    ".goat2\\provider-secrets.json.wal",
    ".goat2\\bot-api.json",
    ".goat2\\managed-secrets.json",
    ".goat2\\secret-providers.json",
    ".goat2\\vault-state.json",
    ".goat2\\secret-burn.current",
    ".goat2\\push-seal.json",
    ".goat2\\push-seal.used",
    ".goat2\\push-relay.json",
    ".goat2\\peer-request-key-salt",
    ".goat2\\release-keyring.json",
    ".goat2\\github-app.json",
    ".goat2\\service.env",
    ".goat2\\remote_mcp.json",
    ".goat2\\mcp-keys.sqlite",
    ".goat2\\mcp-keys.sqlite-wal",
    ".goat2\\mcp-keys.sqlite-shm",
    ".goat2\\mcp-keys.refused",
    ".goat2\\phones.json",
    ".goat2\\gateway.sqlite",
    ".goat2\\gateway.sqlite-wal",
    ".goat2\\gateway.sqlite-shm",
    ".goat2\\statev2.sqlite",
    ".goat2\\statev2.sqlite-wal",
    ".goat2\\statev2.sqlite-shm",
    ".goat2-dev\\host.json",
    ".goat2-dev\\secrets\\mcp-oauth.sealed",
    ".goat2-dev\\client-tokens.json",
    ".goat2-dev\\client-tokens.lock",
    ".goat2-dev\\provider-secrets.json",
    ".goat2-dev\\provider-secrets.json.wal",
    ".goat2-dev\\bot-api.json",
    ".goat2-dev\\managed-secrets.json",
    ".goat2-dev\\secret-providers.json",
    ".goat2-dev\\vault-state.json",
    ".goat2-dev\\secret-burn.current",
    ".goat2-dev\\push-seal.json",
    ".goat2-dev\\push-seal.used",
    ".goat2-dev\\push-relay.json",
    ".goat2-dev\\peer-request-key-salt",
    ".goat2-dev\\release-keyring.json",
    ".goat2-dev\\github-app.json",
    ".goat2-dev\\service.env",
    ".goat2-dev\\remote_mcp.json",
    ".goat2-dev\\mcp-keys.sqlite",
    ".goat2-dev\\mcp-keys.sqlite-wal",
    ".goat2-dev\\mcp-keys.sqlite-shm",
    ".goat2-dev\\mcp-keys.refused",
    ".goat2-dev\\phones.json",
    ".goat2-dev\\gateway.sqlite",
    ".goat2-dev\\gateway.sqlite-wal",
    ".goat2-dev\\gateway.sqlite-shm",
    ".goat2-dev\\statev2.sqlite",
    ".goat2-dev\\statev2.sqlite-wal",
    ".goat2-dev\\statev2.sqlite-shm",
    ".goat2-release\\host.json",
    ".goat2-release\\secrets\\mcp-oauth.sealed",
    ".goat2-release\\client-tokens.json",
    ".goat2-release\\client-tokens.lock",
    ".goat2-release\\provider-secrets.json",
    ".goat2-release\\provider-secrets.json.wal",
    ".goat2-release\\bot-api.json",
    ".goat2-release\\managed-secrets.json",
    ".goat2-release\\secret-providers.json",
    ".goat2-release\\vault-state.json",
    ".goat2-release\\secret-burn.current",
    ".goat2-release\\push-seal.json",
    ".goat2-release\\push-seal.used",
    ".goat2-release\\push-relay.json",
    ".goat2-release\\peer-request-key-salt",
    ".goat2-release\\release-keyring.json",
    ".goat2-release\\github-app.json",
    ".goat2-release\\service.env",
    ".goat2-release\\remote_mcp.json",
    ".goat2-release\\mcp-keys.sqlite",
    ".goat2-release\\mcp-keys.sqlite-wal",
    ".goat2-release\\mcp-keys.sqlite-shm",
    ".goat2-release\\mcp-keys.refused",
    ".goat2-release\\phones.json",
    ".goat2-release\\gateway.sqlite",
    ".goat2-release\\gateway.sqlite-wal",
    ".goat2-release\\gateway.sqlite-shm",
    ".goat2-release\\statev2.sqlite",
    ".goat2-release\\statev2.sqlite-wal",
    ".goat2-release\\statev2.sqlite-shm",
];

pub const SENSITIVE_CREDENTIAL_FILE_PATTERNS: &[&str] = &[".macaroon", ".psafe3", ".enpassdb"];
pub const SENSITIVE_CREDENTIAL_FILE_SUBSTRINGS: &[&str] =
    &["-firebase-adminsdk-", "-recovery-codes"];

/// Home-level CLI credential directories that may also appear with numbered/suffixed account
/// profile names (e.g. `.pi-2`, `.grok_work`, `.hermes2`).
///
/// `.cursor` is intentionally excluded here so sandboxed worktrees under `~/.cursor/worktrees/`
/// are never blanket-masked.
pub const MULTI_ACCOUNT_HOME_CREDENTIAL_DIRS: &[&str] =
    &[".pi", ".grok", ".hermes", ".devin", ".kimi"];

/// Home-level CLI directories holding a specific credential file under a primary or suffixed
/// profile directory (e.g. `.omo-2/agent/auth.json`, `.codex_work/auth.json`).
pub const MULTI_ACCOUNT_HOME_CREDENTIAL_FILES: &[(&str, &str)] = &[
    (".codex", "auth.json"),
    (".claude", ".credentials.json"),
    (".gemini", "oauth_creds.json"),
    (".omo", "agent/auth.json"),
];

/// `~/.config/<dir>` credential subtrees that may appear with numbered/suffixed profile variants.
pub const MULTI_ACCOUNT_CONFIG_CREDENTIAL_DIRS: &[&str] = &["github-copilot"];

/// `~/.config/<dir>/<file>` credential files under numbered/suffixed profile variants (primary
/// `~/.config/gh` is masked in full, while suffixed variants like `~/.config/gh-work` mask
/// `hosts.yml` so unrelated tools like `~/.config/gh-dash` keep working).
pub const MULTI_ACCOUNT_CONFIG_CREDENTIAL_FILES: &[(&str, &str)] = &[("gh", "hosts.yml")];

/// `~/.local/share/<dir>/<file>` credential stores with numbered/suffixed profile variants.
pub const MULTI_ACCOUNT_LOCAL_SHARE_FILES: &[(&str, &str)] = &[("opencode", "auth.json")];

/// Unrelated tool folder names that share a prefix with a CLI home base.
const ACCOUNT_PROFILE_EXEMPT_NAMES: &[&str] = &[".pi-hole", "pi-hole"];

/// Whether `segment` matches `base` or a numbered/suffixed account-profile variant of `base`
/// (case-insensitively), such as `.pi-2`, `.grok_work`, `.kimi.alt`, or `.devin2`, while avoiding
/// unrelated prefixes like `.pip`, `.pi-hole`, or `.cursorrules`.
pub fn is_account_profile_variant(segment: &str, base: &str) -> bool {
    let seg = segment.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    if ACCOUNT_PROFILE_EXEMPT_NAMES.contains(&seg.as_str()) {
        return false;
    }
    let base = base.to_ascii_lowercase();
    let Some(rest) = seg.strip_prefix(&base) else {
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

pub fn is_sensitive_credential_file_name(name: &str) -> bool {
    let normalized = name.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    UNIX_CREDENTIAL_FILES
        .iter()
        .chain(WINDOWS_CREDENTIAL_FILES)
        .any(|known| {
            let known = known.replace('\\', "/");
            normalized == known || (known.starts_with('.') && normalized.ends_with(&known))
        })
        || SENSITIVE_CREDENTIAL_FILE_PATTERNS
            .iter()
            .any(|pattern| normalized.ends_with(pattern))
        || SENSITIVE_CREDENTIAL_FILE_SUBSTRINGS
            .iter()
            .any(|pattern| normalized.contains(pattern))
}

/// Sensitive subdirectories of default or custom GOAT roots, excluding `worktrees/`.
pub const GOAT_DATA_DIR_CREDENTIAL_DIRS: &[&str] = &[
    "secrets",
    "secret-files",
    "auth",
    "tokens",
    "state",
    "providers",
    "keys",
    "audit",
    "pen",
    "mesh",
    "forge-credentials",
    "mcp-keys",
    "claude-home",
    "provider-homes",
    "owh-secrets",
    "chrome-bridge",
    "cloud",
    "run",
    "cache/mcp-lazy",
];

/// Sensitive files relative to default or custom GOAT data roots.
pub const GOAT_DATA_DIR_CREDENTIAL_FILES: &[&str] = &[
    "host.json",
    "secrets/mcp-oauth.sealed",
    "client-tokens.json",
    "client-tokens.lock",
    "provider-secrets.json",
    "provider-secrets.json.wal",
    "bot-api.json",
    "managed-secrets.json",
    "secret-providers.json",
    "vault-state.json",
    "secret-burn.current",
    "push-seal.json",
    "push-seal.used",
    "push-relay.json",
    "peer-request-key-salt",
    "release-keyring.json",
    "github-app.json",
    "service.env",
    "remote_mcp.json",
    "mcp-keys.sqlite",
    "mcp-keys.sqlite-wal",
    "mcp-keys.sqlite-shm",
    "mcp-keys.refused",
    "phones.json",
    "gateway.sqlite",
    "gateway.sqlite-wal",
    "gateway.sqlite-shm",
    "statev2.sqlite",
    "statev2.sqlite-wal",
    "statev2.sqlite-shm",
];

/// Build masks below `data_dir` using backslashes for Windows and slashes otherwise. Leave the root
/// unmasked for managed worktrees.
pub fn goat_data_dir_credential_targets(
    data_dir: &Path,
    windows: bool,
) -> Vec<CredentialMaskTarget> {
    let mut targets = Vec::new();
    let base = data_dir.components().as_path().as_os_str();
    let join = |rel: &str| {
        if windows {
            let mut path = data_dir.as_os_str().to_os_string();
            let raw = data_dir.to_string_lossy();
            if !raw.ends_with('\\') && !raw.ends_with('/') {
                path.push("\\");
            }
            path.push(rel.replace('/', "\\"));
            PathBuf::from(path)
        } else {
            let mut path = if base == "/" {
                std::ffi::OsString::new()
            } else {
                base.to_os_string()
            };
            path.push("/");
            path.push(rel);
            PathBuf::from(path)
        }
    };
    for rel in GOAT_DATA_DIR_CREDENTIAL_DIRS {
        targets.push(CredentialMaskTarget {
            path: join(rel),
            kind: CredentialMaskKind::Directory,
        });
    }
    for rel in GOAT_DATA_DIR_CREDENTIAL_FILES {
        targets.push(CredentialMaskTarget {
            path: join(rel),
            kind: CredentialMaskKind::File,
        });
    }
    targets
}

fn is_windows_absolute_str(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/'))
        || raw.starts_with(r"\\")
}

fn configured_custom_goat_data_dirs(windows: bool) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for key in ["GOAT2_DATA_DIR", "GOAT2_HOME"] {
        if let Some(val) = std::env::var_os(key)
            && !val.is_empty()
        {
            let p = PathBuf::from(&val);
            let matches_os = if windows {
                p.to_str().is_some_and(is_windows_absolute_str)
            } else {
                p.to_str().is_some_and(|s| s.starts_with('/'))
            };
            if matches_os && !dirs.contains(&p) {
                dirs.push(p);
            }
        }
    }
    dirs
}

/// Deduplicate targets for an absolute home and custom `GOAT2_DATA_DIR` or `GOAT2_HOME`. Search
/// `granted` first and mask incompletely searched directories in full. macOS uses Seatbelt name
/// rules instead of scanning content folders.
pub fn unix_credential_targets_for_home(
    home: &str,
    include_macos: bool,
    granted: &[PathBuf],
) -> Vec<CredentialMaskTarget> {
    unix_credential_targets_for_home_os(Path::new(home), include_macos, granted)
}

/// [unix_credential_targets_for_home] for a home that need not be UTF-8.
pub fn unix_credential_targets_for_home_os(
    home: &Path,
    include_macos: bool,
    granted: &[PathBuf],
) -> Vec<CredentialMaskTarget> {
    // Always with `/`, also when a plan is made on Windows.
    let base = home.components().as_path().as_os_str();
    let join = |rel: &str| {
        let mut path = if base == "/" {
            std::ffi::OsString::new()
        } else {
            base.to_os_string()
        };
        path.push("/");
        path.push(rel);
        PathBuf::from(path)
    };

    let mut targets = Vec::new();
    for rel in UNIX_CREDENTIAL_DIRS {
        targets.push(CredentialMaskTarget {
            path: join(rel),
            kind: CredentialMaskKind::Directory,
        });
    }
    if include_macos {
        for rel in MACOS_CREDENTIAL_DIRS {
            targets.push(CredentialMaskTarget {
                path: join(rel),
                kind: CredentialMaskKind::Directory,
            });
        }
    }
    for rel in UNIX_CREDENTIAL_FILES {
        targets.push(CredentialMaskTarget {
            path: join(rel),
            kind: CredentialMaskKind::File,
        });
    }
    crate::credential_scan::add_home_file_targets(home, granted, &mut targets);
    let default_roots = [join(".goat2"), join(".goat2-dev"), join(".goat2-release")];
    for custom_root in configured_custom_goat_data_dirs(false) {
        if !default_roots.contains(&custom_root) {
            targets.extend(goat_data_dir_credential_targets(&custom_root, false));
        }
    }
    targets
}

/// Include `%USERPROFILE%` and custom `GOAT2_DATA_DIR` or `GOAT2_HOME` targets. For `granted` see
/// [unix_credential_targets_for_home].
pub fn windows_credential_targets_for_profile(
    profile: &Path,
    granted: &[PathBuf],
) -> Vec<CredentialMaskTarget> {
    let mut targets = Vec::new();
    for rel in WINDOWS_CREDENTIAL_DIRS {
        targets.push(CredentialMaskTarget {
            path: profile.join(rel),
            kind: CredentialMaskKind::Directory,
        });
    }
    for rel in WINDOWS_CREDENTIAL_FILES {
        targets.push(CredentialMaskTarget {
            path: profile.join(rel),
            kind: CredentialMaskKind::File,
        });
    }
    crate::credential_scan::add_home_file_targets(profile, granted, &mut targets);
    let default_roots = [
        profile.join(".goat2"),
        profile.join(".goat2-dev"),
        profile.join(".goat2-release"),
    ];
    for custom_root in configured_custom_goat_data_dirs(true) {
        if !default_roots.contains(&custom_root) {
            targets.extend(goat_data_dir_credential_targets(&custom_root, true));
        }
    }
    targets
}

/// Exact environment variable names (ASCII uppercase) known to carry host credentials.
const CREDENTIAL_ENV_EXACT: &[&str] = &[
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_SECURITY_TOKEN",
    "AZURE_CLIENT_SECRET",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GITHUB_TOKEN",
    "GH_TOKEN",
    "GITLAB_TOKEN",
    "NPM_TOKEN",
    "PYPI_TOKEN",
    "CARGO_REGISTRY_TOKEN",
    "DOCKER_PASSWORD",
    "KUBECONFIG",
    "VAULT_TOKEN",
    "SSH_AUTH_SOCK",
    "GPG_AGENT_INFO",
    "GOAT2_HOST_TOKEN",
    "GOAT_HOST_TOKEN",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "XAI_API_KEY",
    "SLACK_BOT_TOKEN",
    "SLACK_APP_TOKEN",
    "DISCORD_BOT_TOKEN",
    "TELEGRAM_BOT_TOKEN",
    "DATABASE_URL",
];

/// Environment variable suffixes (ASCII uppercase) indicating secret/credential values.
const CREDENTIAL_ENV_SUFFIXES: &[&str] = &[
    "_API_KEY",
    "_SECRET_KEY",
    "_SECRET_ACCESS_KEY",
    "_ACCESS_TOKEN",
    "_REFRESH_TOKEN",
    "_AUTH_TOKEN",
    "_BEARER_TOKEN",
    "_CLIENT_SECRET",
    "_PRIVATE_KEY",
    "_PASSWORD",
    "_PASSWD",
    "_TOKEN",
    "_SECRET",
];

/// Whether `key` names a credential the sandbox must never inherit.
pub fn is_sensitive_credential_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    if CREDENTIAL_ENV_EXACT.contains(&upper.as_str()) {
        return true;
    }
    CREDENTIAL_ENV_SUFFIXES
        .iter()
        .any(|suffix| upper.ends_with(suffix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_credential_targets_protect_secrets_without_blanket_masking_worktrees_or_cargo_root() {
        let targets = unix_credential_targets_for_home("/Users/alice", true, &[]);
        assert!(targets.iter().any(|t| {
            t.path == Path::new("/Users/alice/.ssh") && t.kind == CredentialMaskKind::Directory
        }));
        assert!(targets.iter().any(|t| {
            t.path == Path::new("/Users/alice/.goat2/secrets")
                && t.kind == CredentialMaskKind::Directory
        }));
        assert!(targets.iter().any(|t| {
            t.path == Path::new("/Users/alice/.goat2/secrets/mcp-oauth.sealed")
                && t.kind == CredentialMaskKind::File
        }));
        assert!(targets.iter().any(|t| {
            t.path == Path::new("/Users/alice/.cargo/credentials.toml")
                && t.kind == CredentialMaskKind::File
        }));
        assert!(targets.iter().any(|t| {
            t.path == Path::new("/Users/alice/Library/Keychains")
                && t.kind == CredentialMaskKind::Directory
        }));

        // Never blanket-mask `.goat2` or `.cargo` roots.
        assert!(
            !targets
                .iter()
                .any(|t| t.path == Path::new("/Users/alice/.goat2"))
        );
        assert!(
            !targets
                .iter()
                .any(|t| t.path == Path::new("/Users/alice/.goat2-dev"))
        );
        assert!(
            !targets
                .iter()
                .any(|t| t.path == Path::new("/Users/alice/.cargo"))
        );
    }

    #[test]
    fn expanded_credential_file_patterns_are_sensitive() {
        for name in [
            ".enpassdb",
            "login.keychain-db",
            "service.macaroon",
            "vault.psafe3",
            "1password-credentials",
            "firebase-adminsdk-prod-firebase-adminsdk-abc.json",
            "account-recovery-codes.txt",
            ".sops.yaml",
        ] {
            assert!(is_sensitive_credential_file_name(name), "{name}");
        }
    }

    #[test]
    fn delivered_secret_files_are_hidden_in_every_data_folder() {
        let unix = unix_credential_targets_for_home("/home/alice", false, &[]);
        let windows = windows_credential_targets_for_profile(Path::new("C:\\Users\\alice"), &[]);
        for data in [".goat2", ".goat2-dev", ".goat2-release"] {
            for folder in [
                "secrets",
                "secret-files",
                "pen",
                "mesh",
                "forge-credentials",
                "mcp-keys",
                "claude-home",
                "provider-homes",
                "owh-secrets",
                "cache/mcp-lazy",
            ] {
                let win_folder = folder.replace('/', "\\");
                assert!(
                    unix.contains(&CredentialMaskTarget {
                        path: Path::new("/home/alice").join(data).join(folder),
                        kind: CredentialMaskKind::Directory,
                    }),
                    "unix missing dir {data}/{folder}"
                );
                assert!(
                    windows.contains(&CredentialMaskTarget {
                        path: Path::new("C:\\Users\\alice").join(format!("{data}\\{win_folder}")),
                        kind: CredentialMaskKind::Directory,
                    }),
                    "windows missing dir {data}\\{win_folder}"
                );
            }
            for file in [
                "host.json",
                "client-tokens.json",
                "provider-secrets.json",
                "bot-api.json",
                "managed-secrets.json",
                "push-seal.json",
                "mcp-keys.sqlite",
            ] {
                assert!(
                    unix.contains(&CredentialMaskTarget {
                        path: Path::new("/home/alice").join(data).join(file),
                        kind: CredentialMaskKind::File,
                    }),
                    "unix missing file {data}/{file}"
                );
                let win_file = file.replace('/', "\\");
                assert!(
                    windows.contains(&CredentialMaskTarget {
                        path: Path::new("C:\\Users\\alice").join(format!("{data}\\{win_file}")),
                        kind: CredentialMaskKind::File,
                    }),
                    "windows missing file {data}\\{win_file}"
                );
            }
        }
    }

    #[test]
    fn custom_goat_data_dir_targets_protect_all_stores_without_masking_root() {
        let unix = goat_data_dir_credential_targets(Path::new("/srv/custom-goat"), false);
        let windows = goat_data_dir_credential_targets(Path::new(r"D:\goat-data"), true);
        assert!(unix.contains(&CredentialMaskTarget {
            path: PathBuf::from("/srv/custom-goat/pen"),
            kind: CredentialMaskKind::Directory,
        }));
        assert!(unix.contains(&CredentialMaskTarget {
            path: PathBuf::from("/srv/custom-goat/provider-homes"),
            kind: CredentialMaskKind::Directory,
        }));
        assert!(unix.contains(&CredentialMaskTarget {
            path: PathBuf::from("/srv/custom-goat/client-tokens.json"),
            kind: CredentialMaskKind::File,
        }));
        assert!(!unix.iter().any(|t| t.path == Path::new("/srv/custom-goat")));
        assert!(windows.contains(&CredentialMaskTarget {
            path: PathBuf::from(r"D:\goat-data\pen"),
            kind: CredentialMaskKind::Directory,
        }));
        assert!(windows.contains(&CredentialMaskTarget {
            path: PathBuf::from(r"D:\goat-data\client-tokens.json"),
            kind: CredentialMaskKind::File,
        }));
        assert!(!windows.iter().any(|t| t.path == Path::new(r"D:\goat-data")));
    }

    #[test]
    fn identifies_sensitive_credential_env_keys_case_insensitively() {
        for secret in [
            "OPENAI_API_KEY",
            "openai_api_key",
            "AWS_SECRET_ACCESS_KEY",
            "GOAT2_HOST_TOKEN",
            "CUSTOM_SERVICE_TOKEN",
            "MY_CLIENT_SECRET",
            "DB_PASSWORD",
            "SSH_AUTH_SOCK",
        ] {
            assert!(
                is_sensitive_credential_env_key(secret),
                "{secret} should be flagged sensitive"
            );
        }
        for safe in [
            "PATH",
            "HOME",
            "USER",
            "TMPDIR",
            "CARGO_HOME",
            "RUST_BACKTRACE",
        ] {
            assert!(
                !is_sensitive_credential_env_key(safe),
                "{safe} should NOT be flagged sensitive"
            );
        }
    }
}
