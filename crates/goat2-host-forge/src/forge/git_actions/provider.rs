//! Remote-derived source-control provider recognition for `GitStatusResult`.
//!
//! Ported from GOAT 1 `packages/v1/source-control-definitions/src/registry.ts:24-32` and the
//! seven built-in `recognizeRemote` implementations (`gitcafe`, `cursor-origin`, `forgejo`,
//! `github`, `gitlab`, `azure-devops`, `bitbucket`) plus the generic `unknown` fallback in
//! `packages/v1/source-control-core/src/shared/definition.ts:500-505` @ `9a305e95e5b`.

use std::path::Path;

use goat2_contracts::SourceControlProviderInfo;

use crate::worktree::default_branch::resolve_primary_remote;
use crate::worktree::git::Git;

use super::read_config_value;

const CURSOR_ORIGIN_GIT_HOST: &str = "origin.cursor.com";
const CURSOR_ORIGIN_WEB_BASE_URL: &str = "https://cursor.com/codebase";

struct ParsedRemoteHost {
    /// Host with optional port (no credentials), lowercased (e.g. `github.com` or `gitea.local:3000`).
    host: String,
    /// Hostname without port, lowercased (e.g. `github.com` or `gitea.local`).
    hostname: String,
    /// Scheme when remote used `http://` or `https://` (`None` for SSH/SCP/git://).
    http_scheme: Option<&'static str>,
}

/// Extracts `(host, hostname, http_scheme)` from a Git remote URL without leaking userinfo/tokens.
/// Returns `None` for local filesystem paths or `file://` URLs.
fn parse_remote_host(remote_url: &str) -> Option<ParsedRemoteHost> {
    let trimmed = remote_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains("://") {
        let parsed = url::Url::parse(trimmed).ok()?;
        let http_scheme = match parsed.scheme() {
            "https" => Some("https"),
            "http" => Some("http"),
            "ssh" | "git" => None,
            _ => return None,
        };
        let hostname = parsed.host_str()?.to_ascii_lowercase();
        if hostname.is_empty() {
            return None;
        }
        let host = match parsed.port() {
            Some(port) => format!("{hostname}:{port}"),
            None => hostname.clone(),
        };
        return Some(ParsedRemoteHost {
            host,
            hostname,
            http_scheme,
        });
    }
    // SCP-like syntax: `[user@]host:path` (exclude Windows drive letters like `C:\repo`).
    let (authority, path) = trimmed.split_once(':')?;
    if authority.len() == 1 && authority.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    if authority.contains('/') || authority.contains('\\') || path.is_empty() {
        return None;
    }
    let raw_host = authority.rsplit('@').next()?.trim();
    if raw_host.is_empty() || raw_host.contains(['/', '\\', ' ']) {
        return None;
    }
    let hostname = raw_host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if hostname.is_empty() {
        return None;
    }
    Some(ParsedRemoteHost {
        host: hostname.clone(),
        hostname,
        http_scheme: None,
    })
}

fn has_label(hostname: &str, label: &str) -> bool {
    hostname.split('.').any(|part| part == label)
}

fn is_azure_hostname(hostname: &str) -> bool {
    hostname == "dev.azure.com"
        || hostname.ends_with(".dev.azure.com")
        || hostname.ends_with(".visualstudio.com")
}

