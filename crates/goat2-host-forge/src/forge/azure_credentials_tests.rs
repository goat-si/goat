//! Azure login resolution with a fake az and a fake connectionData probe (no network, no real
//! environment, az config or keychain).

use super::*;

const FAKE_AZ: &str = r#"#!/bin/sh
# The fake finds its own tools; the PATH it was given holds none (and never a real az).
PATH=/usr/bin:/bin:$PATH; export PATH
dir="$(dirname "$0")"
echo "$*" >> "$dir/calls.log"
if [ -n "$AZURE_DEVOPS_EXT_PAT$GH_TOKEN" ]; then echo "LEAK" >> "$dir/calls.log"; fi
echo "config=$AZURE_CONFIG_DIR" >> "$dir/calls.log"
case "$1 $2" in
  "account get-access-token")
    if [ -f "$dir/hang" ]; then echo $$ > "$dir/hang.pid"; exec sleep 600; fi
    if [ -f "$AZURE_CONFIG_DIR/token" ]; then cat "$AZURE_CONFIG_DIR/token"; exit 0; fi
    echo "ERROR: Please run 'az login' to setup account." >&2; exit 1;;
esac
exit 2
"#;

const ALICE_ID: &str = "11111111-2222-4333-8444-555555555555";
const JWT_ALICE: &str = "eyJ0eXAiOiJKV1QifQ.eyJ1cG4iOiJhbGljZSJ9.c2lnLWFsaWNl";
const JWT_BOB: &str = "eyJ0eXAiOiJKV1QifQ.eyJ1cG4iOiJib2IifQ.c2lnLWJvYg";

#[derive(Default)]
struct FakeProbe {
    calls: Mutex<Vec<(String, String)>>,
    /// Fixed answer for every call, else the identity of a known token.
    fixed: Mutex<Option<ProbeResponse>>,
}

fn identity(account: &str) -> ProbeResponse {
    let body = serde_json::json!({ "authenticatedUser": {
        "id": ALICE_ID, "descriptor": "Microsoft.IdentityModel.Claims.ClaimsIdentity;x",
        "providerDisplayName": account, "properties": { "Account": { "$type": "System.String", "$value": account } } } });
    ProbeResponse {
        status: 200,
        content_type: "application/json; charset=utf-8".into(),
        body: body.to_string().into_bytes(),
    }
}

#[async_trait]
impl IdentityProbe for FakeProbe {
    async fn get(&self, url: &str, authorization: &str) -> Result<ProbeResponse, ProbeError> {
        self.calls
            .lock()
            .unwrap()
            .push((url.to_owned(), authorization.to_owned()));
        if let Some(fixed) = self.fixed.lock().unwrap().clone() {
            return Ok(fixed);
        }
        let basic = |pat: &str| {
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(format!(":{pat}"))
            )
        };
        Ok(
            if authorization == format!("Bearer {JWT_ALICE}") || authorization == basic("pat-alice")
            {
                identity("alice@example.com")
            } else if authorization == format!("Bearer {JWT_BOB}") {
                identity("bob@example.com")
            } else {
                ProbeResponse {
                    status: 401,
                    content_type: "text/html".into(),
                    body: Vec::new(),
                }
            },
        )
    }
}

struct Fake {
    dir: tempfile::TempDir,
    probe: Arc<FakeProbe>,
}

impl Fake {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        std::fs::create_dir(dir.path().join("azure-config")).unwrap();
        let program = dir.path().join("bin").join("az");
        std::fs::write(&program, FAKE_AZ).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self {
            dir,
            probe: Arc::new(FakeProbe::default()),
        }
    }
    fn bin(&self) -> PathBuf {
        self.dir.path().join("bin")
    }
    fn config_dir(&self) -> PathBuf {
        self.dir.path().join("azure-config")
    }
    #[cfg(unix)]
    fn login(&self, token: &str) {
        std::fs::write(self.config_dir().join("token"), format!("{token}\n")).unwrap();
    }
    #[cfg(unix)]
    fn calls(&self) -> String {
        std::fs::read_to_string(self.bin().join("calls.log")).unwrap_or_default()
    }
    fn probes(&self) -> Vec<(String, String)> {
        self.probe.calls.lock().unwrap().clone()
    }
    /// An isolated environment: the fake's folder is the only PATH entry, az config is scratch.
    fn env(&self, extra: &[(&str, &str)]) -> HashMap<String, OsString> {
        let mut env = HashMap::from([
            ("PATH".to_owned(), self.bin().into_os_string()),
            ("HOME".to_owned(), self.dir.path().as_os_str().to_owned()),
            (
                "AZURE_CONFIG_DIR".to_owned(),
                self.config_dir().into_os_string(),
            ),
            (
                "GH_TOKEN".to_owned(),
                OsString::from("gh-token-never-forwarded"),
            ),
        ]);
        for (key, value) in extra {
            env.insert((*key).to_owned(), (*value).into());
        }
        env
    }
    fn credentials(&self, extra: &[(&str, &str)]) -> Arc<AzureCredentials> {
        AzureCredentials::new(AzureCredentialConfig {
            az_program: Some(self.bin().join("az")),
            env: Some(self.env(extra)),
            search_dirs: Some(Vec::new()),
            timeout: None,
            probe: Some(self.probe.clone()),
        })
    }
}

