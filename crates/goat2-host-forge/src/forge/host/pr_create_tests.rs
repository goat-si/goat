use super::*;

#[test]
fn pr_create_read_errors_are_distinct_and_secret_free() {
    for (diagnostic, expected) in [
        (
            "gh: forbidden (HTTP 403)",
            GitActionError::ForgeFailed("Forge access forbidden.".into()),
        ),
        (
            "gh: rate limit exceeded (HTTP 403)",
            GitActionError::ForgeFailed("Forge rate limit reached.".into()),
        ),
        (
            "dial tcp: connection refused",
            GitActionError::Unavailable("Forge temporarily unavailable.".into()),
        ),
        (
            "gh: Bad Gateway (HTTP 502)",
            GitActionError::Unavailable("Forge temporarily unavailable.".into()),
        ),
    ] {
        assert_eq!(
            classify_gh_stderr(&format!("{diagnostic} private-marker")),
            expected
        );
    }
}

#[tokio::test]
async fn pr_create_injected_authority_keeps_live_reads_fail_closed() {
    struct Offline;
    #[async_trait]
    impl ForgePrDriver for Offline {
        async fn check_ready(&self, _: &Path) -> Result<(), GitActionError> {
            Ok(())
        }

        async fn find_open_pr(
            &self,
            _: &Path,
            _: &str,
        ) -> Result<Option<PullRequestSummary>, GitActionError> {
            unreachable!("No discovery expected")
        }

        async fn create_pr(
            &self,
            _: &Path,
            _: CreatePrInput,
        ) -> Result<PullRequestSummary, GitActionError> {
            unreachable!("No creation expected")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let forge = ForgeHost::open(
        dir.path().join("data"),
        Some(ForgeHostConfig {
            pr_driver: Some(Arc::new(Offline)),
            ..Default::default()
        }),
        None,
    );
    let repo = "offline.example/org/project";
    let session = forge.pr_create_session(repo).await.unwrap();
    session.revalidate(&forge).await.unwrap();
    session.driver().check_ready(dir.path()).await.unwrap();
    assert!(matches!(
        session
            .driver()
            .remote_branch_sha(dir.path(), repo, "main")
            .await,
        Err(GitActionError::Unavailable(_))
    ));
}

#[cfg(unix)]
mod cli {
    use super::*;
    use crate::forge::credentials::{
        CredentialError, CredentialMaterial, CredentialMetadata, CredentialSnapshot,
    };
    use crate::secrets::SecretValue;
    use std::os::unix::fs::PermissionsExt;

    fn git(dir: &Path, args: &[&str]) {
        let mut cmd = goat2_host_testkit::git();
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        let status = cmd.args(args).current_dir(dir).status().unwrap();
        assert!(status.success());
    }

    fn checkout(host: &str, script: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(
            dir.path(),
            &[
                "remote",
                "add",
                "origin",
                &format!("https://{host}/org/project.git"),
            ],
        );
        git(
            dir.path(),
            &[
                "remote",
                "add",
                "fork",
                &format!("https://{host}/other/renamed.git"),
            ],
        );
        let gh = dir.path().join("gh");
        std::fs::write(
            &gh,
            format!("#!/bin/sh\nset -eu\ncd \"$(dirname \"$0\")\"\n{script}\n"),
        )
        .unwrap();
        std::fs::set_permissions(gh, std::fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    fn input(host: &str, fork: bool) -> CreatePrInput {
        let head = if fork { "other/renamed" } else { "org/project" };
        CreatePrInput {
            base_remote: "origin".into(),
            head_remote: if fork { "fork" } else { "origin" }.into(),
            expected_base_repository: Some(format!("{host}/org/project")),
            expected_head_repository: Some(format!("{host}/{head}")),
            expected_head_sha: None,
            base_branch: "main".into(),
            head_branch: "feat/x".into(),
            title: "PR".into(),
            body: "Body".into(),
            draft: true,
        }
    }

    #[tokio::test]
    async fn pr_create_pinned_same_repository_uses_bare_head() {
        let dir = checkout(
            "github.com",
            r#"
[ "$1" = api ]
cat > request
echo '{"number":7,"html_url":"https://github.com/org/project/pull/7","base":{"ref":"main","repo":{"full_name":"org/project"}},"head":{"ref":"feat/x","repo":{"full_name":"org/project"}}}'
"#,
        );
        let driver = GhCliPrDriver::new(dir.path().join("gh"));
        driver
            .create_pr(dir.path(), input("github.com", false))
            .await
            .unwrap();
        let payload: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("request")).unwrap()).unwrap();
        assert_eq!(payload["head"], "feat/x");
        assert!(payload.get("head_repo").is_none());
    }

    const SHA: &str = "abcdef0123456789abcdef0123456789abcdef01";
    const BASE: &str = "github.com/org/project";

    fn metadata(host: &str) -> CredentialMetadata {
        CredentialMetadata {
            provider: "github".into(),
            origin: format!("https://{host}"),
            account: Some("alice".into()),
            secret_kind: None,
        }
    }

    struct Switching(Mutex<Option<CredentialSnapshot>>);
    #[async_trait]
    impl CredentialSource for Switching {
        async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
            self.0
                .lock()
                .unwrap()
                .clone()
                .ok_or(CredentialError::Unavailable)
        }
    }
    fn snapshot(host: &str, token: &str) -> CredentialSnapshot {
        CredentialSnapshot::external(metadata(host), SecretValue::new(token.to_owned())).unwrap()
    }
    fn host(dir: &Path, source: Option<Arc<dyn CredentialSource>>) -> Arc<ForgeHost> {
        ForgeHost::open(
            dir.join("data"),
            Some(ForgeHostConfig {
                gh_program: Some(dir.join("gh")),
                credential_source: source,
                ..Default::default()
            }),
            None,
        )
    }

    #[tokio::test]
    async fn pr_create_missing_wrong_host_and_switched_credentials_stop_before_write() {
        let dir = checkout("github.com", "touch called; exit 1");
        let source = Arc::new(Switching(Mutex::new(None)));
        let host = host(dir.path(), Some(source.clone()));
        let auth = GitActionError::Precondition(PR_CREATE_AUTH.into());
        assert_eq!(host.pr_create_session(BASE).await.err(), Some(auth.clone()));
        *source.0.lock().unwrap() = Some(snapshot("elsewhere.example", "fixture"));
        assert_eq!(host.pr_create_session(BASE).await.err(), Some(auth.clone()));
        *source.0.lock().unwrap() = Some(snapshot("github.com", "fixture"));
        assert_eq!(
            host.pr_create_session("gitlab.com/org/project").await.err(),
            Some(GitActionError::Precondition(PR_CREATE_UNSUPPORTED.into()))
        );
        let session = host.pr_create_session(BASE).await.unwrap();
        assert_eq!(
            session
                .driver()
                .remote_branch_sha(dir.path(), "other.example/org/project", "main")
                .await,
            Err(auth.clone())
        );
        *source.0.lock().unwrap() = Some(snapshot("github.com", "replacement"));
        assert_eq!(session.revalidate(&host).await, Err(auth.clone()));
        *source.0.lock().unwrap() = None;
        assert_eq!(session.revalidate(&host).await, Err(auth));
        assert!(!dir.path().join("called").exists());
    }

    #[tokio::test]
    async fn pr_create_implicit_cli_login_is_reread_before_create() {
        let dir = checkout(
            "github.com",
            r#"
case "$1 $2" in
"auth token") [ "$4" = github.com ]; cat login ;;
"api --hostname")
  [ "$3" = github.com ] && [ "$4" = user ] || exit 1
  case "$GH_TOKEN" in
  fixture-a) echo alice ;;
  fixture-b) echo bob ;;
  *) exit 1 ;;
  esac ;;
