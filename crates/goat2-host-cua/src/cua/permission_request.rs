//! Person-requested macOS permission prompts from the computer use helper itself.
//!
//! Settings asks for this when the person clicks Allow. The host starts the resolved helper and
//! sends its `permissions` request with `prompt: true`; the helper then calls
//! `AXIsProcessTrustedWithOptions` (prompt on) and `CGRequestScreenCaptureAccess` as its own
//! responsible process, so macOS shows its prompts and adds the helper's switch to the Privacy &
//! Security lists in System Settings. A switch for the main app or another copy does not count.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::cua::driver::{DriverLaunch, HelperApp};

/// What a person-requested permission prompt did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PermissionRequestOutcome {
    /// The helper ran its prompts; the flags are its grants right after them (a "no" usually
    /// means the person has not turned the switch on yet).
    #[serde(rename_all = "camelCase")]
    Requested {
        bundle_id: String,
        helper_path: String,
        accessibility: bool,
        screen_recording: bool,
        /// Other copies of the helper app on this Mac (a switch turned on for one of them does
        /// not count for the copy GOAT 2 runs).
        other_copies: Vec<String>,
    },
    /// No helper app to ask: GOAT 2 runs its host outside the app bundle (`standaloneHost`) or
    /// without a bundled helper, so the grants belong to the process that runs the host.
    #[serde(rename_all = "camelCase")]
    NoHelper { standalone_host: bool },
    /// The helper did not start or answer; nothing was prompted.
    HelperUnreachable,
    /// This host does not prompt for permissions (not macOS).
    Unsupported,
}

/// Has the resolved helper raise macOS's prompts for its missing grants (`prompt: true`).
pub async fn request_helper_permissions(
    launch: Option<&DriverLaunch>,
    host_executable: Option<&Path>,
    data_dir: &Path,
    deadline: tokio::time::Instant,
) -> PermissionRequestOutcome {
    let Some(helper) = launch.and_then(|l| l.helper.as_ref()) else {
        return PermissionRequestOutcome::NoHelper {
            standalone_host: host_executable.is_none_or(|exe| enclosing_app(exe).is_none()),
        };
    };
    match crate::cua::helper::probe_grants(helper, true, deadline).await {
        Ok(grants) => PermissionRequestOutcome::Requested {
            bundle_id: helper.bundle_id.clone(),
            helper_path: helper.app.display().to_string(),
            accessibility: grants.accessibility,
            screen_recording: grants.screen_recording,
            other_copies: other_helper_copies(helper, host_executable, data_dir)
                .into_iter()
                .map(|p| p.display().to_string())
                .collect(),
        },
        Err(err) => {
            tracing::warn!(target: "goat2_host::cua::permission_request", "helper prompt failed: {err}");
            PermissionRequestOutcome::HelperUnreachable
        }
    }
}

/// The `.app` bundle that contains `exe`, if any (the outermost one).
pub fn enclosing_app(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
        .last()
        .map(Path::to_path_buf)
}

