//! The fields `goat2 service` reports for a service the host binary manages (#5517).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{ServicePlatform, default_unit_dir, resolve_label_and_filename};

/// The native service unit of `abs_dir` on this OS: its platform, label and unit file.
pub(super) fn native_unit(abs_dir: &Path) -> Option<(ServicePlatform, String, PathBuf)> {
    let platform = ServicePlatform::detect_default()?;
    let (label, filename) = resolve_label_and_filename(abs_dir, platform, None).ok()?;
    let dir = default_unit_dir(platform).ok()?;
    Some((platform, label, dir.join(filename)))
}

/// `goat2-host service` reports its manager (`manager`), unit (`name`), the service's state
/// (`running`) and the host's own status (`server`); `goat2 service` reports and prints the platform,
/// label, unit file and host state (#5517: every field printed "-" and a running host read
/// "stopped"). Fields the host's report already has are kept; an uninstall also says whether the
/// unit file was there and is gone.
pub(super) fn with_unit_fields(
    mut payload: Value,
    verb: &str,
    unit: Option<(ServicePlatform, String, PathBuf)>,
    unit_existed: Option<bool>,
) -> Value {
    let Some(obj) = payload.as_object_mut() else {
        return payload;
    };
    obj.entry("action").or_insert_with(|| json!(verb));
    if let Some((platform, label, path)) = unit {
        let reported = obj
            .get("manager")
            .and_then(Value::as_str)
            .map(str::to_owned);
        obj.entry("platform")
            .or_insert_with(|| json!(reported.unwrap_or_else(|| platform.as_str().to_owned())));
        let named = obj.get("name").and_then(Value::as_str).map(|n| {
            n.trim_end_matches(".service")
                .trim_end_matches(".plist")
                .to_owned()
        });
        obj.entry("label")
            .or_insert_with(|| json!(named.unwrap_or(label)));
        obj.entry("unitPath")
            .or_insert_with(|| json!(path.to_string_lossy()));
        if verb == "uninstall"
            && let Some(existed) = unit_existed
        {
            obj.entry("existed").or_insert_with(|| json!(existed));
            obj.entry("removed")
                .or_insert_with(|| json!(existed && !path.exists()));
        }
    }
    let server = obj.get("server").cloned();
    if let Some(server) = server.as_ref().filter(|s| s.is_object()) {
        obj.entry("hostRunning")
            .or_insert_with(|| json!(server["running"].as_bool().unwrap_or(false)));
        obj.entry("hostPid")
            .or_insert_with(|| server["pid"].clone());
        obj.entry("hostVersion")
            .or_insert_with(|| server["version"].clone());
    }
    payload
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;

    use super::super::tests::write_executable_script;
    use super::super::{CliCommand, CliOutcome, dispatch_via_host_binary_exe};
    use super::native_unit;

    /// #5517: `goat2-host service status` and `install` report `manager`, `name`, `running` and `server`; the
    /// person read "Service - (-): installed, host stopped (-)" and "Installed - service at -." while the
    /// service-owned host ran. The output names the platform, label and unit file, and the host's real state.
    #[tokio::test]
    async fn native_service_output_names_the_unit_and_the_running_host() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let fake_host = dir.path().join("goat2-host");
        let report = r#"{"installed":true,"running":true,"state":"running","manager":"launchd","registeredExe":"/x/current/si.goat.goat2.host.t1/goat2-host","name":"si.goat.goat2.host.t1","mainPid":4242,"enabled":true,"problems":[],"server":{"running":true,"pid":4242,"owner":"service","version":"goat2-v0.1.0-nightly.20261212.2"}}"#;
        write_executable_script(
            &fake_host,
            &format!("#!/bin/sh\nprintf '%s\\n' '{report}'\n"),
        );
        let abs_data = std::path::absolute(&data_dir).unwrap();
        let (_, _, unit_path) = native_unit(&abs_data).expect("a native service platform");
        let unit_path = unit_path.display().to_string();

        let status = dispatch_via_host_binary_exe(&fake_host, "status", &abs_data).await;
        let CliOutcome::Applied(value) = &status else {
            panic!("expected Applied, got {status:?}");
        };
        assert_eq!(value["hostRunning"], true, "{value}");
        assert_eq!(value["hostPid"], 4242, "{value}");
        let printed = crate::cli::output::format_outcome(
            &status,
            Some(&CliCommand::ServiceStatus {
                platform: None,
                label: None,
            }),
            false,
        );
        assert_eq!(
            printed.stdout.trim(),
            format!(
                "Service si.goat.goat2.host.t1 (launchd): installed, host running ({unit_path})"
            )
        );

        let install = dispatch_via_host_binary_exe(&fake_host, "install", &abs_data).await;
        let printed = crate::cli::output::format_outcome(
            &install,
            Some(&CliCommand::ServiceInstall {
                dry_run: false,
                platform: None,
                host_bin: Some(fake_host.clone()),
                label: None,
            }),
            false,
        );
        assert_eq!(
            printed.stdout.trim(),
            format!("Installed launchd service at {unit_path}.")
        );
    }
}
