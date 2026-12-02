//! Local `goat2 update` CLI subcommands (`check`, `apply`).
//!
//! Inspects installed/staged versions under `<prefix>/versions` and delegates verified staging
//! and application to `crate::update`.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::CliOutcome;
use super::args::CliCommand;

/// Executes a `goat2 update` subcommand locally without requiring a running host WebSocket.
pub async fn execute(data_dir: &Path, command: &CliCommand) -> CliOutcome {
    match command {
        CliCommand::UpdateCheck {
            version,
            base_url,
            prefix,
        } => execute_check(version.as_deref(), base_url.as_deref(), prefix.as_deref()),
        CliCommand::UpdateApply {
            archive,
            sha256,
            base_url,
            version,
            prefix,
            stage_only,
            yes,
        } => {
            execute_apply(
                data_dir,
                archive.as_deref(),
                sha256.as_deref(),
                base_url.as_deref(),
                version.as_deref(),
                prefix.as_deref(),
                *stage_only,
                *yes,
            )
            .await
        }
        _ => CliOutcome::error("invalid_command", "not an update command"),
    }
}

fn default_prefix() -> Result<PathBuf, CliOutcome> {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|p| p.join("goat2-host"))
            .ok_or_else(|| {
                CliOutcome::error("missing_prefix", "no LOCALAPPDATA for the default prefix")
            })
    }
    #[cfg(not(windows))]
    {
        crate::config::home_dir()
            .map(|h| h.join(".local/share/goat2-host"))
            .ok_or_else(|| CliOutcome::error("missing_prefix", "no HOME for the default prefix"))
    }
}

fn resolve_prefix(explicit: Option<&Path>) -> Result<PathBuf, CliOutcome> {
    let raw = match explicit {
        Some(p) => p.to_path_buf(),
        None => default_prefix()?,
    };
    std::path::absolute(&raw)
        .map_err(|err| CliOutcome::error("invalid_prefix", format!("invalid --prefix: {err}")))
}

fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version != "."
        && version != ".."
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

fn validate_base_url(raw: &str) -> Result<String, CliOutcome> {
    let url = url::Url::parse(raw)
        .map_err(|_| CliOutcome::error("invalid_base_url", "invalid release base URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(CliOutcome::error(
            "invalid_base_url",
            "release base URL must be http/https without credentials, query, or fragment",
        ));
    }
    Ok(url.to_string())
}

fn list_staged_versions(prefix: &Path) -> Vec<String> {
    let versions_dir = prefix.join("versions");
    let Ok(entries) = fs::read_dir(&versions_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str.starts_with('.') || !valid_version(name_str) {
            continue;
        }
        let path = entry.path();
        let binary_name = if cfg!(windows) {
            "goat2-host.exe"
        } else {
            "goat2-host"
        };
        if path.is_dir() && path.join(binary_name).is_file() {
            found.push(name_str.to_owned());
        }
    }
    found.sort();
    found
}

fn execute_check(
    requested_version: Option<&str>,
    base_url: Option<&str>,
    prefix_arg: Option<&Path>,
) -> CliOutcome {
    let prefix = match resolve_prefix(prefix_arg) {
        Ok(p) => p,
        Err(err) => return err,
    };

    if let Some(ver) = requested_version
        && !valid_version(ver)
    {
        return CliOutcome::error("invalid_version", format!("invalid version: {ver}"));
    }

    let resolved_base = base_url.map(str::to_owned).or_else(|| {
        std::env::var("GOAT2_RELEASE_BASE_URL")
            .ok()
            .filter(|s| !s.is_empty())
    });
    let validated_base = match resolved_base {
        Some(ref raw) => match validate_base_url(raw) {
            Ok(url) => Some(url),
            Err(err) => return err,
        },
        None => None,
    };

    let current_version = crate::server::version();
    let staged_versions = list_staged_versions(&prefix);
    let requested_staged = requested_version.map(|v| staged_versions.iter().any(|s| s == v));

    CliOutcome::Applied(json!({
        "action": "check",
        "currentVersion": current_version,
        "packageVersion": env!("CARGO_PKG_VERSION"),
        "prefix": prefix.to_string_lossy(),
        "versionsDir": prefix.join("versions").to_string_lossy(),
        "stagedVersions": staged_versions,
        "requestedVersion": requested_version,
        "requestedStaged": requested_staged,
        "baseUrl": validated_base,
    }))
}

