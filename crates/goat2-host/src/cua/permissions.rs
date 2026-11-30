//! Whether the app the host runs in may use the screen: the driver's `check_permissions` answer
//! turned into GOAT's not-ready + next step (the same shape `screen_run` uses, P3-S).
//!
//! In embedded mode the driver reads the HOST app's TCC grants (it is a child in the host's
//! responsibility chain) and never raises a prompt, so a missing grant is something a person
//! turns on in System Settings for that app.
//!
//! "The host app" is proved, never assumed: the host asks macOS for its own responsible process
//! ([HostTcc::current]) and accepts the driver's answer only when the driver reports that same
//! responsible process. A driver that is its own responsible process, or whose responsible
//! process is a terminal or any other app, is refused.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{ErrorCode, SurfaceError};

/// Whose TCC grants count for this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostTcc {
    /// macOS: the pid macOS holds responsible for the host process (the GOAT app the host
    /// runs in). The driver must report exactly this responsible pid.
    Responsible(u32),
    /// macOS, but the host could not read its own responsible process: nothing is accepted.
    Unknown,
    /// Not macOS: there is no TCC responsibility chain to prove; only the grants are read.
    NotApplicable,
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    // libsystem (the same call goat-cu's responsibility.rs makes for the driver).
    fn responsibility_get_pid_responsible_for_pid(pid: libc::pid_t) -> libc::pid_t;
}

impl HostTcc {
    /// This process's own answer.
    pub fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            // SAFETY: both calls only read kernel state for a pid; getpid cannot fail and a
            // failed lookup returns <= 0, which is handled.
            let responsible = unsafe { responsibility_get_pid_responsible_for_pid(libc::getpid()) };
            match u32::try_from(responsible) {
                Ok(pid) if pid > 1 => HostTcc::Responsible(pid),
                _ => HostTcc::Unknown,
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            HostTcc::NotApplicable
        }
    }
}

/// A macOS privacy grant computer use needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// Reading other apps' windows and sending them input.
    Accessibility,
    /// Window pictures (get_window_state screenshots, zoom, visual evidence).
    ScreenRecording,
}

impl Permission {
    /// The System Settings > Privacy & Security list the person opens.
    pub fn settings_pane(self) -> &'static str {
        match self {
            Permission::Accessibility => "Accessibility",
            Permission::ScreenRecording => "Screen & System Audio Recording",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Permission::Accessibility => "accessibility",
            Permission::ScreenRecording => "screen_recording",
        }
    }
}

/// The driver's `check_permissions` structuredContent (fields GOAT reads).
#[derive(Debug, Clone, Deserialize)]
pub struct PermissionStatus {
    pub accessibility: bool,
    pub screen_recording: bool,
    /// Who the grants belong to (`attribution`, `embedded`, responsible process).
    #[serde(default)]
    pub source: Option<Value>,
}

impl PermissionStatus {
    /// Missing grants, Accessibility first.
    pub fn missing(&self) -> Vec<Permission> {
        let mut missing = Vec::new();
        if !self.accessibility {
            missing.push(Permission::Accessibility);
        }
        if !self.screen_recording {
            missing.push(Permission::ScreenRecording);
        }
        missing
    }

    /// True only when the grants are provably the host app's: embedded mode, host attribution,
    /// and the driver's responsible process is exactly the host's own ([HostTcc::Responsible])
    /// and not the driver itself. The driver says "host" in embedded mode whatever launched it;
    /// a launcher that disclaims responsibility makes it its own responsible process (real
    /// answer in the tests), and any other app's grants say nothing about GOAT.
    pub fn host_attributed(&self, host: HostTcc) -> bool {
        let HostTcc::Responsible(expected) = host else {
            return false;
        };
        let Some(source) = self.source.as_ref() else {
            return false;
        };
        let pid = source.get("pid").and_then(Value::as_u64);
        let responsible = source.get("responsible_pid").and_then(Value::as_u64);
        source.get("embedded").and_then(Value::as_bool) == Some(true)
            && source.get("attribution").and_then(Value::as_str) == Some("host")
            && matches!((pid, responsible), (Some(pid), Some(r)) if r == u64::from(expected) && r != pid)
    }