/// Recognizes a source-control provider from a Git remote URL using GOAT 1's exact precedence
/// order (`gitcafe` -> `cursor-origin` -> `forgejo` -> `github` -> `gitlab` -> `azure-devops` ->
/// `bitbucket` -> `unknown`). Never embeds credentials from the remote URL in `base_url`.
pub fn recognize_remote_url(remote_url: &str) -> Option<SourceControlProviderInfo> {
    let parsed = parse_remote_host(remote_url)?;
    let host = parsed.host.as_str();
    let hostname = parsed.hostname.as_str();

    // 1. GitCafe (`git.cafe`, `staging.git.cafe`).
    if matches!(hostname, "git.cafe" | "staging.git.cafe") {
        return Some(SourceControlProviderInfo {
            kind: "gitcafe".to_owned(),
            name: "GitCafe".to_owned(),
            base_url: format!("https://{hostname}"),
        });
    }

    // 2. Cursor Origin (`origin.cursor.com`).
    if hostname == CURSOR_ORIGIN_GIT_HOST {
        return Some(SourceControlProviderInfo {
            kind: "cursor-origin".to_owned(),
            name: "Cursor Origin".to_owned(),
            base_url: CURSOR_ORIGIN_WEB_BASE_URL.to_owned(),
        });
    }

    // 3. Forgejo / Gitea (`codeberg.org` or host label `forgejo` / `gitea`).
    // Checked before GitHub so `gitea.github.example` resolves to Forgejo (v1 registry.ts:16).
    if hostname == "codeberg.org" || has_label(hostname, "forgejo") || has_label(hostname, "gitea")
    {
        let scheme = parsed.http_scheme.unwrap_or("https");
        return Some(SourceControlProviderInfo {
            kind: "forgejo".to_owned(),
            name: "Forgejo".to_owned(),
            base_url: format!("{scheme}://{host}"),
        });
    }

    // 4. GitHub (`github.com`, `*.ghe.com`, or host label `github`).
    if hostname == "github.com" || hostname.ends_with(".ghe.com") || has_label(hostname, "github") {
        return Some(SourceControlProviderInfo {
            kind: "github".to_owned(),
            name: if hostname == "github.com" {
                "GitHub".to_owned()
            } else {
                "GitHub Self-Hosted".to_owned()
            },
            base_url: format!("https://{host}"),
        });
    }

    // 5. GitLab (`altssh.gitlab.com`, `gitlab.com`, or host label `gitlab`).
    if hostname == "altssh.gitlab.com" {
        return Some(SourceControlProviderInfo {
            kind: "gitlab".to_owned(),
            name: "GitLab".to_owned(),
            base_url: "https://gitlab.com".to_owned(),
        });
    }
    if hostname == "gitlab.com" || has_label(hostname, "gitlab") {
        return Some(SourceControlProviderInfo {
            kind: "gitlab".to_owned(),
            name: if hostname == "gitlab.com" {
                "GitLab".to_owned()
            } else {
                "GitLab Self-Hosted".to_owned()
            },
            base_url: format!("https://{host}"),
        });
    }

    // 6. Azure DevOps (`dev.azure.com`, `*.dev.azure.com`, `*.visualstudio.com`).
    if is_azure_hostname(hostname) {
        return Some(SourceControlProviderInfo {
            kind: "azure-devops".to_owned(),
            name: "Azure DevOps".to_owned(),
            base_url: format!("https://{host}"),
        });
    }

    // 7. Bitbucket (`bitbucket.org`, `*.bitbucket.org`, or host label `bitbucket`).
    if hostname == "bitbucket.org" || hostname.ends_with(".bitbucket.org") {
        return Some(SourceControlProviderInfo {
            kind: "bitbucket".to_owned(),
            name: "Bitbucket".to_owned(),
            base_url: "https://bitbucket.org".to_owned(),
        });
    }
    if has_label(hostname, "bitbucket") {
        return Some(SourceControlProviderInfo {
            kind: "bitbucket".to_owned(),
            name: "Bitbucket Self-Hosted".to_owned(),
            base_url: format!("https://{host}"),
        });
    }

    // 8. Generic unknown remote host fallback (v1 source-control-core definition.ts:500-505).
    Some(SourceControlProviderInfo {
        kind: "unknown".to_owned(),
        name: hostname.to_owned(),
        base_url: format!("https://{host}"),
    })
}

