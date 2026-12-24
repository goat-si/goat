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
    ".goat2-dev/secrets",
    ".goat2-dev/secret-files",
    ".goat2-dev/auth",
    ".goat2-dev/tokens",
    ".goat2-dev/state",
    ".goat2-dev/providers",
    ".goat2-dev/keys",
    ".goat2-dev/audit",
    ".goat2-release/secrets",
    ".goat2-release/secret-files",
    ".goat2-release/auth",
    ".goat2-release/tokens",
    ".goat2-release/state",
    ".goat2-release/providers",
    ".goat2-release/keys",
    ".goat2-release/audit",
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
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".codex/auth.json",
    ".claude/.credentials.json",
    ".gemini/oauth_creds.json",
    ".local/share/opencode/auth.json",
    ".goat2/host.json",
    ".goat2/secrets/mcp-oauth.sealed",
    ".goat2-dev/host.json",
    ".goat2-dev/secrets/mcp-oauth.sealed",
    ".goat2-release/host.json",
    ".goat2-release/secrets/mcp-oauth.sealed",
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
    ".goat2-dev\\secrets",
    ".goat2-dev\\secret-files",
    ".goat2-dev\\auth",
    ".goat2-dev\\tokens",
    ".goat2-dev\\state",
    ".goat2-dev\\providers",
    ".goat2-dev\\keys",
    ".goat2-dev\\audit",
    ".goat2-release\\secrets",
    ".goat2-release\\secret-files",
    ".goat2-release\\auth",
    ".goat2-release\\tokens",
    ".goat2-release\\state",
    ".goat2-release\\providers",
    ".goat2-release\\keys",
    ".goat2-release\\audit",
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
    ".cargo\\credentials",
    ".cargo\\credentials.toml",
    ".codex\\auth.json",
    ".claude\\.credentials.json",
    ".gemini\\oauth_creds.json",
    ".goat2\\host.json",
    ".goat2\\secrets\\mcp-oauth.sealed",
    ".goat2-dev\\host.json",
    ".goat2-dev\\secrets\\mcp-oauth.sealed",
    ".goat2-release\\host.json",
    ".goat2-release\\secrets\\mcp-oauth.sealed",
];

/// Build the deduplicated list of Unix credential targets for a single Unix absolute `home`.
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
    targets
}

/// Build the list of Windows credential targets for a Windows `%USERPROFILE%` path.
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
    fn delivered_secret_files_are_hidden_in_every_data_folder() {
        let unix = unix_credential_targets_for_home("/home/alice", false);
        let windows = windows_credential_targets_for_profile(Path::new("C:\\Users\\alice"));
        for data in [".goat2", ".goat2-dev", ".goat2-release"] {
            for folder in ["secrets", "secret-files"] {
                assert!(unix.contains(&CredentialMaskTarget {
                    path: Path::new("/home/alice").join(data).join(folder),
                    kind: CredentialMaskKind::Directory,
                }));
                assert!(windows.contains(&CredentialMaskTarget {
                    path: Path::new("C:\\Users\\alice").join(format!("{data}\\{folder}")),
                    kind: CredentialMaskKind::Directory,
                }));
            }
        }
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
