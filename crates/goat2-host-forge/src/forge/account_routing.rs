//! Fail-closed owner/repo multi-account routing for GitHub CLI credentials.
//!
//! Resolves an opt-in routing map (`selector -> GitHub login`) with strict precedence:
//! 1. Exact repository: `<host>/<owner>/<repo>`
//! 2. Owner / organization: `<host>/<owner>`
//! 3. Host fallback: `<host>` (reconciled against legacy host choices)
//!
//! All errors and `Debug` representations are strictly value-free and never log tokens or raw
//! misconfigured secrets.

use std::collections::HashMap;

use super::cli_credentials::{normalize_host, valid_account};

const MAX_SLUG_LEN: usize = 100;

/// Specificity level of a matched account route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountRouteScope {
    Repo,
    Owner,
    Host,
}

/// Resolved route and validated GitHub login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountRouteMatch {
    pub scope: AccountRouteScope,
    pub login: String,
}

/// Fixed, secret-free errors returned when routing configuration or targets fail validation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AccountRoutingError {
    #[error("invalid forge host name")]
    InvalidHost,
    #[error("invalid repository identifier")]
    InvalidRepository,
    #[error("invalid forge account route selector")]
    InvalidRule,
    #[error("ambiguous forge account route configuration")]
    AmbiguousRule,
    #[error("invalid forge account login in route configuration")]
    InvalidAccount,
}

/// Canonical normalized selector parsed from a route rule key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum AccountRouteSelector {
    Host(String),
    Owner {
        host: String,
        owner: String,
    },
    Repo {
        host: String,
        owner: String,
        repo: String,
    },
}

impl AccountRouteSelector {
    /// Parse `<host>`, `<host>/<owner>`, or `<host>/<owner>/<repo>` into a canonical lowercase
    /// selector. Rejects schemes, queries, fragments, wildcards, traversal segments, and control
    /// characters.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.contains("://")
            || trimmed.starts_with('/')
            || trimmed.ends_with('/')
            || trimmed.contains(['?', '#', '\\', ' '])
            || trimmed.chars().any(char::is_control)
        {
            return None;
        }
        let parts: Vec<&str> = trimmed.split('/').collect();
        match parts.as_slice() {
            [host] => Some(Self::Host(normalize_host(host)?)),
            [host, owner] => Some(Self::Owner {
                host: normalize_host(host)?,
                owner: normalize_slug(owner)?,
            }),
            [host, owner, repo] => Some(Self::Repo {
                host: normalize_host(host)?,
                owner: normalize_slug(owner)?,
                repo: normalize_slug(strip_git_suffix(repo))?,
            }),
            _ => None,
        }
    }

    pub fn host(&self) -> &str {
        match self {
            Self::Host(host) | Self::Owner { host, .. } | Self::Repo { host, .. } => host,
        }
    }
}

fn strip_git_suffix(value: &str) -> &str {
    if value.len() > 4 && value[value.len() - 4..].eq_ignore_ascii_case(".git") {
        &value[..value.len() - 4]
    } else {
        value
    }
}

fn normalize_slug(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > MAX_SLUG_LEN
        || raw == "."
        || raw == ".."
        || raw.starts_with('-')
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some(raw.to_ascii_lowercase())
}

/// Parse `<owner>/<repo>` (with optional trailing `.git`) into canonical lowercase `(owner, repo)`.
pub fn parse_owner_repo(repository: &str) -> Option<(String, String)> {
    let trimmed = repository.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.contains(['?', '#', '\\'])
    {
        return None;
    }
    let mut parts = trimmed.split('/');
    let (Some(owner), Some(repo), None) = (parts.next(), parts.next(), parts.next()) else {
        return None;
    };
    Some((
        normalize_slug(owner)?,
        normalize_slug(strip_git_suffix(repo))?,
    ))
}