*) touch unexpected; exit 1 ;;
esac
"#,
        );
        let gh = dir.path().join("gh");
        let login = dir.path().join("login");
        std::fs::write(&login, "fixture-a").unwrap();
        let forge = ForgeHost::open(
            dir.path().join("data"),
            Some(ForgeHostConfig {
                cli_credentials: Some(CliCredentialConfig {
                    gh_program: Some(gh.clone()),
                    env: Some(HashMap::from([("PATH".into(), "/usr/bin:/bin".into())])),
                    ..Default::default()
                }),
                gh_program: Some(gh),
                ..Default::default()
            }),
            None,
        );
        let session = forge.pr_create_session(BASE).await.unwrap();
        session.revalidate(&forge).await.unwrap();
        std::fs::write(&login, "fixture-b").unwrap();
        assert_eq!(
            session.revalidate(&forge).await,
            Err(GitActionError::Precondition(PR_CREATE_AUTH.into()))
        );
        assert!(!dir.path().join("unexpected").exists());
    }

    #[tokio::test]
    async fn pr_create_configured_fence_covers_spawn_after_revalidation() {
        let dir = checkout("github.com", "touch called; exit 1");
        let host = host(dir.path(), None);
        let store = host.credentials().unwrap();
        let material = || CredentialMaterial::Value(SecretValue::new("fixture".to_owned()));
        let id = store.create(metadata("github.com"), material()).unwrap();
        let session = host.pr_create_session(BASE).await.unwrap();
        session.revalidate(&host).await.unwrap();
        store
            .rotate(&id, metadata("github.com"), material())
            .unwrap();
        let auth = GitActionError::Precondition(PR_CREATE_AUTH.into());
        assert_eq!(
            session
                .driver()
                .create_pr(dir.path(), guarded("github.com", false))
                .await
                .unwrap_err(),
            auth
        );
        assert_eq!(session.revalidate(&host).await, Err(auth.clone()));
        store.disconnect(&id).unwrap();
        assert_eq!(session.revalidate(&host).await, Err(auth));
        assert!(!dir.path().join("called").exists());
    }

    fn guarded(host: &str, fork: bool) -> CreatePrInput {
        CreatePrInput {
            expected_head_sha: Some(SHA.to_uppercase()),
            ..input(host, fork)
        }
    }

    #[tokio::test]
    async fn pr_create_session_pins_public_and_enterprise_reads_and_writes() {
        for (name, fork) in [("github.com", false), ("enterprise.example", true)] {
            let dir = checkout(
                name,
                r#"
case "$GH_HOST" in
github.com) [ "$GH_TOKEN" = fixture ]; [ -z "${GH_ENTERPRISE_TOKEN:-}" ]; repo=org/project ;;
enterprise.example) [ "$GH_ENTERPRISE_TOKEN" = fixture ]; [ -z "${GH_TOKEN:-}" ]; repo=other/renamed ;;
*) exit 1 ;;
esac
[ -d "$GH_CONFIG_DIR" ]
case "$1 $2" in
"pr list") echo '[]'; exit 0 ;;
esac
[ "$1" = api ]
status='200 OK'
case "$*" in
*"--method POST"*)
  status='201 Created'
  cat > request
  echo post >> writes
  body=$(printf '{"number":7,"html_url":"https://%s/org/project/pull/7","base":{"ref":"main","repo":{"full_name":"org/project"}},"head":{"ref":"feat/x","repo":{"full_name":"%s"},"sha":"abcdef0123456789abcdef0123456789abcdef01"}}' "$GH_HOST" "$repo") ;;