#[allow(clippy::too_many_arguments)]
async fn execute_apply(
    data_dir: &Path,
    archive: Option<&Path>,
    sha256: Option<&str>,
    base_url: Option<&str>,
    version: Option<&str>,
    prefix_arg: Option<&Path>,
    stage_only: bool,
    yes: bool,
) -> CliOutcome {
    if stage_only && yes {
        return CliOutcome::error(
            "invalid_arguments",
            "cannot combine --stage-only with --yes",
        );
    }
    if archive.is_some() && base_url.is_some() {
        return CliOutcome::error(
            "invalid_arguments",
            "choose either --archive or --base-url, not both",
        );
    }

    let resolved_base = if archive.is_some() {
        None
    } else {
        base_url.map(str::to_owned).or_else(|| {
            std::env::var("GOAT2_RELEASE_BASE_URL")
                .ok()
                .filter(|s| !s.is_empty())
        })
    };

    if archive.is_none() && resolved_base.is_none() {
        return CliOutcome::error(
            "missing_update_source",
            "provide --archive <path> or --base-url <url> (or set GOAT2_RELEASE_BASE_URL)",
        );
    }

    let validated_base = match resolved_base {
        Some(ref raw) => match validate_base_url(raw) {
            Ok(url) => Some(url),
            Err(err) => return err,
        },
        None => None,
    };

    let target_version = version.unwrap_or("latest").to_owned();
    if !valid_version(&target_version) {
        return CliOutcome::error(
            "invalid_version",
            format!("invalid version: {target_version}"),
        );
    }

    if let Some(hex) = sha256
        && (hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return CliOutcome::error("invalid_sha256", "--sha256 must be 64 hex characters");
    }

    let prefix = match resolve_prefix(prefix_arg) {
        Ok(p) => p,
        Err(err) => return err,
    };
    let abs_data_dir = match std::path::absolute(data_dir) {
        Ok(d) => d,
        Err(err) => {
            return CliOutcome::error("invalid_data_dir", format!("invalid data directory: {err}"));
        }
    };

    // Applying a live update (switching launchers / restarting running services) requires explicit
    // approval via `--yes` (or `--stage-only` for non-disruptive staging).
    if !stage_only && !yes {
        return CliOutcome::NeedsApproval {
            handoff_id: None,
            message: "Applying an update switches launchers and may restart a running goat2-host service. Re-run with --yes to apply, or --stage-only to verify and stage without switching.".into(),
            details: Some(json!({
                "action": "apply",
                "prefix": prefix.to_string_lossy(),
                "version": target_version,
                "archive": archive.map(|p| p.to_string_lossy().into_owned()),
                "baseUrl": validated_base,
            })),
        };
    }

    let opts = crate::update::Options {
        archive: archive.map(Path::to_path_buf),
        sha256: sha256.map(str::to_owned),
        // Signed-release verification (tip): the trusted key resolves from GOAT2_RELEASE_PUBLIC_KEY[_PATH]
        // and the update fails closed without it.
        signature: None,
        public_key: None,
        base_url: validated_base,
        version: target_version,
        prefix: prefix.clone(),
        data_dir: abs_data_dir,
        yes,
        stage_only,
    };

    // Run `crate::update` on a clean OS thread outside the Tokio runtime context because
    // `ProcessRunner` builds its own current-thread runtime for `tar`/`curl`.
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let res = if opts.stage_only {
            crate::update::stage_and_publish(&opts).map(|staged| {
                json!({
                    "action": "apply",
                    "stageOnly": true,
                    "version": staged.version,
                    "target": staged.target.to_string_lossy(),
                    "message": format!(
                        "Staged {} at {}; launchers and service unchanged.",
                        staged.version,
                        staged.target.display()
                    ),
                })
            })
        } else {
            crate::update::run(&opts).map(|message| {
                json!({
                    "action": "apply",
                    "stageOnly": false,
                    "prefix": opts.prefix.to_string_lossy(),
                    "message": message,
                })
            })
        };
        let _ = tx.send(res);
    });

    match rx.await {
        Ok(Ok(payload)) => CliOutcome::Applied(payload),
        Ok(Err(err)) => CliOutcome::error("update_failed", err),
        Err(_) => CliOutcome::error("update_failed", "update worker terminated unexpectedly"),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn make_test_archive(dir: &Path, version: &str) -> (PathBuf, String) {
        let source = dir.join("archive-src");
        fs::create_dir_all(&source).unwrap();
        let script = format!("#!/bin/sh\necho '{{\"version\":\"{version}\"}}'\n");
        fs::write(source.join("goat2-host"), script).unwrap();

        let archive = dir.join(format!("goat2-host-{version}.tar.gz"));
        let status = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .arg("goat2-host")
            .status()
            .unwrap();
        assert!(status.success());

        let bytes = fs::read(&archive).unwrap();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        (archive, sha)
    }

    #[tokio::test]
    async fn update_apply_requires_approval_without_yes_and_stages_with_stage_only() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let prefix = dir.path().join("prefix");
        fs::create_dir_all(&data_dir).unwrap();
        let (archive, sha) = make_test_archive(dir.path(), "2.4.0");

        // 1. Apply without --yes or --stage-only returns NeedsApproval (exit code 2).
        let needs_cmd = CliCommand::UpdateApply {
            archive: Some(archive.clone()),
            sha256: Some(sha.clone()),
            base_url: None,
            version: None,
            prefix: Some(prefix.clone()),
            stage_only: false,
            yes: false,
        };
        let outcome = execute(&data_dir, &needs_cmd).await;
        assert!(matches!(outcome, CliOutcome::NeedsApproval { .. }));
        assert_eq!(outcome.exit_code(), super::super::EXIT_NEEDS_APPROVAL);

        // 2. Apply with --stage-only verifies SHA-256 and stages under <prefix>/versions/2.4.0.
        let stage_cmd = CliCommand::UpdateApply {
            archive: Some(archive.clone()),
            sha256: Some(sha),
            base_url: None,
            version: None,
            prefix: Some(prefix.clone()),
            stage_only: true,
            yes: false,
        };
        let CliOutcome::Applied(staged) = execute(&data_dir, &stage_cmd).await else {
            panic!("expected staged update to succeed");
        };
        assert_eq!(staged["version"], "2.4.0");
        assert_eq!(staged["stageOnly"], true);
        assert!(prefix.join("versions/2.4.0/goat2-host").is_file());

        // 3. `update check` sees the newly staged version under <prefix>/versions.
        let check_cmd = CliCommand::UpdateCheck {
            version: Some("2.4.0".into()),
            base_url: None,
            prefix: Some(prefix.clone()),
        };
        let CliOutcome::Applied(checked) = execute(&data_dir, &check_cmd).await else {
            panic!("expected update check to succeed");
        };
        assert_eq!(checked["requestedStaged"], true);
        let staged_list = checked["stagedVersions"].as_array().unwrap();
        assert_eq!(staged_list.len(), 1);
        assert_eq!(staged_list[0], "2.4.0");

        // 4. Bad checksum fails cleanly with update_failed.
        let bad_cmd = CliCommand::UpdateApply {
            archive: Some(archive),
            sha256: Some("0".repeat(64)),
            base_url: None,
            version: None,
            prefix: Some(dir.path().join("bad-prefix")),
            stage_only: true,
            yes: false,
        };
        let bad_out = execute(&data_dir, &bad_cmd).await;
        assert!(matches!(
            bad_out,
            CliOutcome::Error { ref code, ref message }
                if code == "update_failed" && message.contains("checksum mismatch")
        ));
    }
}