/// Resolve the effective account choice for `(host, repository)` across opt-in `repo_routes` and
/// legacy per-host `legacy_host_choices`.
///
/// Precedence:
/// 1. `<host>/<owner>/<repo>` in `repo_routes`
/// 2. `<host>/<owner>` in `repo_routes`
/// 3. `<host>` across `repo_routes` and `legacy_host_choices` (conflicting logins fail closed)
///
/// Fails closed on malformed route keys, duplicate normalized selectors, conflicting host rules,
/// malformed repository names when repo/owner routes exist for `host`, or invalid matched logins.
pub fn resolve_effective_choice(
    repo_routes: Option<&HashMap<String, String>>,
    legacy_host_choices: Option<&HashMap<String, String>>,
    host: &str,
    repository: Option<&str>,
) -> Result<Option<AccountRouteMatch>, AccountRoutingError> {
    let host = normalize_host(host).ok_or(AccountRoutingError::InvalidHost)?;

    let mut parsed_routes: HashMap<AccountRouteSelector, String> = HashMap::new();
    let mut host_has_scoped_routes = false;
    if let Some(routes) = repo_routes {
        for (raw_key, login) in routes {
            let selector =
                AccountRouteSelector::parse(raw_key).ok_or(AccountRoutingError::InvalidRule)?;
            if selector.host() == host && !matches!(selector, AccountRouteSelector::Host(_)) {
                host_has_scoped_routes = true;
            }
            if parsed_routes.insert(selector, login.clone()).is_some() {
                return Err(AccountRoutingError::AmbiguousRule);
            }
        }
    }

    let legacy_host_login = if let Some(choices) = legacy_host_choices {
        let mut matched: Option<&str> = None;
        for (raw_key, login) in choices {
            if normalize_host(raw_key).as_deref() == Some(host.as_str()) {
                if matched.is_some() {
                    return Err(AccountRoutingError::AmbiguousRule);
                }
                matched = Some(login.as_str());
            }
        }
        matched.map(str::to_owned)
    } else {
        None
    };

    let owner_repo = match repository {
        Some(raw) => match parse_owner_repo(raw) {
            Some(pair) => Some(pair),
            None if host_has_scoped_routes => return Err(AccountRoutingError::InvalidRepository),
            None => None,
        },
        None => None,
    };

    if let Some((owner, repo)) = owner_repo {
        if let Some(login) = parsed_routes.get(&AccountRouteSelector::Repo {
            host: host.clone(),
            owner: owner.clone(),
            repo,
        }) {
            return validate_matched_login(AccountRouteScope::Repo, login);
        }
        if let Some(login) = parsed_routes.get(&AccountRouteSelector::Owner {
            host: host.clone(),
            owner,
        }) {
            return validate_matched_login(AccountRouteScope::Owner, login);
        }
    }

    let route_host_login = parsed_routes.get(&AccountRouteSelector::Host(host));
    let combined_host_login = match (route_host_login, legacy_host_login.as_deref()) {
        (Some(route_login), Some(legacy_login)) => {
            if !route_login.eq_ignore_ascii_case(legacy_login) {
                return Err(AccountRoutingError::AmbiguousRule);
            }
            Some(route_login.as_str())
        }
        (Some(route_login), None) => Some(route_login.as_str()),
        (None, Some(legacy_login)) => Some(legacy_login),
        (None, None) => None,
    };

    match combined_host_login {
        Some(login) => validate_matched_login(AccountRouteScope::Host, login),
        None => Ok(None),
    }
}

fn validate_matched_login(
    scope: AccountRouteScope,
    login: &str,
) -> Result<Option<AccountRouteMatch>, AccountRoutingError> {
    if !valid_account(login) {
        return Err(AccountRoutingError::InvalidAccount);
    }
    Ok(Some(AccountRouteMatch {
        scope,
        login: login.to_owned(),
    }))
}

/// Target `(host, Option<owner/repo>)` extracted from a `gh` CLI invocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhCliTarget {
    Resolved {
        host: String,
        repository: Option<String>,
    },
    NeedsOriginFallback,
}

fn parse_repo_flag_value(raw: &str) -> Result<(String, String), AccountRoutingError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains("://")
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.contains(['?', '#', '\\', ' '])
        || trimmed.chars().any(char::is_control)
    {
        return Err(AccountRoutingError::InvalidRepository);
    }
    let parts: Vec<&str> = trimmed.split('/').collect();
    match parts.as_slice() {
        [owner, repo] => {
            let (owner, repo) = parse_owner_repo(&format!("{owner}/{repo}"))
                .ok_or(AccountRoutingError::InvalidRepository)?;
            Ok(("github.com".to_owned(), format!("{owner}/{repo}")))
        }
        [host, owner, repo] => {
            let host = normalize_host(host).ok_or(AccountRoutingError::InvalidHost)?;
            let (owner, repo) = parse_owner_repo(&format!("{owner}/{repo}"))
                .ok_or(AccountRoutingError::InvalidRepository)?;
            Ok((host, format!("{owner}/{repo}")))
        }
        _ => Err(AccountRoutingError::InvalidRepository),
    }
}

fn flag_value<'a>(
    args: &[&'a str],
    idx: &mut usize,
    names: &[&str],
) -> Option<Result<&'a str, AccountRoutingError>> {
    let arg = *args.get(*idx)?;
    for name in names {
        if arg == *name {
            return match args.get(*idx + 1) {
                Some(val) if !val.is_empty() && !val.starts_with('-') => {
                    *idx += 1;
                    Some(Ok(*val))
                }
                _ => Some(Err(AccountRoutingError::InvalidRule)),
            };
        }
        if let Some(rest) = arg.strip_prefix(name).and_then(|s| s.strip_prefix('=')) {
            if rest.is_empty() {
                return Some(Err(AccountRoutingError::InvalidRule));
            }
            return Some(Ok(rest));
        }
    }
    None
}