    /// Not-ready answer when the grants are not provably `app_name`'s (macOS) or one is
    /// missing; None when computer use may run.
    pub fn not_ready(&self, app_name: &str, host: HostTcc) -> Option<SurfaceError> {
        if host != HostTcc::NotApplicable && !self.host_attributed(host) {
            return Some(identity_unverified_error(self.source.as_ref(), app_name));
        }
        let missing = self.missing();
        if missing.is_empty() {
            return None;
        }
        Some(not_ready_error(&missing, app_name))
    }
}

/// `computer_use_identity_unverified`: the driver is not running inside `app_name`'s
/// responsibility chain, so its permission answer says nothing about `app_name`.
pub fn identity_unverified_error(source: Option<&Value>, app_name: &str) -> SurfaceError {
    let mut error = SurfaceError::new(
        ErrorCode::Unavailable,
        "computer_use_identity_unverified",
        format!(
            "The computer use driver is not running under {app_name}, so its screen permissions cannot be checked; no app was touched."
        ),
        false,
    );
    error.details = Some(json!({
        "responsibleExecutable": source.and_then(|s| s.get("responsible_executable")).cloned(),
        "nextStep": format!("Use computer use from {app_name}, then make a new request."),
    }));
    error
}

/// `computer_use_permission_missing`: nothing ran; a person turns the grants on for `app_name`.
pub fn not_ready_error(missing: &[Permission], app_name: &str) -> SurfaceError {
    let panes: Vec<&str> = missing.iter().map(|p| p.settings_pane()).collect();
    let mut error = SurfaceError::new(
        ErrorCode::Unavailable,
        "computer_use_permission_missing",
        format!(
            "{app_name} does not have macOS permission to use the screen ({}); no app was touched.",
            panes.join(", ")
        ),
        false,
    );
    error.details = Some(json!({
        "missing": missing.iter().map(|p| p.id()).collect::<Vec<_>>(),
        "nextStep": next_step(missing, app_name),
    }));
    error
}