*"branches/feat%2Fx"*) body='{"name":"feat/x","commit":{"sha":"abcdef0123456789abcdef0123456789abcdef01"}}' ;;
*"branches/gone"*) printf 'HTTP/2.0 404 Not Found\r\nContent-Type: application/json\r\n\r\n{"message":"Branch not found"}'; exit 1 ;;
*"repos/org/project"*) body='{"full_name":"org/project"}' ;;
*) exit 1 ;;
esac
printf 'HTTP/2.0 %s\r\nContent-Type: application/json\r\n\r\n%s' "$status" "$body"
"#,
            );
            let work = dir.path();
            let source = Arc::new(Switching(Mutex::new(Some(snapshot(name, "fixture")))));
            let forge = host(work, Some(source.clone()));
            let input = guarded(name, fork);
            let session = forge
                .pr_create_session(input.expected_base_repository.as_deref().unwrap())
                .await
                .unwrap();
            let driver = session.driver();
            driver.check_ready_for_base(work, "origin").await.unwrap();
            assert!(
                driver
                    .find_open_pr_for_base(work, "feat/x", "main", "origin", &input.head_remote)
                    .await
                    .unwrap()
                    .is_none()
            );
            let head = input.expected_head_repository.as_deref().unwrap();
            assert_eq!(
                driver
                    .remote_branch_sha(work, head, "feat/x")
                    .await
                    .unwrap()
                    .as_deref(),
                Some(SHA)
            );
            assert!(
                driver
                    .remote_branch_sha(work, head, "gone")
                    .await
                    .unwrap()
                    .is_none()
            );
            session.revalidate(&forge).await.unwrap();
            // A switch after the comparison cannot redirect a pinned write.
            *source.0.lock().unwrap() = Some(snapshot(name, "replacement"));
            assert_eq!(driver.create_pr(work, input).await.unwrap().number.get(), 7);
            let body: Value =
                serde_json::from_slice(&std::fs::read(work.join("request")).unwrap()).unwrap();
            assert_eq!(body["head"], if fork { "other:feat/x" } else { "feat/x" });
            assert_eq!(
                body.get("head_repo").and_then(Value::as_str),
                fork.then_some("other/renamed")
            );
            assert_eq!(body["draft"], true);
            assert_eq!(
                std::fs::read_to_string(work.join("writes")).unwrap(),
                "post\n"
            );
        }
    }

    #[tokio::test]
    async fn pr_create_missing_or_raced_sha_and_lost_post_are_unknown() {
        let dir = checkout(
            "github.com",
            r#"
cat >/dev/null
case "$(cat mode)" in
lost) echo "connection refused (HTTP 503)" >&2; exit 1 ;;
forbidden) printf 'HTTP/2.0 403 Forbidden\r\nContent-Type: application/json\r\n\r\n{"message":"private-marker"}'; exit 1 ;;
duplicate) printf 'HTTP/2.0 422 Unprocessable Entity\r\nContent-Type: application/json\r\n\r\n{"errors":[{"message":"A pull request already exists"}]}'; exit 1 ;;
missing) sha='' ;;
raced) sha=',"sha":"1111111111111111111111111111111111111111"' ;;
esac
printf 'HTTP/2.0 201 Created\r\nContent-Type: application/json\r\n\r\n{"number":7,"html_url":"https://github.com/org/project/pull/7","base":{"ref":"main","repo":{"full_name":"org/project"}},"head":{"ref":"feat/x","repo":{"full_name":"org/project"}%s}}' "$sha"
"#,
        );
        let source = Arc::new(Switching(Mutex::new(Some(snapshot(
            "github.com",
            "fixture",
        )))));
        let forge = host(dir.path(), Some(source));
        let session = forge.pr_create_session(BASE).await.unwrap();
        for (mode, message) in [
            ("missing", PR_CREATE_UNKNOWN),
            ("raced", PR_CREATE_UNKNOWN),
            ("lost", PR_CREATE_UNKNOWN),
            ("forbidden", PR_CREATE_FORBIDDEN),
            ("duplicate", PR_CREATE_DUPLICATE),
        ] {
            std::fs::write(dir.path().join("mode"), mode).unwrap();
            let error = session
                .driver()
                .create_pr(dir.path(), guarded("github.com", false))
                .await
                .unwrap_err();
            assert_eq!(error, GitActionError::ForgeFailed(message.into()));
        }
    }
}
