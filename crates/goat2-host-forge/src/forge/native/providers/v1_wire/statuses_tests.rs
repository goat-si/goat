//! The provider list against the helper's own answers (`tests/fixtures/forge-contract/v1-wire/provider-statuses.json`,
//! recorded with no CLI on PATH and with fake `gh`, `glab` and `origin` binaries).

use super::*;

struct Fake {
    installed: bool,
}

#[async_trait]
impl Prober for Fake {
    async fn run(
        &self,
        program: &Path,
        _args: &[&str],
        _cwd: &Path,
        _env: &[(&str, &str)],
        _max: usize,
    ) -> ProbeOutput {
        if !self.installed {
            return ProbeOutput::default();
        }
        let name = program
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let stdout = match name {
            "gh" => "gh version 2.42.1\n",
            "glab" => "glab version 1.42.0\n",
            _ => "origin 1.2.3\n",
        };
        ProbeOutput {
            success: true,
            stdout: stdout.to_owned(),
        }
    }
    fn resolve(&self, command: &str) -> Option<PathBuf> {
        self.installed
            .then(|| PathBuf::from(format!("/fake/{command}")))
    }
}

fn recorded(case: &str) -> Vec<Value> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/forge-contract/v1-wire/provider-statuses.json");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    all[case].as_array().unwrap().clone()
}

#[tokio::test]
async fn the_list_matches_the_helper_with_and_without_the_clis() {
    for (case, installed) in [("missing", false), ("installed", true)] {
        let expected = recorded(case);
        for (kind, slot) in [
            (NativeProvider::AzureDevops, 6),
            (NativeProvider::Bitbucket, 5),
        ] {
            let own = json!({"own": kind.slug()});
            let list = list_with(&Fake { installed }, kind, own.clone(), Some("/"))
                .await
                .unwrap();
            let list = list.as_array().unwrap();
            assert_eq!(list.len(), 7);
            assert_eq!(list[slot], own);
            for (index, (native, helper)) in list.iter().zip(&expected).enumerate() {
                if index != slot {
                    assert_eq!(native, &native_view(helper), "{case} {}", helper["kind"]);
                }
            }
        }
    }
}

#[tokio::test]
async fn a_missing_program_is_a_failed_probe() {
    let probe = SystemProber
        .run(
            Path::new("goat2-no-such-program-for-tests"),
            &["--version"],
            Path::new("/"),
            &[],
            64,
        )
        .await;
    assert_eq!(probe, ProbeOutput::default());
}

// Review P2: on Windows glab installs as glab.exe; the provider list must find it there.
#[test]
fn resolve_finds_the_windows_exe_and_the_plain_name() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("glab.exe");
    std::fs::write(&exe, b"fake").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = dir.path().as_os_str();
    assert_eq!(
        resolve_in(path, "glab", true),
        Some(std::fs::canonicalize(&exe).unwrap())
    );
    assert_eq!(resolve_in(path, "glab", false), None);
    let plain = dir.path().join("gh");
    std::fs::write(&plain, b"fake").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        resolve_in(path, "gh", false),
        Some(std::fs::canonicalize(&plain).unwrap())
    );
    assert_eq!(resolve_in(path, "no-such-cli", true), None);
}

// Review P2: native GitLab reads need no glab redirect proof, so no provider's list repeats the
// helper's "unavailable until redirect safety is verified" detail.
#[tokio::test]
async fn the_gitlab_entry_carries_no_redirect_safety_detail() {
    for installed in [false, true] {
        let list = list_with(
            &Fake { installed },
            NativeProvider::Github,
            json!({"own": "github"}),
            Some("/"),
        )
        .await
        .unwrap();
        let gitlab = &list.as_array().unwrap()[2];
        assert_eq!(gitlab["kind"], "gitlab");
        assert_eq!(gitlab["detail"], Value::Null, "{installed}");
    }
}
