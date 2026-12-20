//! Focused unit tests for fail-closed owner/repo multi-account forge routing.

use std::collections::HashMap;

use super::*;

#[test]
fn precedence_prefers_exact_repo_over_owner_over_host() {
    let routes = HashMap::from([
        ("github.com".to_owned(), "personal".to_owned()),
        ("github.com/acme".to_owned(), "work-org".to_owned()),
        (
            "GitHub.com/Acme/Secret-Repo".to_owned(),
            "work-bot".to_owned(),
        ),
    ]);

    assert_eq!(
        resolve_effective_choice(Some(&routes), None, "github.com", Some("acme/secret-repo")),
        Ok(Some(AccountRouteMatch {
            scope: AccountRouteScope::Repo,
            login: "work-bot".to_owned(),
        }))
    );
    assert_eq!(
        resolve_effective_choice(Some(&routes), None, "github.com", Some("ACME/other.git")),
        Ok(Some(AccountRouteMatch {
            scope: AccountRouteScope::Owner,
            login: "work-org".to_owned(),
        }))
    );
    assert_eq!(
        resolve_effective_choice(Some(&routes), None, "github.com", Some("someone/project")),
        Ok(Some(AccountRouteMatch {
            scope: AccountRouteScope::Host,
            login: "personal".to_owned(),
        }))
    );
    assert_eq!(
        resolve_effective_choice(Some(&routes), None, "github.com", None),
        Ok(Some(AccountRouteMatch {
            scope: AccountRouteScope::Host,
            login: "personal".to_owned(),
        }))
    );
}

#[test]
fn ambiguous_invalid_and_conflicting_rules_fail_closed_without_leaking_values() {
    let dup = HashMap::from([
        ("GitHub.com/Acme".to_owned(), "alice".to_owned()),
        ("github.com/acme".to_owned(), "bob".to_owned()),
    ]);
    assert_eq!(
        resolve_effective_choice(Some(&dup), None, "github.com", Some("acme/repo")),
        Err(AccountRoutingError::AmbiguousRule)
    );

    // Conflicting <host> between repo_routes and legacy_host_choices fails closed.
    let routes = HashMap::from([("github.com".to_owned(), "alice".to_owned())]);
    let legacy = HashMap::from([("GitHub.com".to_owned(), "bob".to_owned())]);
    assert_eq!(
        resolve_effective_choice(Some(&routes), Some(&legacy), "github.com", None),
        Err(AccountRoutingError::AmbiguousRule)
    );

    // Matching <host> (case-insensitive) succeeds cleanly.
    let legacy_same = HashMap::from([("GitHub.com".to_owned(), "Alice".to_owned())]);
    assert_eq!(
        resolve_effective_choice(Some(&routes), Some(&legacy_same), "github.com", None),
        Ok(Some(AccountRouteMatch {
            scope: AccountRouteScope::Host,
            login: "alice".to_owned(),
        }))
    );

    // Invalid login on exact repo must fail closed and NEVER fall back to owner/host rule, nor
    // leak the raw invalid string in Display or Debug.
    let secret_canary = "ghp_superSecretTokenValue1234567890!";
    let bad_login_routes = HashMap::from([
        ("github.com".to_owned(), "personal".to_owned()),
        ("github.com/acme".to_owned(), "work-org".to_owned()),
        ("github.com/acme/repo".to_owned(), secret_canary.to_owned()),
    ]);
    let err = resolve_effective_choice(
        Some(&bad_login_routes),
        None,
        "github.com",
        Some("acme/repo"),
    )
    .unwrap_err();
    assert_eq!(err, AccountRoutingError::InvalidAccount);
    assert!(!err.to_string().contains("superSecret"));
    assert!(!format!("{err:?}").contains("superSecret"));

    // Invalid selector syntax (wildcard, scheme, traversal) fails closed.
    for bad_key in [
        "https://github.com/acme",
        "github.com/acme/*",
        "github.com/../escape",
        "github.com/acme/repo/extra",
        "",
    ] {
        let map = HashMap::from([(bad_key.to_owned(), "alice".to_owned())]);
        assert_eq!(
            resolve_effective_choice(Some(&map), None, "github.com", Some("acme/repo")),
            Err(AccountRoutingError::InvalidRule),
            "bad key: {bad_key}"
        );
    }

    // Malformed repository fails closed when host has scoped owner/repo rules.
    let scoped = HashMap::from([("github.com/acme".to_owned(), "work".to_owned())]);
    assert_eq!(
        resolve_effective_choice(Some(&scoped), None, "github.com", Some("../bad")),
        Err(AccountRoutingError::InvalidRepository)
    );
}

#[test]
fn extract_gh_cli_target_handles_repo_flags_api_endpoints_repo_create_and_errors() {
    assert_eq!(
        extract_gh_cli_target(&["pr", "list", "--repo", "acme/widgets"]),
        Ok(GhCliTarget::Resolved {
            host: "github.com".to_owned(),
            repository: Some("acme/widgets".to_owned()),
        })
    );
    assert_eq!(
        extract_gh_cli_target(&["pr", "list", "-R=enterprise.example:8443/Org/App"]),
        Ok(GhCliTarget::Resolved {
            host: "enterprise.example:8443".to_owned(),
            repository: Some("org/app".to_owned()),
        })
    );
    assert_eq!(
        extract_gh_cli_target(&[
            "api",
            "--hostname",
            "github.com",
            "--include",
            "repos/Acme/Widgets/pulls?state=open#top",
            "--jq",
            ".full_name",
        ]),
        Ok(GhCliTarget::Resolved {
            host: "github.com".to_owned(),
            repository: Some("acme/widgets".to_owned()),
        })
    );
    assert_eq!(
        extract_gh_cli_target(&[
            "api",
            "-X",
            "POST",
            "--hostname=enterprise.example:8443",
            "/repos/Org/App/pulls",
            "-f",
            "title=Hello",
        ]),
        Ok(GhCliTarget::Resolved {
            host: "enterprise.example:8443".to_owned(),
            repository: Some("org/app".to_owned()),
        })
    );
    assert_eq!(
        extract_gh_cli_target(&["api", "--hostname", "github.com", "user", "--jq", ".login"]),
        Ok(GhCliTarget::Resolved {
            host: "github.com".to_owned(),
            repository: None,
        })
    );
    assert_eq!(
        extract_gh_cli_target(&["repo", "create", "acme/new-repo", "--private"]),
        Ok(GhCliTarget::Resolved {
            host: "github.com".to_owned(),
            repository: Some("acme/new-repo".to_owned()),
        })
    );
    assert_eq!(
        extract_gh_cli_target(&["repo", "create", "-d", "hello/world", "acme/new-repo"]),
        Ok(GhCliTarget::Resolved {
            host: "github.com".to_owned(),
            repository: Some("acme/new-repo".to_owned()),
        })
    );
    assert_eq!(
        extract_gh_cli_target(&["pr", "create"]),
        Ok(GhCliTarget::NeedsOriginFallback)
    );

    // Malformed / missing values fail closed.
    assert!(extract_gh_cli_target(&["pr", "list", "--repo"]).is_err());
    assert!(extract_gh_cli_target(&["pr", "list", "--repo", "onlyone"]).is_err());
    assert!(extract_gh_cli_target(&["pr", "list", "--repo", "a/b/c/d"]).is_err());
    assert!(extract_gh_cli_target(&["api", "--hostname"]).is_err());
    assert!(
        extract_gh_cli_target(&["api", "--hostname", "github.com", "repos/only-owner"]).is_err()
    );
}
