//! CLI login resolution with a fake gh (no network, no real environment, keychain or gh config).

use super::*;

/// Dropping a call ends what the program on PATH started too: a package manager's shim starts the real one.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_call_leaves_nothing_running() {
    let held = std::sync::Arc::new(goat2_host_testkit::held_git::HeldGit::waiting());
    let git = goat2_engine_api::path_env::executable_folders(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("git.exe"))
        .find(|git| git.is_file())
        .unwrap();
    let env = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value)))
        .collect();
    let call = tokio::spawn({
        let held = std::sync::Arc::clone(&held);
        async move {
            // The call runs in the program's own folder, so git is told where to work.
            let dir = held.dir().to_str().unwrap().to_owned();
            let mut args = vec!["-C", dir.as_str()];
            args.extend(held.args());
            run(&git, &args, env, None, Duration::from_secs(60)).await
        }
    });
    let pid = held.started();
    call.abort();
    let _ = call.await;
    assert!(held.ends(pid), "a process outlived the dropped call");
}

#[cfg(unix)]
const FAKE_GH: &str = r#"#!/bin/sh
# The fake finds its own tools; the PATH it was given may hold none (and never a real gh).
PATH=$PATH:/usr/bin:/bin; export PATH
dir="$(dirname "$0")"
echo "$*" >> "$dir/calls.log"
case "$1 $2" in
  "auth token")
    if [ -f "$dir/hang" ]; then echo $$ > "$dir/hang.pid"; exec sleep 600; fi
    if [ -n "$GH_TOKEN$GITHUB_TOKEN$GH_ENTERPRISE_TOKEN$GITHUB_ENTERPRISE_TOKEN" ]; then echo "LEAK" >> "$dir/calls.log"; fi
    if [ "$5" = "--user" ]; then
      if [ -f "$dir/token-$4-$6" ]; then cat "$dir/token-$4-$6"; exit 0; fi
      exit 1
    fi
    if [ -f "$dir/token-$4" ]; then cat "$dir/token-$4"; exit 0; fi
    echo "no oauth token found for $4" >&2; exit 1;;
  "auth status")
    if [ "$5" = "--json" ]; then
      if [ -f "$dir/no-json" ]; then exit 1; fi
      echo '{"hosts":{"github.com":[{"host":"github.com","login":"alice","active":true,"state":"success"},{"host":"github.com","login":"bob","active":false,"state":"success"}]}}'
    else
      printf '%s\n' 'github.com' '  ✓ Logged in to github.com account alice' '  - Active account: true' '  ✓ Logged in to github.com account bob' '  - Active account: false' >&2
    fi;;
  "api --hostname")
    case "$3" in
      github.com|*.ghe.com) tok="$GH_TOKEN";;
      *) tok="$GH_ENTERPRISE_TOKEN"; [ "$GH_HOST" = "$3" ] || tok="";;
    esac
    if [ -z "$tok" ] && [ -f "$GH_CONFIG_DIR/stored-login" ]; then cat "$GH_CONFIG_DIR/stored-login"; exit 0; fi
    if [ -f "$dir/offline" ]; then echo "error connecting to $3" >&2; exit 1; fi
    case "$tok" in
      tok-alice*) echo alice;;
      tok-bob*) echo bob;;
      *) echo "HTTP 401: Bad credentials (https://$3/user)" >&2; exit 1;;
    esac;;
esac
"#;

#[cfg(unix)]
struct Fake {
    dir: tempfile::TempDir,
}

#[cfg(unix)]
impl Fake {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let gh = dir.path().join("bin");
        std::fs::create_dir(&gh).unwrap();
        let program = gh.join("gh");
        std::fs::write(&program, FAKE_GH).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self { dir }
    }
    fn bin(&self) -> PathBuf {
        self.dir.path().join("bin")
    }
    fn login(&self, host: &str, token: &str) {
        std::fs::write(
            self.bin().join(format!("token-{host}")),
            format!("{token}\n"),
        )
        .unwrap();
    }
    fn calls(&self) -> String {
        std::fs::read_to_string(self.bin().join("calls.log")).unwrap_or_default()
    }
    fn env(&self, extra: &[(&str, &str)]) -> HashMap<String, OsString> {
        let mut env = HashMap::from([
            ("PATH".to_owned(), self.bin().into_os_string()),
            ("HOME".to_owned(), self.dir.path().as_os_str().to_owned()),
        ]);
        for (key, value) in extra {
            env.insert((*key).to_owned(), (*value).into());
        }
        env
    }
    /// gh named explicitly.
    fn credentials(&self, extra: &[(&str, &str)]) -> Arc<CliCredentials> {
        CliCredentials::new(CliCredentialConfig {
            gh_program: Some(self.bin().join("gh")),
            env: Some(self.env(extra)),
            search_dirs: Some(Vec::new()),
            timeout: None,
        })
    }
}

