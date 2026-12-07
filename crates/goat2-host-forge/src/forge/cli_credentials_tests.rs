//! CLI login resolution with a fake gh (no network, no real environment, keychain or gh config).

use super::*;

const FAKE_GH: &str = r#"#!/bin/sh
dir="$(dirname "$0")"
echo "$*" >> "$dir/calls.log"
case "$1 $2" in
  "auth token")
    if [ -n "$GH_TOKEN$GITHUB_TOKEN$GH_ENTERPRISE_TOKEN$GITHUB_ENTERPRISE_TOKEN" ]; then echo "LEAK" >> "$dir/calls.log"; fi
    if [ -f "$dir/token-$4" ]; then cat "$dir/token-$4"; exit 0; fi
    echo "no oauth token found for $4" >&2; exit 1;;
  "api --hostname")
    if [ "$3" = "github.com" ]; then tok="$GH_TOKEN"; else tok="$GH_ENTERPRISE_TOKEN"; [ "$GH_HOST" = "$3" ] || tok=""; fi
    if [ -f "$dir/offline" ]; then echo "error connecting to $3" >&2; exit 1; fi
    case "$tok" in
      tok-alice*) echo alice;;
      tok-bob*) echo bob;;
      *) echo "HTTP 401: Bad credentials (https://$3/user)" >&2; exit 1;;
    esac;;
esac
"#;

struct Fake {
    dir: tempfile::TempDir,
}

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
            ("PATH".to_owned(), OsString::from("/usr/bin:/bin")),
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
        })
    }
}

fn account(snapshot: &CredentialSnapshot) -> &str {
    snapshot.identity().account().unwrap()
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
    // launchd's PATH: gh is not on it.
    let creds = CliCredentials::new(CliCredentialConfig {
        gh_program: None,
        env: Some(fake.env(&[("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")])),
        search_dirs: Some(vec![PathBuf::from("/nonexistent-goat-test"), fake.bin()]),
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
async fn primed_source_serves_its_first_snapshot_then_reads_again() {
    let fake = Fake::new();
    fake.login("github.com", "tok-alice-1");
    let creds = fake.credentials(&[]);
    let first = creds.resolve("github.com").await.unwrap();
    let primed = PrimedCredentialSource::new(first.clone(), creds.source("github.com"));
    assert_eq!(
        primed.snapshot().await.unwrap().identity(),
        first.identity()
    );
    assert_eq!(fake.calls().matches("auth token").count(), 1);
    fake.login("github.com", "tok-bob-1");
    assert_eq!(account(&primed.snapshot().await.unwrap()), "bob");
}