#[cfg(unix)]
fn account(snapshot: &CredentialSnapshot) -> &str {
    snapshot.identity().account().unwrap()
}

const REPO: Option<&str> = Some("org/proj/_git/repo");

#[cfg(unix)]
#[tokio::test]
async fn az_login_gives_a_snapshot_with_the_account_azure_states() {
    let fake = Fake::new();
    fake.login(JWT_ALICE);
    let snapshot = fake
        .credentials(&[])
        .resolve("Dev.Azure.com", REPO)
        .await
        .unwrap();
    assert_eq!(snapshot.identity().provider(), "azure-devops");
    assert_eq!(snapshot.identity().origin(), "https://dev.azure.com");
    assert_eq!(account(&snapshot), "alice@example.com");
    assert_eq!(snapshot.value().unwrap().expose(), JWT_ALICE);
    assert!(!format!("{snapshot:?}").contains(JWT_ALICE));
    let calls = fake.calls();
    assert!(calls.contains(&format!("account get-access-token --resource {AZURE_DEVOPS_RESOURCE} --query accessToken --output tsv")), "{calls}");
    assert!(
        calls.contains(&format!("config={}", fake.config_dir().display())),
        "{calls}"
    );
    assert!(!calls.contains("LEAK"), "az saw a token variable");
    assert!(!calls.contains(JWT_ALICE), "a token reached argv");
    assert_eq!(
        fake.probes(),
        vec![(
            "https://dev.azure.com/org/_apis/connectionData?api-version=7.1".to_owned(),
            format!("Bearer {JWT_ALICE}"),
        )]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn azure_devops_ext_pat_wins_and_goes_as_basic_auth_to_the_organization_only() {
    let fake = Fake::new();
    fake.login(JWT_BOB);
    let creds = fake.credentials(&[(PAT_VARIABLE, "pat-alice")]);
    let snapshot = creds
        .resolve("org.visualstudio.com", Some("proj/_git/repo"))
        .await
        .unwrap();
    assert_eq!(account(&snapshot), "alice@example.com");
    assert_eq!(snapshot.identity().origin(), "https://org.visualstudio.com");
    assert_eq!(fake.calls(), "", "az ran although the PAT was set");
    let (url, auth) = fake.probes().pop().unwrap();
    assert_eq!(
        url,
        "https://org.visualstudio.com/_apis/connectionData?api-version=7.1"
    );
    assert!(auth.starts_with("Basic ") && !auth.contains("pat-alice"));
}

#[tokio::test]
async fn only_azure_devops_services_hosts_with_a_named_organization_get_a_source() {
    let fake = Fake::new();
    let creds = fake.credentials(&[(PAT_VARIABLE, "pat-alice")]);
    for (host, repository) in [
        ("github.com", Some("org/proj/_git/repo")),
        ("ado.example.com", Some("coll/proj/_git/repo")),
        ("dev.azure.com.evil.example", REPO),
        ("dev.azure.com", None),
        ("dev.azure.com", Some("org/repo")),
        ("dev.azure.com", Some("../proj/_git/repo")),
        ("dev.azure.com", Some("-org/proj/_git/repo")),
        ("dev.azure.com", Some("org.evil/proj/_git/repo")),
        ("dev.azure.com", Some("a/b/c/_git/repo")),
        ("org.visualstudio.com", Some("other/proj/_git/repo")),
        ("a.b.visualstudio.com", Some("proj/_git/repo")),
        ("dev.azure.com/x", REPO),
    ] {
        assert!(
            creds.source(host, repository).is_none(),
            "{host} {repository:?}"
        );
        assert_eq!(
            creds.resolve(host, repository).await.unwrap_err(),
            AzureCredentialProblem::NotApplicable
        );
    }
    assert!(
        fake.probes().is_empty(),
        "a PAT left for a host that is not Azure DevOps Services"
    );
    assert!(creds.source("org.visualstudio.com", None).is_some());
    assert!(
        creds
            .source(
                "org.visualstudio.com",
                Some("DefaultCollection/proj/_git/repo")
            )
            .is_some()
    );
    assert!(
        creds
            .source("dev.azure.com", Some("org/_git/repo"))
            .is_some()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn no_verified_account_means_no_snapshot() {
    let fake = Fake::new();
    fake.login(JWT_ALICE);
    let creds = fake.credentials(&[]);
    let anonymous = serde_json::json!({ "authenticatedUser": { "id": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa", "descriptor": "System:PublicAccess;aaaa" } });
    let public = serde_json::json!({ "authenticatedUser": { "id": ALICE_ID, "descriptor": "System:PublicAccess;x" } });
    for (status, content_type, body) in [
        (203, "text/html", b"<html>sign in</html>".to_vec()),
        (200, "text/html", b"<html>sign in</html>".to_vec()),
        (302, "", Vec::new()),
        (401, "", Vec::new()),
        (200, "application/json", anonymous.to_string().into_bytes()),
        (200, "application/json", public.to_string().into_bytes()),
        (200, "application/json", b"{}".to_vec()),
    ] {
        *fake.probe.fixed.lock().unwrap() = Some(ProbeResponse {
            status,
            content_type: content_type.into(),
            body,
        });
        let problem = creds.resolve("dev.azure.com", REPO).await.unwrap_err();
        assert_eq!(
            problem,
            AzureCredentialProblem::Rejected {
                host: "dev.azure.com".into(),
                organization: "org".into()
            },
            "{status} {content_type}"
        );
        assert!(!problem.message().contains(JWT_ALICE));
        assert!(
            creds
                .source("dev.azure.com", REPO)
                .unwrap()
                .snapshot()
                .await
                .is_err()
        );
    }
    *fake.probe.fixed.lock().unwrap() = Some(ProbeResponse {
        status: 500,
        content_type: String::new(),
        body: Vec::new(),
    });
    assert_eq!(
        creds.resolve("dev.azure.com", REPO).await.unwrap_err(),
        AzureCredentialProblem::Unreachable {
            host: "dev.azure.com".into()
        }
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_preview_only_server_is_asked_again_as_preview_once() {
    let fake = Fake::new();
    fake.login(JWT_ALICE);
    *fake.probe.fixed.lock().unwrap() = Some(ProbeResponse {
        status: 400,
        content_type: "application/json".into(),
        body: br#"{"typeKey":"VssInvalidPreviewVersionException"}"#.to_vec(),
    });
    assert!(
        fake.credentials(&[])
            .resolve("dev.azure.com", REPO)
            .await
            .is_err()
    );
    let urls: Vec<String> = fake.probes().into_iter().map(|(url, _)| url).collect();
    assert_eq!(
        urls,
        vec![
            "https://dev.azure.com/org/_apis/connectionData?api-version=7.1".to_owned(),
            "https://dev.azure.com/org/_apis/connectionData?api-version=7.1-preview".to_owned(),
        ]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn az_missing_or_signed_out_is_reported_with_what_to_run() {
    let fake = Fake::new();
    let creds = fake.credentials(&[]);
    let problem = creds.resolve("dev.azure.com", REPO).await.unwrap_err();
    assert_eq!(
        problem,
        AzureCredentialProblem::NotSignedIn {
            host: "dev.azure.com".into()
        }
    );
    assert!(problem.message().contains("az login"));
    let missing = AzureCredentials::new(AzureCredentialConfig {
        az_program: None,
        env: Some(HashMap::from([(
            "PATH".to_owned(),
            fake.dir.path().join("nothing-here").into_os_string(),
        )])),
        search_dirs: Some(Vec::new()),
        timeout: None,
        probe: Some(fake.probe.clone()),
    });
    let problem = missing.resolve("dev.azure.com", REPO).await.unwrap_err();
    assert_eq!(
        problem,
        AzureCredentialProblem::AzMissing {
            host: "dev.azure.com".into()
        }
    );
    assert!(problem.message().contains(PAT_VARIABLE));
    assert!(fake.probes().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn az_is_found_on_the_given_path_only() {
    let fake = Fake::new();
    fake.login(JWT_ALICE);
    let creds = AzureCredentials::new(AzureCredentialConfig {
        az_program: None,
        env: Some(fake.env(&[])),
        search_dirs: Some(Vec::new()),
        timeout: None,
        probe: Some(fake.probe.clone()),
    });
    assert_eq!(
        account(&creds.resolve("dev.azure.com", REPO).await.unwrap()),
        "alice@example.com"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn every_snapshot_reads_the_login_again() {
    let fake = Fake::new();
    fake.login(JWT_ALICE);
    let creds = fake.credentials(&[]);
    let source = creds.source("dev.azure.com", REPO).unwrap();
    assert_eq!(
        account(&source.snapshot().await.unwrap()),
        "alice@example.com"
    );
    assert_eq!(
        account(&source.snapshot().await.unwrap()),
        "alice@example.com"
    );
    // The account of a known token comes from memory, the token itself from az every time.
    assert_eq!(fake.calls().matches("get-access-token").count(), 2);
    assert_eq!(fake.probes().len(), 1);
    fake.login(JWT_BOB);
    assert_eq!(
        account(&source.snapshot().await.unwrap()),
        "bob@example.com"
    );
    std::fs::remove_file(fake.config_dir().join("token")).unwrap();
    assert!(
        source.snapshot().await.is_err(),
        "az logout must end the snapshots"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_cancelled_read_kills_its_az_child() {
    let fake = Fake::new();
    fake.login(JWT_ALICE);
    std::fs::write(fake.bin().join("hang"), "").unwrap();
    let creds = fake.credentials(&[]);
    let task = tokio::spawn({
        let creds = creds.clone();
        async move { creds.resolve("dev.azure.com", REPO).await }
    });
    // Wait (bounded) until the fake az proves it started before cancelling the read.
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
    let pid = pid.expect("fake az started");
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
    assert!(gone, "the cancelled read left its az child running");
    assert!(fake.probes().is_empty());
}

#[test]
fn the_windows_launcher_resolves_to_its_bundled_interpreter_only() {
    let dir = tempfile::tempdir().unwrap();
    let install = dir.path().join("CLI2");
    std::fs::create_dir_all(install.join("wbin")).unwrap();
    std::fs::write(install.join("wbin").join("az.cmd"), "").unwrap();
    std::fs::write(install.join("python.exe"), "").unwrap();
    assert_eq!(
        windows_interpreter(&install.join("wbin").join("az.cmd")),
        None,
        "no azure.cli package beside it"
    );
    std::fs::create_dir_all(
        install
            .join("Lib")
            .join("site-packages")
            .join("azure")
            .join("cli"),
    )
    .unwrap();
    assert_eq!(
        windows_interpreter(&install.join("wbin").join("az.cmd")),
        Some(install.join("python.exe"))
    );
    std::fs::create_dir_all(install.join("other")).unwrap();
    std::fs::write(install.join("other").join("az.cmd"), "").unwrap();
    assert_eq!(
        windows_interpreter(&install.join("other").join("az.cmd")),
        None
    );
    assert_eq!(windows_interpreter(&install.join("wbin").join("az")), None);
}

// R-FP-8a python-isolated-mode-ignores-utf8-env: `-I` makes Python ignore PYTHONUTF8 / PYTHONIOENCODING, so UTF-8
// mode is asked for with `-X utf8`, an interpreter option placed before `-m` (after it, it would be az's argument).
#[test]
fn the_windows_interpreter_runs_az_isolated_in_utf8_mode() {
    let module = WINDOWS_AZ_ARGS
        .iter()
        .position(|arg| arg.ends_with('m') && arg.starts_with('-') && arg.contains('I'))
        .expect("isolated module launch");
    assert_eq!(&WINDOWS_AZ_ARGS[module..], ["-IBm", "azure.cli"]);
    assert!(
        WINDOWS_AZ_ARGS[..module]
            .windows(2)
            .any(|pair| pair == ["-X", "utf8"]),
        "{WINDOWS_AZ_ARGS:?} runs Python isolated without UTF-8 mode"
    );
}

#[test]
fn connection_data_accounts_and_debug_carry_no_values() {
    let value = |v: serde_json::Value| account_of(&v);
    assert_eq!(
        value(serde_json::json!({ "authenticatedUser": { "id": ALICE_ID } })),
        Some(ALICE_ID.to_owned())
    );
    assert_eq!(
        value(
            serde_json::json!({ "authenticatedUser": { "id": ALICE_ID, "providerDisplayName": "Alice" } })
        ),
        Some("Alice".to_owned())
    );
    assert_eq!(
        value(serde_json::json!({ "authenticatedUser": { "id": "nope" } })),
        None
    );
    let config = AzureCredentialConfig {
        env: Some(HashMap::from([(
            PAT_VARIABLE.to_owned(),
            OsString::from("pat-secret-value"),
        )])),
        ..Default::default()
    };
    let debug = format!("{config:?}");
    assert!(
        debug.contains(PAT_VARIABLE) && !debug.contains("pat-secret-value"),
        "{debug}"
    );
}

#[tokio::test]
async fn an_unbuildable_identity_client_means_no_snapshot() {
    let fake = Fake::new();
    let creds = AzureCredentials::new(AzureCredentialConfig {
        probe: Some(Arc::new(NoProbe)),
        ..AzureCredentialConfig {
            env: Some(fake.env(&[(PAT_VARIABLE, "pat-alice")])),
            search_dirs: Some(Vec::new()),
            ..Default::default()
        }
    });
    assert_eq!(
        creds.resolve("dev.azure.com", REPO).await.unwrap_err(),
        AzureCredentialProblem::Unreachable {
            host: "dev.azure.com".into()
        }
    );
}
