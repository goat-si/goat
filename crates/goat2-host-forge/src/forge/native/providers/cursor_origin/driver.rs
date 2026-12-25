//! Cursor Origin helper admission, link validation, and CLI status.

use crate::forge::fenced_starts;
use std::{process::Stdio, time::Duration};

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use url::Url;

use super::super::v1_bridge::{Failure, FailureReason};
use crate::forge::{ForgeError, credentials::CredentialIdentity};
use crate::secrets::SecretValue;

/// `apps/forge-helper/src/host/settings.ts:29`: normalize a destination to its URL host.
fn normalized_destination(value: &str) -> Option<String> {
    let input = if value.contains("://") {
        value.to_owned()
    } else {
        format!("https://{value}")
    };
    let url = Url::parse(&input).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// `apps/forge-helper/src/drivers/cursor-origin.ts:13`: validate the credential and host.
pub(super) fn admit(
    identity: &CredentialIdentity,
    token: &SecretValue,
    host: &str,
) -> Result<String, ForgeError> {
    if identity.provider() != "cursor-origin"
        || token.expose().trim().is_empty()
        || !identity.origin().starts_with("https://")
        || normalized_destination(host).as_deref() != Some("origin.cursor.com")
        || normalized_destination(identity.origin()).as_deref() != Some("origin.cursor.com")
    {
        return Err(ForgeError::Unavailable);
    }
    Ok(host.to_owned())
}

fn decode_segment(segment: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let raw = segment.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            let pair = std::str::from_utf8(raw.get(i + 1..i + 3)?).ok()?;
            bytes.push(u8::from_str_radix(pair, 16).ok()?);
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).ok()
}

/// `apps/forge-helper/src/drivers/cursor-origin.ts:19`: reject links to a different pull request.
pub(super) fn check_link(repository: &str, number: u32, value: &str) -> Result<(), ForgeError> {
    let valid = (|| {
        let url = Url::parse(value).ok()?;
        if url.origin().ascii_serialization() != "https://cursor.com"
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        let parts: Vec<_> = url
            .path_segments()?
            .filter(|part| !part.is_empty())
            .map(decode_segment)
            .collect::<Option<Vec<_>>>()?;
        let repo: Vec<_> = repository.split('/').collect();
        (repo.len() == 2
            && parts.len() == 5
            && parts[0] == "codebase"
            && parts[1] == repo[0]
            && parts[2] == repo[1]
            && parts[3] == "pull"
            && parts[4] == number.to_string())
        .then_some(())
    })();
    valid.ok_or(ForgeError::Transport)
}

/// `apps/forge-helper/src/drivers/cursor-origin.ts:29`: fixed, secret-free failure mapping.
pub(super) fn forge_error(failure: Failure) -> ForgeError {
    match failure.reason {
        FailureReason::NotFound => ForgeError::NotFound,
        FailureReason::MissingTool | FailureReason::Unauthenticated | FailureReason::Forbidden => {
            ForgeError::Unavailable
        }
        FailureReason::RateLimited => ForgeError::RateLimited {
            retry_at: failure.retry_at,
        },
        _ => ForgeError::Transport,
    }
}

