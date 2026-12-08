use super::*;
use std::ffi::OsString;

#[cfg(unix)]
async fn port_origin_action(choice: &str) -> Result<String, GitActionError> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    std::fs::write(&gh, r#"#!/bin/sh
case "$1 $2" in
  'auth token') [ "$4" = 'enterprise.example:8443' ] && [ "$6" = bob ] && { printf 'tok-bob\n'; exit 0; }; exit 1;;
  'api --hostname') [ "$3" = 'enterprise.example:8443' ] && [ "$GH_HOST" = 'enterprise.example:8443' ] && [ "$GH_ENTERPRISE_TOKEN" = tok-bob ] && { printf 'bob\n'; exit 0; }; exit 1;;
  'pr create') [ "$GH_HOST" = 'enterprise.example:8443' ] && [ "$GH_ENTERPRISE_TOKEN" = tok-bob ] && { printf 'chosen\n'; exit 0; }; printf 'active\n'; exit 0;;
esac
exit 1
"#).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cli = CliCredentials::new(CliCredentialConfig {
        gh_program: Some(gh.clone()),
        env: Some(HashMap::from([
            ("PATH".into(), dir.path().as_os_str().to_owned()),
            ("HOME".into(), dir.path().as_os_str().to_owned()),
        ])),
        search_dirs: Some(vec![]),
        timeout: None,
    });
    let choice = choice.to_owned();
    cli.set_choices_getter(Arc::new(move || {
        HashMap::from([("enterprise.example:8443".into(), choice.clone())])
    }));
    assert!(
        goat2_host_testkit::git()
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    assert!(
        goat2_host_testkit::git()
            .args([
                "remote",
                "add",
                "origin",
                "https://enterprise.example:8443/org/repo.git"
            ])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    GhCliPrDriver::with_credentials(gh, cli)
        .run_gh(dir.path(), &["pr", "create"], None)
        .await
}

#[cfg(unix)]
#[tokio::test]
async fn port_origin_uses_selected_account() {
    assert_eq!(port_origin_action("bob").await.unwrap().trim(), "chosen");
}

#[test]
fn origin_host_keeps_a_web_port_and_drops_an_ssh_port() {
    let host = |remote: &str| parse_origin(remote).map(|(host, _)| host);
    assert_eq!(
        host("https://Enterprise.Example:8443/org/repo.git").as_deref(),
        Some("enterprise.example:8443")
    );
    assert_eq!(
        host("https://github.com:443/org/repo.git").as_deref(),
        Some("github.com")
    );
    assert_eq!(
        host("ssh://git@gitlab.example.com:2222/group/repo.git").as_deref(),
        Some("gitlab.example.com")
    );
    assert_eq!(
        host("ssh://git@ssh.github.com:443/org/repo.git").as_deref(),
        Some("ssh.github.com")
    );
    assert_eq!(
        host("git@github.com:org/repo.git").as_deref(),
        Some("github.com")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn port_origin_missing_account_fails_closed() {
    let error = port_origin_action("missing").await.unwrap_err().to_string();
    assert!(error.contains("missing") && error.contains("enterprise.example:8443"));
}

#[cfg(unix)]
#[tokio::test]
async fn gh_actions_use_selected_token_and_fail_closed() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    let script = r#"#!/bin/sh
case "$1 $2" in
  'auth token') [ "$6" = bob ] && { printf 'tok-bob\n'; exit 0; }; exit 1;;
  'api --hostname') [ "$GH_TOKEN" = tok-bob ] && { printf 'bob\n'; exit 0; }; exit 1;;
  'repo create'|'pr create') [ "$GH_TOKEN" = tok-bob ] && { printf 'chosen\n'; exit 0; }; [ -z "$GH_TOKEN" ] && { printf 'active\n'; exit 0; }; exit 1;;
