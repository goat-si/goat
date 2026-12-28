//! Cross-platform credential-masking catalog for filesystem and environment isolation.
//!
//! Defines the sensitive home-relative credential directories, files, and environment
//! variables that sandboxed workloads must never read, write, or inherit—while
//! preserving GOAT-managed worktrees (`~/.goat2*/worktrees/**`) and Cargo toolchains
//! (`~/.cargo/bin`, `~/.cargo/registry`) so project builds continue to function.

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

/// Home-relative directories containing credentials, keys, or host secrets.
///
/// NOTE: `.goat2`, `.goat2-dev`, and `.goat2-release` are NOT blanket-masked at their root
/// because GOAT-managed worktrees live under `<data_dir>/worktrees/<project>/<branch>-<id>`.
/// Instead, their sensitive subdirectories and files are masked individually below.
pub const UNIX_CREDENTIAL_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".azure",
    ".password-store",
    ".1password",
    ".config/gh",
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

/// Home-relative individual credential files.
///
/// NOTE: Only `~/.cargo/credentials` and `~/.cargo/credentials.toml` are masked inside
/// `~/.cargo` so Cargo binaries and registries remain usable.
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

fn add_dynamic_home_file_targets(home: &Path, targets: &mut Vec<CredentialMaskTarget>) {
    let mut pending = vec![(home.to_path_buf(), true)];
    while let Some((directory, is_home)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            if !is_home {
                targets.push(CredentialMaskTarget {
                    path: directory,
                    kind: CredentialMaskKind::Directory,
                });
            }
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                targets.push(CredentialMaskTarget {
                    path: directory.clone(),
                    kind: CredentialMaskKind::Directory,
                });
                continue;
            };
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                targets.push(CredentialMaskTarget {
                    path,
                    kind: CredentialMaskKind::File,
                });
                continue;
            };
            let sensitive = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(is_sensitive_credential_file_name);
            if sensitive && (kind.is_file() || kind.is_symlink()) {
                targets.push(CredentialMaskTarget {
                    path,
                    kind: CredentialMaskKind::File,
                });
            } else if kind.is_symlink() {
                // Follow only the standard user-content roots when they are redirected. Other
                // linked directories are left available to builds and are never traversed.
                if is_home
                    && std::fs::metadata(&path).is_ok_and(|metadata| metadata.is_dir())
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            matches!(
                                name,
                                "Documents" | "Downloads" | "Desktop" | "Library" | "AppData"
                            )
                        })
                {
                    pending.push((path, false));
                }
            } else if kind.is_dir()
                && (!is_home
                    || path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            matches!(
                                name,
                                "Documents" | "Downloads" | "Desktop" | "Library" | "AppData"
                            )
                        }))
            {
                pending.push((path, false));
            }
        }
    }
}

/// Sensitive subdirectories relative to any GOAT data folder root (default `.goat2*` or custom
/// `GOAT2_DATA_DIR` / `GOAT2_HOME`). Managed `worktrees/` is intentionally excluded.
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

/// Sensitive individual files relative to any GOAT data folder root (default `.goat2*` or custom
/// `GOAT2_DATA_DIR` / `GOAT2_HOME`).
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

/// Build the credential-masking targets for a specific GOAT data folder root (`data_dir`).
///
/// Use `windows = true` to emit Windows backslash-joined paths, or `windows = false` for Unix
/// forward-slash-joined paths. Never masks `data_dir` itself so `worktrees/**` remains usable.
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

/// Build the deduplicated list of Unix credential targets for a single Unix absolute `home`
/// (plus any configured custom Unix `GOAT2_DATA_DIR` / `GOAT2_HOME`).
pub fn unix_credential_targets_for_home(
    home: &str,
    include_macos: bool,
) -> Vec<CredentialMaskTarget> {
    unix_credential_targets_for_home_os(Path::new(home), include_macos)
}

/// [unix_credential_targets_for_home] for a home that need not be UTF-8.
pub fn unix_credential_targets_for_home_os(
    home: &Path,
    include_macos: bool,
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
    add_dynamic_home_file_targets(home, &mut targets);
    let default_roots = [join(".goat2"), join(".goat2-dev"), join(".goat2-release")];
    for custom_root in configured_custom_goat_data_dirs(false) {
        if !default_roots.contains(&custom_root) {
            targets.extend(goat_data_dir_credential_targets(&custom_root, false));
        }
    }
    targets
}

/// Build the list of Windows credential targets for a Windows `%USERPROFILE%` path
/// (plus any configured custom Windows `GOAT2_DATA_DIR` / `GOAT2_HOME`).
pub fn windows_credential_targets_for_profile(profile: &Path) -> Vec<CredentialMaskTarget> {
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
    add_dynamic_home_file_targets(profile, &mut targets);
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

/// Returns `true` if `key` names a credential/secret environment variable that should
/// never leak into an isolated sandbox process.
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
        let targets = unix_credential_targets_for_home("/Users/alice", true);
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
        let unix = unix_credential_targets_for_home("/home/alice", false);
        let windows = windows_credential_targets_for_profile(Path::new("C:\\Users\\alice"));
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