fn parse_api_endpoint_repo(raw_endpoint: &str) -> Result<Option<String>, AccountRoutingError> {
    let without_fragment = raw_endpoint.split('#').next().unwrap_or(raw_endpoint);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let trimmed = without_query.trim().trim_start_matches('/');
    let mut segments = trimmed.split('/');
    let Some(first) = segments.next() else {
        return Ok(None);
    };
    if !first.eq_ignore_ascii_case("repos") {
        return Ok(None);
    }
    let (Some(owner), Some(repo)) = (segments.next(), segments.next()) else {
        return Err(AccountRoutingError::InvalidRepository);
    };
    let (owner, repo) = parse_owner_repo(&format!("{owner}/{repo}"))
        .ok_or(AccountRoutingError::InvalidRepository)?;
    Ok(Some(format!("{owner}/{repo}")))
}

/// Extract `(host, Option<owner/repo>)` from `gh` CLI arguments so `GhCliPrDriver` selects the
/// matching routed account for `--repo`/`-R`, `gh api repos/<owner>/<repo>`, `gh repo create`,
/// `--hostname`, or delegates to `remote.origin.url`.
pub fn extract_gh_cli_target(args: &[&str]) -> Result<GhCliTarget, AccountRoutingError> {
    // 1. Explicit --repo / -R flag takes precedence across gh subcommands.
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--" {
            break;
        }
        if let Some(val) = flag_value(args, &mut i, &["--repo", "-R"]) {
            let (host, repository) = parse_repo_flag_value(val?)?;
            return Ok(GhCliTarget::Resolved {
                host,
                repository: Some(repository),
            });
        }
        i += 1;
    }

    // 2. `gh api`: extract --hostname (default github.com) and positional `repos/<owner>/<repo>`.
    if args.first() == Some(&"api") {
        let mut host = "github.com".to_owned();
        let mut positional: Option<&str> = None;
        let mut idx = 1;
        let mut after_dd = false;
        while idx < args.len() {
            let arg = args[idx];
            if !after_dd && arg == "--" {
                after_dd = true;
                idx += 1;
                continue;
            }
            if !after_dd {
                if let Some(val) = flag_value(args, &mut idx, &["--hostname"]) {
                    host = normalize_host(val?).ok_or(AccountRoutingError::InvalidHost)?;
                    idx += 1;
                    continue;
                }
                if flag_value(
                    args,
                    &mut idx,
                    &[
                        "-H",
                        "--header",
                        "-X",
                        "--method",
                        "-f",
                        "--raw-field",
                        "-F",
                        "--field",
                        "--input",
                        "--jq",
                        "-q",
                        "--template",
                        "-t",
                        "--cache",
                        "-p",
                        "--preview",
                    ],
                )
                .is_some()
                {
                    idx += 1;
                    continue;
                }
                if arg.starts_with('-') {
                    idx += 1;
                    continue;
                }
            }
            if positional.is_none() {
                positional = Some(arg);
            }
            idx += 1;
        }
        let repository = match positional {
            Some(endpoint) => parse_api_endpoint_repo(endpoint)?,
            None => None,
        };
        return Ok(GhCliTarget::Resolved { host, repository });
    }

    // 3. `gh repo create [owner/repo | host/owner/repo | name]`.
    if args.starts_with(&["repo", "create"]) {
        let mut idx = 2;
        let mut after_dd = false;
        while idx < args.len() {
            let arg = args[idx];
            if !after_dd && arg == "--" {
                after_dd = true;
                idx += 1;
                continue;
            }
            if !after_dd {
                if flag_value(
                    args,
                    &mut idx,
                    &[
                        "-d",
                        "--description",
                        "-h",
                        "--homepage",
                        "-l",
                        "--license",
                        "-g",
                        "--gitignore",
                        "-p",
                        "--template",
                        "-t",
                        "--team",
                        "-r",
                        "--remote",
                        "-s",
                        "--source",
                    ],
                )
                .is_some()
                {
                    idx += 1;
                    continue;
                }
                if arg.starts_with('-') {
                    idx += 1;
                    continue;
                }
            }
            if arg.contains('/') {
                let (host, repository) = parse_repo_flag_value(arg)?;
                return Ok(GhCliTarget::Resolved {
                    host,
                    repository: Some(repository),
                });
            }
            return Ok(GhCliTarget::Resolved {
                host: "github.com".to_owned(),
                repository: None,
            });
        }
        return Ok(GhCliTarget::Resolved {
            host: "github.com".to_owned(),
            repository: None,
        });
    }

    // 4. Standalone --hostname flag (e.g., `gh auth status --hostname ...`).
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--" {
            break;
        }
        if let Some(val) = flag_value(args, &mut i, &["--hostname"]) {
            let host = normalize_host(val?).ok_or(AccountRoutingError::InvalidHost)?;
            return Ok(GhCliTarget::Resolved {
                host,
                repository: None,
            });
        }
        i += 1;
    }

    Ok(GhCliTarget::NeedsOriginFallback)
}

#[cfg(test)]
#[path = "account_routing_tests.rs"]
mod tests;