esac
exit 1
"#;
    std::fs::write(&gh, script).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cli = CliCredentials::new(CliCredentialConfig {
        gh_program: Some(gh.clone()),
        env: Some(HashMap::from([
            ("PATH".into(), dir.path().as_os_str().to_owned()),
            ("HOME".into(), dir.path().as_os_str().to_owned()),
        ])),
        search_dirs: Some(vec![]),
        timeout: None,
    });
    let choices = Arc::new(std::sync::Mutex::new(HashMap::from([(
        "github.com".to_owned(),
        "bob".to_owned(),
    )])));
    let shared = choices.clone();
    cli.set_choices_getter(Arc::new(move || shared.lock().unwrap().clone()));
    let driver = GhCliPrDriver::with_credentials(gh, cli);
    assert!(
        goat2_host_testkit::git()
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    assert!(
        goat2_host_testkit::git()
            .args(["remote", "add", "origin", "https://github.com/org/repo.git"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        driver
            .run_gh(dir.path(), &["pr", "create"], None)
            .await
            .unwrap()
            .trim(),
        "chosen"
    );
    assert_eq!(
        driver
            .run_gh(dir.path(), &["repo", "create", "org/repo"], None)
            .await
            .unwrap()
            .trim(),
        "chosen"
    );
    choices
        .lock()
        .unwrap()
        .insert("github.com".into(), "missing".into());
    assert!(
        driver
            .run_gh(dir.path(), &["repo", "create", "org/repo"], None)
            .await
            .unwrap_err()
            .to_string()
            .contains("missing")
    );
    choices.lock().unwrap().clear();
    assert_eq!(
        driver
            .run_gh(dir.path(), &["repo", "create", "org/repo"], None)
            .await
            .unwrap()
            .trim(),
        "active"
    );
}

fn isolated_cli(env: &[(&str, &str)]) -> ForgeHostConfig {
    ForgeHostConfig {
        cli_credentials: Some(CliCredentialConfig {
            gh_program: None,
            env: Some(
                env.iter()
                    .map(|(key, value)| ((*key).to_owned(), std::ffi::OsString::from(*value)))
                    .collect(),
            ),
            search_dirs: Some(Vec::new()),
            timeout: None,
        }),
        ..Default::default()
    }
}

async fn credential_error(host: &ForgeHost, name: &str) -> String {
    match host.resolve_credential_source(Some(name), None).await {
        Ok(_) => panic!("expected no credential for {name}"),
        Err(error) => error.to_string(),
    }
}

#[tokio::test]
async fn gitlab_and_github_hosts_get_their_own_sign_in_hint() {
    let dir = tempfile::tempdir().unwrap();
    // No gh or glab anywhere: an empty PATH and no install folders.
    let host = ForgeHost::open(
        dir.path().to_owned(),
        Some(isolated_cli(&[
            ("PATH", "/nonexistent-goat-test-path"),
            ("GITLAB_HOST", "Git.Acme.Example"),
        ])),
        None,
    );
    for gitlab in ["gitlab.com", "git.acme.example"] {
        let error = credential_error(&host, gitlab).await;
        assert!(
            error.contains(&format!("glab auth login --hostname {gitlab}")),
            "{error}"
        );
        assert!(!error.contains("gh auth login"), "{error}");
    }
    let error = credential_error(&host, "github.com").await;
    assert!(error.contains("GitHub CLI (gh) was not found"), "{error}");
    assert!(
        !error.contains("glab auth login --hostname github.com"),
        "{error}"
    );
}

#[tokio::test]
async fn gitlab_host_cannot_claim_a_github_host() {
    let dir = tempfile::tempdir().unwrap();
    for (gitlab_host, github_host) in [
        ("github.com", "github.com"),
        ("tenant.ghe.com", "tenant.ghe.com"),
    ] {
        let host = ForgeHost::open(
            dir.path().to_owned(),
            Some(isolated_cli(&[
                ("PATH", "/nonexistent-goat-test-path"),
                ("GITLAB_HOST", gitlab_host),
            ])),
            None,
        );
        let error = credential_error(&host, github_host).await;
        assert!(!error.contains("glab auth login"), "{error}");
    }
}

#[test]
fn github_lookup_accepts_only_a_complete_unambiguous_404() {
    let output = |success, stdout: &str, stderr: &str| GhProcessOutput {
        success,
        exit_code: Some(if success { 0 } else { 1 }),
        stdout: stdout.as_bytes().to_vec(),
        stderr: stderr.as_bytes().to_vec(),
    };
    let not_found =
        "HTTP/2.0 404 Not Found\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\"}";
    let mut killed = output(false, not_found, "gh: Not Found (HTTP 404)");
    killed.exit_code = None;
    assert!(parse_github_lookup_response(killed).is_err());
    assert!(matches!(
        parse_github_lookup_response(output(false, not_found, "gh: Not Found (HTTP 404)\n")),
        Ok(PublishRepositoryLookup::ConfirmedAbsent)
    ));
    for (success, body, error) in [
        (true, not_found, "gh: Not Found (HTTP 404)"),
        (false, not_found, "gh: rate limit (HTTP 429)"),
        (
            false,
            "HTTP/2.0 403 Forbidden\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\"}",
            "gh: Not Found (HTTP 404)",
        ),
        (
            false,
            "HTTP/2.0 404 Not Found\nContent-Type: application/json\r\n\r\n{broken",
            "gh: Not Found (HTTP 404)",
        ),
        (
            false,
            "HTTP/2.0 404 Not Found\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\",\"errors\":[{\"message\":\"rate limit\"}]}",
            "gh: Not Found (HTTP 404)",
        ),
        (
            false,
            "HTTP/2.0 404 Not Found\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\",\"status\":\"403\"}",
            "gh: Not Found (HTTP 404)",
        ),
        (
            false,
            "HTTP/2.0 404 Not Found\n\n{\"message\":\"Not Found\"}",
            "gh: Not Found (HTTP 404)",
        ),
        (false, "not an HTTP response", "gh: Not Found (HTTP 404)"),
        (
            false,
            "HTTP/2.0 404\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\"}",
            "gh: Not Found (HTTP 404)",
        ),
        (
            false,
            "HTTP/2.0 0404 Not Found\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\"}",
            "gh: Not Found (HTTP 404)",
        ),
        (
            false,
            "HTTP/2.0 404 Not Found\nContent-Type: text/plain\r\nContent-Type: application/json\r\n\r\n{\"message\":\"Not Found\"}",
            "gh: Not Found (HTTP 404)",
        ),
        (
            false,
            "HTTP/2.0 404 Not Found\nContent-Type: invalid+json\r\n\r\n{\"message\":\"Not Found\"}",
            "gh: Not Found (HTTP 404)",
        ),
        (
            true,
            "HTTP/2.0 200 OK\nContent-Type: application/json\r\n\r\n{}",
            "",
        ),
    ] {
        assert!(parse_github_lookup_response(output(success, body, error)).is_err());
    }
    let existing = "HTTP/2.0 200 OK\nContent-Type: application/json\r\n\r\n{\"full_name\":\"owner/repo\",\"owner\":\"owner\",\"visibility\":\"public\",\"archived\":false}";
    assert!(
        matches!(parse_github_lookup_response(output(true, existing, "")), Ok(PublishRepositoryLookup::Existing { visibility: Some(value), archived: Some(false), .. }) if value == "public")
    );
    let partial = "HTTP/2.0 200 OK\nContent-Type: application/json\r\n\r\n{\"full_name\":\"owner/repo\",\"owner\":null,\"visibility\":\"public\",\"archived\":null}";
    assert!(
        matches!(parse_github_lookup_response(output(true, partial, "")), Ok(PublishRepositoryLookup::Existing { owner: None, visibility: Some(value), archived: None, .. }) if value == "public")
    );
}

#[test]
fn existing_repository_error_shows_safe_state_even_when_it_differs() {
    let error = existing_publish_error(
        "owner/repo",
        Some("other/repo".into()),
        Some("other".into()),
        None,
        Some(true),
    )
    .to_string();
    assert!(error.contains("https://github.com/owner/repo"));
    assert!(error.contains("reported name: other/repo"));
    assert!(error.contains("owner: other"));
    assert!(error.contains("visibility: unknown"));
    assert!(error.contains("archived: yes"));
}

// goat2_server_full_archive: a headless install has no GOAT2_FORGE_HELPER_* variables; the forge helper and
// Node the server archive ships beside goat2-host serve PR list, detail and watch.
#[test]
fn a_headless_install_uses_the_forge_helper_and_node_beside_the_host() {
    let dir = tempfile::tempdir().unwrap();
    assert!(helper_config_from_vars(None, None, None, Some(dir.path())).is_none());
    let entry = dir.path().join("forge-helper").join("dist").join("main.js");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, "// helper").unwrap();
    // The helper alone is not enough: the forge helper needs an absolute Node.
    assert!(helper_config_from_vars(None, None, None, Some(dir.path())).is_none());
    let node = if cfg!(windows) {
        dir.path().join("node").join("node.exe")
    } else {
        dir.path().join("node").join("bin").join("node")
    };
    std::fs::create_dir_all(node.parent().unwrap()).unwrap();
    std::fs::write(&node, "node").unwrap();
    let cfg =
        helper_config_from_vars(None, None, None, Some(dir.path())).expect("bundled forge helper");
    assert_eq!(cfg.program, node);
    // PERF-P1-04: the heap ceiling goes before the entry.
    assert_eq!(
        cfg.args,
        vec![
            OsString::from("--max-old-space-size=512"),
            entry.into_os_string()
        ]
    );
    assert!(!cfg.run_as_node);
    // An explicit entry still needs its explicit Node (the desktop app sets both).
    assert!(
        helper_config_from_vars(
            None,
            Some(OsString::from("/app/forge-helper/dist/main.js")),
            None,
            Some(dir.path())
        )
        .is_none()
    );
}

// An explicit-URL read from a thread folder that is not on this host runs from the host's data
// folder (credential_context_cwd); the helper must know that folder so it reads such a request
// from the URL's own destination instead of looking for a checkout there.
#[tokio::test]
async fn the_production_helper_learns_the_host_credential_context_folder() {
    let dir = tempfile::tempdir().unwrap();
    let (node, entry) = if cfg!(windows) {
        (r"C:\node\node.exe", r"C:\goat\forge-helper\main.js")
    } else {
        ("/opt/node/bin/node", "/opt/goat/forge-helper/main.js")
    };
    let cfg = helper_config_from_vars(
        Some(OsString::from(node)),
        Some(OsString::from(entry)),
        None,
        None,
    )
    .expect("helper config");
    let cfg = helper_config_with_credential_context(cfg, dir.path());
    assert_eq!(cfg.initialize["protocol"], json!(1));
    assert_eq!(cfg.initialize["driver"], json!("v1"));
    assert_eq!(
        cfg.initialize["settings"]["credentialContext"],
        json!(dir.path().to_str().unwrap()),
        "{}",
        cfg.initialize
    );
    let host = ForgeHost::open(
        dir.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    assert_eq!(
        host.credential_context_cwd(Path::new("repo/x")).await,
        dir.path(),
        "reads from a foreign folder run from the folder the helper was told about"
    );
    let absent = dir.path().join("elsewhere").join("repo");
    assert_eq!(
        host.credential_context_cwd(&absent).await,
        dir.path(),
        "an absolute folder that does not exist here is another machine's"
    );
    let checkout = dir.path().join("checkout");
    std::fs::create_dir_all(&checkout).unwrap();
    assert_eq!(host.credential_context_cwd(&checkout).await, checkout);
}

#[test]
fn helper_config_from_vars_parses_run_as_node_and_serves_forge() {
    let node_path = if cfg!(windows) {
        r"C:\Program Files\GOAT\GOAT.exe"
    } else {
        "/Applications/GOAT.app/Contents/MacOS/GOAT"
    };
    let entry_path = if cfg!(windows) {
        r"C:\Program Files\GOAT\resources\forge-helper.cjs"
    } else {
        "/Applications/GOAT.app/Contents/Resources/forge-helper.cjs"
    };

    // 1. With GOAT2_FORGE_HELPER_RUN_AS_NODE=1 -> run_as_node == true.
    let cfg_on = helper_config_from_vars(
        Some(OsString::from(node_path)),
        Some(OsString::from(entry_path)),
        Some(OsString::from("1")),
        None,
    )
    .expect("helper config with run_as_node=1");
    assert_eq!(cfg_on.program, PathBuf::from(node_path));
    // The packaged app's Electron as Node gets the heap ceiling too (its fuses turn NODE_OPTIONS off).
    assert_eq!(
        cfg_on.args,
        vec![
            OsString::from("--max-old-space-size=512"),
            OsString::from(entry_path)
        ]
    );
    assert!(cfg_on.run_as_node);

    // 2. With GOAT2_FORGE_HELPER_RUN_AS_NODE unset -> run_as_node == false.
    let cfg_off = helper_config_from_vars(
        Some(OsString::from(node_path)),
        Some(OsString::from(entry_path)),
        None,
        None,
    )
    .expect("helper config with run_as_node unset");
    assert!(!cfg_off.run_as_node);

    // 3. Relative program path or missing vars -> None.
    assert!(
        helper_config_from_vars(
            Some(OsString::from("node")),
            Some(OsString::from(entry_path)),
            Some(OsString::from("1")),
            None,
        )
        .is_none()
    );
    assert!(helper_config_from_vars(None, Some(OsString::from(entry_path)), None, None).is_none());
    assert!(helper_config_from_vars(Some(OsString::from(node_path)), None, None, None).is_none());

    // 4. ForgeHost constructed with this configured helper reports serves_forge() == true.
    let dir = tempfile::tempdir().unwrap();
    let host_explicit = ForgeHost::open(
        dir.path().to_path_buf(),
        Some(ForgeHostConfig {
            helper: Some(Arc::new(HelperBackend::new(cfg_on))),
            ..Default::default()
        }),
        None,
    );
    assert!(host_explicit.serves_forge());

    // 5. Explicit `Some(ForgeHostConfig::default())` stays unconfigured even if ambient
    // `GOAT2_FORGE_HELPER_*` vars are present in the enclosing GOAT 2 environment.
    let host_default = ForgeHost::open(
        dir.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    assert!(!host_default.serves_forge());
}

#[cfg(unix)]
thread_local! {
    static FORKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(unix)]
unsafe extern "C" fn count_fork() {
    FORKS.with(|forks| forks.set(forks.get() + 1));
}

/// Forks made by the calling thread so far: `fork` runs `pthread_atfork` prepare handlers in
/// the forking thread, `posix_spawn` never does.
#[cfg(unix)]
fn forks_on_this_thread() -> usize {
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| {
        // SAFETY: the handler only bumps a const-initialized thread-local counter.
        assert_eq!(
            unsafe { libc::pthread_atfork(Some(count_fork), None, None) },
            0
        );
    });
    FORKS.with(std::cell::Cell::get)
}

/// The PR driver clears the environment, and std forks for a bare program name once the
/// child's PATH changed (macOS `_notify_fork_child`, backlog P1 "pre_exec forces fork+exec").
/// The production default is the bare `gh`; before it was resolved this spawn forked once.
#[cfg(unix)]
#[tokio::test]
async fn a_bare_gh_name_is_resolved_without_fork() {
    let dir = tempfile::tempdir().unwrap();
    let before = forks_on_this_thread();
    let error = GhCliPrDriver::new("goat2-no-such-gh-cli")
        .run_gh(dir.path(), &["pr", "list"], None)
        .await
        .unwrap_err();
    assert_eq!(forks_on_this_thread(), before, "the gh spawn forked");
    assert!(
        matches!(&error, GitActionError::Unavailable(message) if message == "GitHub CLI (gh) is not installed."),
        "unexpected error: {error:?}"
    );
}