/// `apps/forge-helper/src/drivers/cursor-origin.ts:55`: bounded version probe.
pub(super) async fn status(program: &str, cwd: &str) -> Value {
    let configure = |command: &mut std::process::Command| {
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(command);
        command
            .arg("--version")
            .current_dir(cwd)
            .env("NO_COLOR", "1");
        goat2_engine_api::process::scrub_host_runtime_env(command);
    };
    let plain = |command: &mut tokio::process::Command| {
        command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            .map(|child| (child, goat2_engine_api::spawn_guard::ProcessTree::default()))
    };
    let (program, folder) = (std::path::Path::new(program), std::path::Path::new(cwd));
    let installed = if let Ok(started) =
        fenced_starts::start(program, folder, &[], false, configure, plain).await
    {
        let mut child = started.child;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let probe = async {
            let (Some(stdout), Some(stderr)) = (stdout, stderr) else {
                return false;
            };
            async fn read_limited(
                stream: impl tokio::io::AsyncRead + Unpin,
            ) -> std::io::Result<usize> {
                let mut buffer = Vec::new();
                stream
                    .take(4097)
                    .read_to_end(&mut buffer)
                    .await
                    .map(|_| buffer.len())
            }
            let (out, err) = tokio::join!(read_limited(stdout), read_limited(stderr));
            let Ok(exit) = child.wait().await else {
                return false;
            };
            exit.success() && matches!((out, err), (Ok(out), Ok(err)) if out + err <= 4096)
        };
        match tokio::time::timeout(Duration::from_secs(5), probe).await {
            Ok(result) => result,
            Err(_) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                false
            }
        }
    } else {
        false
    };
    json!({"kind":"cursor-origin","label":"Cursor Origin","executable":"origin",
        "status": if installed {"available"} else {"missing"}, "version":null,
        "installHint":"Install the Origin CLI.","detail":null,
        "auth":{"status":"unknown","account":null,"host":"origin.cursor.com","detail":null}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_normalization_and_link_validation() {
        assert_eq!(
            normalized_destination("HTTPS://ORIGIN.CURSOR.COM:443/"),
            Some("origin.cursor.com".into())
        );
        for value in [
            "https://origin.cursor.com/path",
            "https://user@origin.cursor.com",
            "https://origin.cursor.com:444",
        ] {
            assert_ne!(
                normalized_destination(value).as_deref(),
                Some("origin.cursor.com")
            );
        }
        assert!(check_link("a/b", 17, "https://cursor.com/codebase/a/b/pull/17?view=1").is_ok());
        for url in [
            "https://evil.com/codebase/a/b/pull/17",
            "https://cursor.com/codebase/a/b/pull/18",
            "https://user@cursor.com/codebase/a/b/pull/17",
            "https://cursor.com/codebase/a/b/pull/%ff",
        ] {
            assert_eq!(check_link("a/b", 17, url), Err(ForgeError::Transport));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn fake_cli_present_missing_and_failing_status() {
        use std::os::unix::fs::PermissionsExt;
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        // A short-lived test fixture, never a build output or live GOAT data home.
        let path = std::env::temp_dir().join(format!("goat-origin-status-{}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let scratch = Scratch(path);
        let executable = scratch.0.join("origin-fake");
        let set_program = |script: &str| {
            std::fs::write(&executable, script).unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        };
        let path = executable.to_str().unwrap();
        let cwd = scratch.0.to_str().unwrap();
        assert_eq!(
            status(&format!("{path}-missing"), cwd).await["status"],
            "missing"
        );
        set_program("#!/bin/sh\n[ \"$1\" = --version ] && [ \"$NO_COLOR\" = 1 ]\n");
        // Executing a script just written can fail with ETXTBSY while another test thread forks
        // (it briefly holds the write handle): wait, bounded, for the fake to prove it runs.
        let mut available = false;
        for _ in 0..50 {
            if status(path, cwd).await["status"] == "available" {
                available = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(available, "the fake origin CLI never answered --version");
        set_program("#!/bin/sh\nexit 1\n");
        assert_eq!(status(path, cwd).await["status"], "missing");
    }

    #[test]
    fn admit_requires_matching_provider_host_and_nonblank_token() {
        use crate::forge::credentials::{CredentialMetadata, CredentialSnapshot};
        let identity = |provider: &str, origin: &str| {
            CredentialSnapshot::external(
                CredentialMetadata {
                    provider: provider.into(),
                    origin: origin.into(),
                    account: Some("user".into()),
                    secret_kind: None,
                },
                SecretValue::new("test-token"),
            )
            .unwrap()
        };
        let good = identity("cursor-origin", "https://origin.cursor.com");
        let token = SecretValue::new("test-token");
        assert!(admit(good.identity(), &token, "ORIGIN.CURSOR.COM:443").is_ok());
        assert_eq!(
            admit(good.identity(), &SecretValue::new(" "), "origin.cursor.com"),
            Err(ForgeError::Unavailable)
        );
        assert_eq!(
            admit(good.identity(), &token, "evil.example"),
            Err(ForgeError::Unavailable)
        );
        assert_eq!(
            admit(
                identity("forgejo", "https://origin.cursor.com").identity(),
                &token,
                "origin.cursor.com"
            ),
            Err(ForgeError::Unavailable)
        );
        assert_eq!(
            admit(
                identity("cursor-origin", "http://origin.cursor.com").identity(),
                &token,
                "origin.cursor.com"
            ),
            Err(ForgeError::Unavailable)
        );
    }
    #[test]
    fn safe_maps_provider_failures_without_details() {
        for (reason, expected) in [
            (FailureReason::NotFound, ForgeError::NotFound),
            (FailureReason::Unauthenticated, ForgeError::Unavailable),
            (FailureReason::Forbidden, ForgeError::Unavailable),
            (FailureReason::MissingTool, ForgeError::Unavailable),
            (FailureReason::Failed, ForgeError::Transport),
        ] {
            assert_eq!(forge_error(Failure::new(reason)), expected);
        }
        assert_eq!(
            forge_error(Failure {
                reason: FailureReason::RateLimited,
                retry_at: Some(1234)
            }),
            ForgeError::RateLimited {
                retry_at: Some(1234)
            }
        );
    }
}