#[cfg(unix)]
fn account(snapshot: &CredentialSnapshot) -> &str {
    snapshot.identity().account().unwrap()
}

#[test]
fn ghe_token_rule_ignores_port() {
    assert!(uses_gh_token("tenant.ghe.com:8443"));
    assert!(!uses_gh_token("enterprise.example:8443"));
}

#[cfg(unix)]
#[tokio::test]
async fn option_like_login_never_reaches_gh() {
    let fake = Fake::new();
    let result = fake
        .credentials(&[])
        .resolve_for_choice("github.com", Some("-malicious"))
        .await;
    assert!(result.is_err());
    assert!(!fake.calls().contains("auth token"));
}

#[cfg(unix)]
#[tokio::test]
async fn mixed_case_setting_key_matches_normalized_host() {
    let fake = Fake::new();
    fake.login("github.com-bob", "tok-bob-1");
    let credentials = fake.credentials(&[]);
    credentials.set_choices_getter(Arc::new(|| {
        HashMap::from([("GitHub.com".into(), "bob".into())])
    }));
    assert_eq!(
        account(&credentials.resolve("github.com").await.unwrap()),
        "bob"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn gh_login_gives_a_github_snapshot_with_the_verified_account() {
    let fake = Fake::new();
    fake.login("github.com", "tok-alice-1");
    let snapshot = fake.credentials(&[]).resolve("GitHub.com").await.unwrap();
    assert_eq!(snapshot.identity().provider(), "github");
    assert_eq!(snapshot.identity().origin(), "https://github.com");
    assert_eq!(account(&snapshot), "alice");
    assert_eq!(snapshot.value().unwrap().expose(), "tok-alice-1");
    assert!(!format!("{snapshot:?}").contains("tok-alice"));
    let calls = fake.calls();
    assert!(
        calls.contains("auth token --hostname github.com"),
        "{calls}"
    );
    assert!(
        !calls.contains("LEAK"),
        "gh auth token saw a token variable"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn chosen_account_is_verified_and_never_falls_back() {
    let fake = Fake::new();
    fake.login("github.com", "tok-alice-1");
    fake.login("github.com-bob", "tok-alice-1");
    let credentials = fake.credentials(&[]);
    let error = credentials
        .resolve_for_choice("github.com", Some("bob"))
        .await
        .unwrap_err();
    assert!(error.message().contains("bob"));
    assert!(error.message().contains("github.com"));
    assert!(
        fake.calls()
            .contains("auth token --hostname github.com --user bob")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn selected_login_and_discovery_follow_live_choices() {
    let fake = Fake::new();
    fake.login("github.com", "tok-alice-1");
    fake.login("github.com-bob", "tok-bob-1");
    let credentials = fake.credentials(&[]);
    let choices = Arc::new(Mutex::new(HashMap::from([(
        "github.com".to_owned(),
        "bob".to_owned(),
    )])));
    let shared = choices.clone();
    credentials.set_choices_getter(Arc::new(move || shared.lock().unwrap().clone()));
    assert_eq!(
        account(&credentials.resolve("github.com").await.unwrap()),
        "bob"
    );
    let accounts = credentials.list_accounts("github.com").await.unwrap();
    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0].account, "alice");
    assert!(accounts[0].active);
    assert_eq!(accounts[1].account, "bob");
    assert!(!accounts[1].active);
    std::fs::write(fake.bin().join("no-json"), "").unwrap();
    let text_accounts = credentials.list_accounts("github.com").await.unwrap();
    assert_eq!(text_accounts, accounts);
    choices
        .lock()
        .unwrap()
        .insert("github.com".into(), "missing".into());
    assert!(
        credentials
            .resolve("github.com")
            .await
            .unwrap_err()
            .message()
            .contains("missing")
    );
    choices.lock().unwrap().clear();
    assert_eq!(
        account(&credentials.resolve("github.com").await.unwrap()),
        "alice"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn gh_token_env_wins_over_the_gh_login_for_github_com() {
    let fake = Fake::new();
    fake.login("github.com", "tok-alice-1");
    let snapshot = fake
        .credentials(&[("GH_TOKEN", "tok-bob-env")])
        .resolve("github.com")
        .await
        .unwrap();
    assert_eq!(account(&snapshot), "bob");
    assert!(!fake.calls().contains("auth token"));
}

#[cfg(unix)]
#[tokio::test]
async fn github_com_token_never_goes_to_another_host() {
    let fake = Fake::new();
    let creds = fake.credentials(&[("GH_TOKEN", "tok-bob-env"), ("GITHUB_TOKEN", "tok-bob-2")]);
    for host in [
        "git.acme.example",
        "evil.ghe.com",
        "github.com.evil.example",
    ] {
        let problem = creds.resolve(host).await.unwrap_err();
        assert_eq!(
            problem,
            CliCredentialProblem::NotSignedIn {
                host: host.to_owned()
            }
        );
        assert!(!problem.message().contains("tok-"));
    }
    let calls = fake.calls();
    assert!(
        !calls.contains("api"),
        "no token was sent anywhere: {calls}"
    );
    assert!(!calls.contains("LEAK"), "{calls}");
}

#[cfg(unix)]
#[tokio::test]
async fn enterprise_env_token_only_for_the_gh_host_it_names() {
    let fake = Fake::new();
    let creds = fake.credentials(&[
        ("GH_HOST", "Git.Acme.Example"),
        ("GH_ENTERPRISE_TOKEN", "tok-alice-ghe"),
    ]);
    let snapshot = creds.resolve("git.acme.example").await.unwrap();
    assert_eq!(snapshot.identity().origin(), "https://git.acme.example");
    assert_eq!(account(&snapshot), "alice");
    assert_eq!(
        creds.resolve("other.acme.example").await.unwrap_err(),
        CliCredentialProblem::NotSignedIn {
            host: "other.acme.example".into()
        }
    );
    assert_eq!(
        creds.resolve("github.com").await.unwrap_err(),
        CliCredentialProblem::NotSignedIn {
            host: "github.com".into()
        }
    );
}

#[cfg(unix)]
#[tokio::test]
async fn enterprise_gh_login_is_used_for_its_own_host() {
    let fake = Fake::new();
    fake.login("git.acme.example", "tok-bob-ghe");
    let snapshot = fake
        .credentials(&[])
        .resolve("git.acme.example")
        .await
        .unwrap();
    assert_eq!(account(&snapshot), "bob");
}

#[cfg(unix)]
#[tokio::test]
async fn not_signed_in_says_what_to_run_and_retry_works_after_login() {
    let fake = Fake::new();
    let creds = fake.credentials(&[]);
    let problem = creds.resolve("github.com").await.unwrap_err();
    assert_eq!(
        problem,
        CliCredentialProblem::NotSignedIn {
            host: "github.com".into()
        }
    );
    assert!(
        problem
            .message()
            .contains("gh auth login --hostname github.com")
    );
    fake.login("github.com", "tok-alice-1");
    assert_eq!(
        account(&creds.resolve("github.com").await.unwrap()),
        "alice"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn missing_gh_is_reported_with_the_install_hint() {
    let fake = Fake::new();
    let creds = CliCredentials::new(CliCredentialConfig {
        gh_program: None,
        env: Some(fake.env(&[
            ("GH_TOKEN", "tok-alice-env"),
            ("PATH", "/nonexistent-goat-test"),
        ])),
        search_dirs: Some(Vec::new()),
        timeout: None,
    });
    let problem = creds.resolve("github.com").await.unwrap_err();
    assert_eq!(
        problem,
        CliCredentialProblem::GhMissing {
            host: "github.com".into()
        }
    );
    assert!(problem.message().contains("https://cli.github.com"));
    assert!(!problem.message().contains("tok-"));
}

#[cfg(unix)]
#[tokio::test]
async fn gh_outside_path_is_found_in_an_install_folder() {
    let fake = Fake::new();
    fake.login("github.com", "tok-alice-1");
    // A service PATH without gh's folder. Not /usr/bin: Linux machines often have a real gh there.
    let creds = CliCredentials::new(CliCredentialConfig {
        gh_program: None,
        env: Some(fake.env(&[("PATH", "/nonexistent-goat-test-path")])),
        search_dirs: Some(vec![PathBuf::from("/nonexistent-goat-test"), fake.bin()]),
        timeout: None,
    });
    assert_eq!(
        account(&creds.resolve("github.com").await.unwrap()),
        "alice"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_rejected_token_and_an_unreachable_host_are_told_apart() {
    let fake = Fake::new();
    fake.login("github.com", "tok-nobody");
    let creds = fake.credentials(&[]);
    let problem = creds.resolve("github.com").await.unwrap_err();
    assert_eq!(
        problem,
        CliCredentialProblem::Rejected {
            host: "github.com".into()
        }
    );
    assert!(problem.message().contains("gh auth refresh"));
    fake.login("github.com", "tok-alice-2");
    std::fs::write(fake.bin().join("offline"), "").unwrap();
    assert_eq!(
        creds.resolve("github.com").await.unwrap_err(),
        CliCredentialProblem::Unreachable {
            host: "github.com".into()
        }
    );
}

#[cfg(unix)]
#[tokio::test]
async fn invalid_hosts_never_reach_gh() {
    let fake = Fake::new();
    let creds = fake.credentials(&[("GH_TOKEN", "tok-alice-env")]);
    for host in [
        "",
        "github.com/x",
        "-oProxyCommand=x",
        "a b",
        "user@github.com",
        "github.com:0",
        "github.com:99999",
        "..",
        "git..hub.com",
        "github.com:",
    ] {
        assert_eq!(
            creds.resolve(host).await.unwrap_err(),
            CliCredentialProblem::InvalidHost,
            "{host}"
        );
    }
    assert_eq!(fake.calls(), "");
    assert_eq!(
        normalize_host("GitHub.com:8443").as_deref(),
        Some("github.com:8443")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn every_snapshot_reads_the_login_again_and_sees_an_account_switch() {
    let fake = Fake::new();
    fake.login("github.com", "tok-alice-1");
    let creds = fake.credentials(&[]);
    let source = creds.source("github.com");
    let first = source.snapshot().await.unwrap();
    let again = source.snapshot().await.unwrap();
    assert_eq!(first.identity(), again.identity());
    let calls = fake.calls();
    assert_eq!(calls.matches("auth token").count(), 2, "{calls}");
    assert_eq!(
        calls.matches("api --hostname").count(),
        1,
        "account is looked up once per token: {calls}"
    );
    // gh auth switch: the next snapshot carries the other account and token.
    fake.login("github.com", "tok-bob-1");
    let switched = source.snapshot().await.unwrap();
    assert_ne!(switched.identity(), first.identity());
    assert_eq!(account(&switched), "bob");
    // gh auth logout: the source stops answering.
    std::fs::remove_file(fake.bin().join("token-github.com")).unwrap();
    assert_eq!(
        source.snapshot().await.unwrap_err(),
        CredentialError::Unavailable
    );
}

#[cfg(unix)]
#[tokio::test]
async fn ghe_com_login_is_checked_with_gh_token_and_never_a_stored_login() {
    let fake = Fake::new();
    let stored = fake.dir.path().join("gh-config");
    std::fs::create_dir(&stored).unwrap();
    // Another account gh has stored: the account check must never fall back to it.
    std::fs::write(stored.join("stored-login"), "mallory\n").unwrap();
    let creds = fake.credentials(&[("GH_CONFIG_DIR", stored.to_str().unwrap())]);
    fake.login("tenant.ghe.com", "tok-alice-ghe");
    let snapshot = creds.resolve("tenant.ghe.com").await.unwrap();
    assert_eq!(account(&snapshot), "alice");
    fake.login("tenant.ghe.com", "tok-nobody");
    assert_eq!(
        creds.resolve("tenant.ghe.com").await.unwrap_err(),
        CliCredentialProblem::Rejected {
            host: "tenant.ghe.com".into()
        }
    );
    fake.login("git.acme.example", "tok-nobody");
    assert_eq!(
        creds.resolve("git.acme.example").await.unwrap_err(),
        CliCredentialProblem::Rejected {
            host: "git.acme.example".into()
        }
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_cancelled_read_kills_its_gh_and_the_next_read_sees_the_current_login() {
    let fake = Fake::new();
    fake.login("github.com", "tok-alice-1");
    std::fs::write(fake.bin().join("hang"), "").unwrap();
    let creds = fake.credentials(&[]);
    let task = tokio::spawn({
        let creds = creds.clone();
        async move { creds.resolve("github.com").await }
    });
    // Wait (bounded) until the fake gh proves it started before cancelling the read.
    let pid_file = fake.bin().join("hang.pid");
    let mut pid = None;
    for _ in 0..200 {
        if let Some(value) = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|text| text.trim().parse::<i32>().ok())
        {
            pid = Some(value);
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll interval, not a fixed wait before a read
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let pid = pid.expect("fake gh started");
    task.abort();
    let _ = task.await;
    let mut gone = false;
    for _ in 0..200 {
        // SAFETY: signal 0 only checks whether the pid still exists.
        if unsafe { libc::kill(pid, 0) } != 0 {
            gone = true;
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll interval, not a fixed wait before a read
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gone, "the cancelled read left its gh child running");
    std::fs::remove_file(fake.bin().join("hang")).unwrap();
    fake.login("github.com", "tok-bob-1");
    assert_eq!(account(&creds.resolve("github.com").await.unwrap()), "bob");
}

#[test]
fn config_debug_shows_no_values() {
    let config = CliCredentialConfig {
        gh_program: None,
        env: Some(HashMap::from([(
            "GH_TOKEN".to_owned(),
            OsString::from("tok-canary-7f3e"),
        )])),
        search_dirs: None,
        timeout: None,
    };
    let text = format!("{config:?}");
    assert!(text.contains("GH_TOKEN"));
    assert!(!text.contains("tok-canary"), "{text}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_gh_that_overruns_its_deadline_is_killed_and_reported() {
    let fake = Fake::new();
    fake.login("github.com", "tok-alice-1");
    std::fs::write(fake.bin().join("hang"), "").unwrap();
    let creds = CliCredentials::new(CliCredentialConfig {
        gh_program: Some(fake.bin().join("gh")),
        env: Some(fake.env(&[])),
        search_dirs: Some(Vec::new()),
        timeout: Some(Duration::from_millis(500)),
    });
    // The run's own deadline ends it; the outer bound only keeps a regression from hanging the suite.
    let problem = tokio::time::timeout(Duration::from_secs(20), creds.resolve("github.com"))
        .await
        .expect("resolve returned after the gh deadline")
        .unwrap_err();
    assert_eq!(
        problem,
        CliCredentialProblem::Failed {
            host: "github.com".into()
        }
    );
    // Under load the deadline can pass before the fake writes its pid; then there is nothing to
    // check. When it did start, it must be gone.
    if let Some(pid) = std::fs::read_to_string(fake.bin().join("hang.pid"))
        .ok()
        .and_then(|text| text.trim().parse::<i32>().ok())
    {
        // SAFETY: signal 0 only checks whether the pid still exists.
        assert_ne!(
            unsafe { libc::kill(pid, 0) },
            0,
            "the overrunning gh is still running"
        );
    }
}

#[cfg(windows)]
#[tokio::test]
async fn a_gh_that_overruns_its_deadline_is_killed_and_reported_on_windows() {
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh.cmd");
    // Signals it started, then hangs with its pipes open.
    std::fs::write(
        &gh,
        "@echo off\r\necho started> \"%~dp0started\"\r\nping -n 600 127.0.0.1\r\n",
    )
    .unwrap();
    let creds = CliCredentials::new(CliCredentialConfig {
        gh_program: Some(gh),
        env: Some(HashMap::from([
            (
                "SystemRoot".to_owned(),
                std::env::var_os("SystemRoot").unwrap_or_default(),
            ),
            (
                "PATH".to_owned(),
                std::env::var_os("PATH").unwrap_or_default(),
            ),
        ])),
        search_dirs: Some(Vec::new()),
        timeout: Some(Duration::from_millis(1500)),
    });
    let problem = tokio::time::timeout(Duration::from_secs(30), creds.resolve("github.com"))
        .await
        .expect("resolve returned after the gh deadline")
        .unwrap_err();
    assert!(
        dir.path().join("started").exists(),
        "the fake gh never started"
    );
    assert_eq!(
        problem,
        CliCredentialProblem::Failed {
            host: "github.com".into()
        }
    );
}

#[test]
fn gitlab_hosts_are_gitlab_com_and_gitlab_host_but_never_a_github_host() {
    let creds = |env: &[(&str, &str)]| {
        CliCredentials::new(CliCredentialConfig {
            gh_program: None,
            env: Some(
                env.iter()
                    .map(|(k, v)| ((*k).to_owned(), OsString::from(*v)))
                    .collect(),
            ),
            search_dirs: Some(Vec::new()),
            timeout: None,
        })
    };
    let plain = creds(&[]);
    assert!(plain.is_gitlab_host("gitlab.com"));
    assert!(!plain.is_gitlab_host("git.acme.example"));
    let named = creds(&[("GITLAB_HOST", " Git.Acme.Example ")]);
    assert!(named.is_gitlab_host("git.acme.example"));
    assert!(!named.is_gitlab_host("other.example"));
    for github in ["github.com", "tenant.ghe.com"] {
        assert!(
            !creds(&[("GITLAB_HOST", github)]).is_gitlab_host(github),
            "{github}"
        );
    }
    assert!(
        !creds(&[
            ("GITLAB_HOST", "git.acme.example"),
            ("GH_HOST", "git.acme.example")
        ])
        .is_gitlab_host("git.acme.example")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn owner_repo_routes_override_ambient_token_and_fail_closed() {
    let fake = Fake::new();
    fake.login("github.com", "tok-alice-default");
    fake.login("github.com-alice", "tok-alice-1");
    fake.login("github.com-bob", "tok-bob-1");
    // Ambient GH_TOKEN belongs to alice; owner/repo routes pointing to bob must NOT be hijacked.
    let creds = fake.credentials(&[("GH_TOKEN", "tok-alice-env")]);
    creds.set_repo_account_routes(HashMap::from([
        ("github.com/acme".to_owned(), "bob".to_owned()),
        ("github.com/acme/special".to_owned(), "alice".to_owned()),
        ("github.com/broken".to_owned(), "missing".to_owned()),
    ]));

    // Owner route selects bob even with ambient GH_TOKEN=tok-alice-env.
    let acme_snap = creds
        .resolve_for_repository("github.com", Some("acme/widgets"))
        .await
        .unwrap();
    assert_eq!(account(&acme_snap), "bob");
    assert_eq!(acme_snap.value().unwrap().expose(), "tok-bob-1");

    // Exact repo route overrides owner route.
    let special_snap = creds
        .resolve_for_repository("github.com", Some("ACME/Special.git"))
        .await
        .unwrap();
    assert_eq!(account(&special_snap), "alice");
    assert_eq!(special_snap.value().unwrap().expose(), "tok-alice-1");

    // Unmatched repo keeps ambient GH_TOKEN behavior.
    let other_snap = creds
        .resolve_for_repository("github.com", Some("other/project"))
        .await
        .unwrap();
    assert_eq!(account(&other_snap), "alice");
    assert_eq!(other_snap.value().unwrap().expose(), "tok-alice-env");

    // Missing routed login fails closed and never leaks any token.
    let err = creds
        .resolve_for_repository("github.com", Some("broken/repo"))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        CliCredentialProblem::ChosenAccountUnavailable {
            host: "github.com".to_owned(),
            login: "missing".to_owned(),
        }
    );
    assert!(!err.message().contains("tok-"));

    // CliCredentialSource scoped to a repository re-resolves via owner/repo routes.
    let source = creds.source_for_repository("github.com", Some("acme/widgets"));
    assert_eq!(account(&source.snapshot().await.unwrap()), "bob");
}