/// Helper app copies other than `active`: the managed install under the data dir and the copy
/// bundled in the app that runs this host.
pub fn other_helper_copies(
    active: &HelperApp,
    host_executable: Option<&Path>,
    data_dir: &Path,
) -> Vec<PathBuf> {
    let mut dirs = vec![data_dir.join("computer-use-helper")];
    if let Some(app) = host_executable.and_then(enclosing_app) {
        dirs.push(app.join("Contents").join("Helpers"));
    }
    let active_path = std::fs::canonicalize(&active.app).unwrap_or_else(|_| active.app.clone());
    let mut copies = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_helper = name.ends_with(".app") && name.contains("Computer Use");
            if !is_helper || !path.is_dir() {
                continue;
            }
            let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if canonical != active_path && !copies.contains(&canonical) {
                copies.push(canonical);
            }
        }
    }
    copies.sort();
    copies
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::cua::helper::HelperSource;
    use serde_json::Value;
    use std::time::Duration;

    fn fake_helper(dir: &Path, captured: &Path, granted: bool) -> HelperApp {
        let exe = dir.join("fake-prompt-helper");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let flag = if granted { "True" } else { "False" };
        crate::cua::test_script::write_fake_executable(
            &exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sys
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()
line = sys.stdin.readline()
with open({captured:?}, "w") as f:
    f.write(line)
req = json.loads(line)
sys.stdout.write(json.dumps({{"id": req["id"], "result": {{"accessibility": {flag}, "screenRecording": False}}}}) + "\n")
sys.stdout.flush()
"#,
                captured = captured.display().to_string(),
            ),
        );
        let app = dir.join("GOAT 2 Computer Use (Dev).app");
        std::fs::create_dir_all(&app).unwrap();
        HelperApp {
            app,
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: HelperSource::Bundled,
        }
    }

    #[tokio::test]
    async fn person_request_sends_prompt_true_to_the_helper_itself() {
        let dir = tempfile::tempdir().unwrap();
        let captured = dir.path().join("req.json");
        let helper = fake_helper(dir.path(), &captured, true);
        let launch = DriverLaunch {
            executable: helper.executable.clone(),
            state_dir: dir.path().join("state"),
            helper: Some(helper.clone()),
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let outcome =
            request_helper_permissions(Some(&launch), None, &dir.path().join("data"), deadline)
                .await;
        let req: Value =
            serde_json::from_str(&std::fs::read_to_string(&captured).unwrap()).unwrap();
        assert_eq!(req["method"], "permissions");
        assert_eq!(req["params"]["prompt"], true);
        assert_eq!(
            outcome,
            PermissionRequestOutcome::Requested {
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                helper_path: helper.app.display().to_string(),
                accessibility: true,
                screen_recording: false,
                other_copies: Vec::new(),
            }
        );
        let wire = serde_json::to_value(&outcome).unwrap();
        assert_eq!(wire["outcome"], "requested");
        assert_eq!(wire["bundleId"], "si.goat.goat2.dev.computer-use");
        assert_eq!(wire["screenRecording"], false);
    }

    #[tokio::test]
    async fn no_helper_reports_a_standalone_host_outside_an_app_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let launch = DriverLaunch {
            executable: dir.path().join("cua-driver"),
            state_dir: dir.path().join("state"),
            helper: None,
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        let standalone = request_helper_permissions(
            Some(&launch),
            Some(Path::new("/usr/local/bin/goat2-host")),
            dir.path(),
            deadline,
        )
        .await;
        assert_eq!(
            standalone,
            PermissionRequestOutcome::NoHelper {
                standalone_host: true
            }
        );
        assert_eq!(
            serde_json::to_value(&standalone).unwrap(),
            serde_json::json!({"outcome": "no_helper", "standaloneHost": true})
        );
        let bundled = request_helper_permissions(
            None,
            Some(Path::new(
                "/Applications/GOAT 2.app/Contents/Resources/bin/goat2-host",
            )),
            dir.path(),
            deadline,
        )
        .await;
        assert_eq!(
            bundled,
            PermissionRequestOutcome::NoHelper {
                standalone_host: false
            }
        );
    }

    #[test]
    fn other_copies_lists_the_managed_and_bundled_helpers_except_the_active_one() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let managed = data.join("computer-use-helper/GOAT Computer Use.app");
        let app = dir.path().join("GOAT 2 (Nightly).app");
        let bundled = app.join("Contents/Helpers/GOAT 2 Computer Use (Nightly).app");
        let exe = app.join("Contents/Resources/bin/goat2-host");
        for p in [&managed, &bundled] {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::create_dir_all(data.join("computer-use-helper/notes")).unwrap();
        let active = HelperApp {
            app: managed.clone(),
            executable: managed.join("Contents/MacOS/helper"),
            bundle_id: "si.goat.desktop.nightly.computer-use".into(),
            source: HelperSource::Installed,
        };
        let copies = other_helper_copies(&active, Some(&exe), &data);
        assert_eq!(copies, vec![std::fs::canonicalize(&bundled).unwrap()]);
        assert_eq!(enclosing_app(&exe), Some(app));
    }
}