/// Resolves the source-control provider for `cwd` from its primary Git remote URL.
pub async fn resolve_source_control_provider(
    git: &Git,
    cwd: &Path,
    remotes: &[String],
) -> Option<SourceControlProviderInfo> {
    let remote_name = resolve_primary_remote(remotes)?;
    let url = read_config_value(git, cwd, &format!("remote.{remote_name}.url")).await?;
    recognize_remote_url(&url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_all_v1_providers_and_precedence() {
        assert_eq!(
            recognize_remote_url("git@github.com:goat-si/goat.git"),
            Some(SourceControlProviderInfo {
                kind: "github".into(),
                name: "GitHub".into(),
                base_url: "https://github.com".into(),
            })
        );
        assert_eq!(
            recognize_remote_url("https://acme.ghe.com/org/repo.git"),
            Some(SourceControlProviderInfo {
                kind: "github".into(),
                name: "GitHub Self-Hosted".into(),
                base_url: "https://acme.ghe.com".into(),
            })
        );
        assert_eq!(
            recognize_remote_url("git@gitlab.com:group/sub/repo.git"),
            Some(SourceControlProviderInfo {
                kind: "gitlab".into(),
                name: "GitLab".into(),
                base_url: "https://gitlab.com".into(),
            })
        );
        assert_eq!(
            recognize_remote_url("ssh://git@altssh.gitlab.com:443/group/repo.git"),
            Some(SourceControlProviderInfo {
                kind: "gitlab".into(),
                name: "GitLab".into(),
                base_url: "https://gitlab.com".into(),
            })
        );
        assert_eq!(
            recognize_remote_url("https://gitlab.internal.corp/org/repo.git"),
            Some(SourceControlProviderInfo {
                kind: "gitlab".into(),
                name: "GitLab Self-Hosted".into(),
                base_url: "https://gitlab.internal.corp".into(),
            })
        );
        assert_eq!(
            recognize_remote_url("https://gitea.github.example/org/repo.git"),
            Some(SourceControlProviderInfo {
                kind: "forgejo".into(),
                name: "Forgejo".into(),
                base_url: "https://gitea.github.example".into(),
            })
        );
        assert_eq!(
            recognize_remote_url("http://forgejo.local:3000/org/repo.git"),
            Some(SourceControlProviderInfo {
                kind: "forgejo".into(),
                name: "Forgejo".into(),
                base_url: "http://forgejo.local:3000".into(),
            })
        );
        assert_eq!(
            recognize_remote_url("git@bitbucket.org:org/repo.git"),
            Some(SourceControlProviderInfo {
                kind: "bitbucket".into(),
                name: "Bitbucket".into(),
                base_url: "https://bitbucket.org".into(),
            })
        );
        assert_eq!(
            recognize_remote_url("https://dev.azure.com/org/proj/_git/repo"),
            Some(SourceControlProviderInfo {
                kind: "azure-devops".into(),
                name: "Azure DevOps".into(),
                base_url: "https://dev.azure.com".into(),
            })
        );
        assert_eq!(
            recognize_remote_url("git@git.cafe:org/repo.git"),
            Some(SourceControlProviderInfo {
                kind: "gitcafe".into(),
                name: "GitCafe".into(),
                base_url: "https://git.cafe".into(),
            })
        );
        assert_eq!(
            recognize_remote_url("https://origin.cursor.com/org/repo.git"),
            Some(SourceControlProviderInfo {
                kind: "cursor-origin".into(),
                name: "Cursor Origin".into(),
                base_url: "https://cursor.com/codebase".into(),
            })
        );
    }

    #[test]
    fn strips_credentials_and_ignores_local_paths() {
        assert_eq!(
            recognize_remote_url("https://user:ghp_secret123@github.com/org/repo.git"),
            Some(SourceControlProviderInfo {
                kind: "github".into(),
                name: "GitHub".into(),
                base_url: "https://github.com".into(),
            })
        );
        assert_eq!(recognize_remote_url("/tmp/bare.git"), None);
        assert_eq!(recognize_remote_url("file:///tmp/bare.git"), None);
        assert_eq!(recognize_remote_url("C:\\repos\\bare.git"), None);
    }
}