/// What a person does, in order. macOS applies a new Screen Recording grant only after the app
/// restarts.
pub fn next_step(missing: &[Permission], app_name: &str) -> String {
    let mut steps: Vec<String> = missing
        .iter()
        .map(|p| {
            format!(
                "Open System Settings > Privacy & Security > {} and turn on {app_name}.",
                p.settings_pane()
            )
        })
        .collect();
    if missing.contains(&Permission::ScreenRecording) {
        steps.push(format!(
            "Quit and reopen {app_name} so macOS applies Screen Recording."
        ));
    }
    steps.push("Then make a new request.".into());
    steps.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The GOAT app's pid as macOS reports it for the host.
    const APP: HostTcc = HostTcc::Responsible(500);

    // A real answer of the driver (embedded, pen-macmini 2026-11-30; 4691caa3 and the pinned
    // 0.69.0-goat.1 answer the same), started from an agent tool's shell: the driver says
    // "host", but its responsible process is itself (responsible_pid == pid).
    const REAL_SELF_RESPONSIBLE: &str = r#"{"accessibility": true, "direct_capture_error": null, "direct_capture_status": "not_checked", "screen_recording": false, "screen_recording_capturable": null, "source": {"attribution": "host", "direct_runtime": false, "disclaim_env": false, "embedded": true, "executable": "/x/cua-driver", "host_bundle_id": "", "parent_pid": 31687, "pid": 31688, "responsible_bundle_id": null, "responsible_executable": "/x/cua-driver", "responsible_pid": 31688, "responsible_ppid": 31687}}"#;

    /// An answer whose responsible process is `responsible_pid`.
    fn answer(
        accessibility: bool,
        screen_recording: bool,
        responsible_pid: u64,
    ) -> PermissionStatus {
        serde_json::from_value(json!({
            "accessibility": accessibility, "screen_recording": screen_recording,
            "source": {"attribution": "host", "embedded": true, "pid": 31688,
                       "responsible_pid": responsible_pid,
                       "responsible_executable": "/Applications/Some.app/Contents/MacOS/Some"}
        }))
        .unwrap()
    }

    #[test]
    fn a_driver_that_is_its_own_responsible_process_proves_nothing_about_the_app() {
        let status: PermissionStatus = serde_json::from_str(REAL_SELF_RESPONSIBLE).unwrap();
        assert!(status.accessibility, "the booleans look fine...");
        // ...but they are the driver's own, even if the host happened to be that pid.
        assert!(!status.host_attributed(APP));
        assert!(!status.host_attributed(HostTcc::Responsible(31688)));
        let error = status.not_ready("GOAT 2 (Dev)", APP).expect("not ready");
        assert_eq!(error.reason, "computer_use_identity_unverified");
        let details = error.details.unwrap();
        assert_eq!(details["responsibleExecutable"], json!("/x/cua-driver"));
        assert!(
            details["nextStep"]
                .as_str()
                .unwrap()
                .contains("from GOAT 2 (Dev)")
        );
    }

    #[test]
    fn grants_of_another_responsible_app_such_as_a_terminal_are_refused() {
        // Round-2 review counterexample: responsible pid > 1 and not the driver, but not GOAT.
        let terminal = answer(true, true, 777);
        assert!(!terminal.host_attributed(APP));
        assert_eq!(
            terminal.not_ready("GOAT 2 (Dev)", APP).unwrap().reason,
            "computer_use_identity_unverified"
        );
    }

    #[test]
    fn a_host_that_cannot_read_its_own_responsible_process_accepts_nothing() {
        let status = answer(true, true, 500);
        assert!(!status.host_attributed(HostTcc::Unknown));
        assert_eq!(
            status
                .not_ready("GOAT 2 (Dev)", HostTcc::Unknown)
                .unwrap()
                .reason,
            "computer_use_identity_unverified"
        );
    }

    #[test]
    fn under_the_app_a_missing_screen_recording_grant_names_the_pane_and_the_restart() {
        let status = answer(true, false, 500);
        assert!(status.host_attributed(APP));
        assert_eq!(status.missing(), [Permission::ScreenRecording]);
        let error = status.not_ready("GOAT 2 (Dev)", APP).expect("not ready");
        assert_eq!(error.reason, "computer_use_permission_missing");
        assert!(!error.retryable);
        let details = error.details.unwrap();
        assert_eq!(details["missing"], json!(["screen_recording"]));
        let step = details["nextStep"].as_str().unwrap();
        assert!(step.contains("Screen & System Audio Recording and turn on GOAT 2 (Dev)"));
        assert!(step.contains("Quit and reopen GOAT 2 (Dev)"));
        assert!(!step.contains("> Accessibility"));
    }

    #[test]
    fn both_grants_under_the_app_make_it_ready_and_accessibility_alone_needs_no_restart() {
        assert!(
            answer(true, true, 500)
                .not_ready("GOAT 2 (Dev)", APP)
                .is_none()
        );
        let step = next_step(&[Permission::Accessibility], "GOAT 2 (Dev)");
        assert!(step.contains("> Accessibility and turn on GOAT 2 (Dev)"));
        assert!(!step.contains("Quit and reopen"));
    }

    #[test]
    fn answers_without_the_proof_fields_are_never_ready_on_macos() {
        for source in [
            json!({"attribution": "driver", "embedded": false, "pid": 2, "responsible_pid": 500}),
            json!({"attribution": "host", "embedded": true, "pid": 2}),
            json!({"attribution": "host", "embedded": true, "responsible_pid": 500}),
        ] {
            let status: PermissionStatus = serde_json::from_value(
                json!({"accessibility": true, "screen_recording": true, "source": source}),
            )
            .unwrap();
            assert!(!status.host_attributed(APP), "{source}");
            assert!(status.not_ready("GOAT 2 (Dev)", APP).is_some(), "{source}");
        }
        let no_source: PermissionStatus =
            serde_json::from_value(json!({"accessibility": true, "screen_recording": true}))
                .unwrap();
        assert_eq!(
            no_source.not_ready("GOAT 2 (Dev)", APP).unwrap().reason,
            "computer_use_identity_unverified"
        );
    }

    #[test]
    fn off_macos_only_the_grants_count() {
        assert!(
            answer(true, true, 777)
                .not_ready("GOAT 2", HostTcc::NotApplicable)
                .is_none()
        );
        assert_eq!(
            answer(false, true, 777)
                .not_ready("GOAT 2", HostTcc::NotApplicable)
                .unwrap()
                .reason,
            "computer_use_permission_missing"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_host_reads_its_own_responsible_process_on_macos() {
        assert!(matches!(HostTcc::current(), HostTcc::Responsible(pid) if pid > 1));
    }
}
