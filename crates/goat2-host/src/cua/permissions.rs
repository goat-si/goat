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

/// Bundle ids of the GOAT 2 apps whose grants computer use may use (release and Dev,
/// scripts/build-dev-app.sh BUNDLE_ID). The manifest never lets the driver touch them either.
pub const GOAT_APP_BUNDLE_IDS: &[&str] = &[
    "si.goat.goat2",
    "si.goat.goat2.nightly",
    "si.goat.goat2.dev",
];

/// GOAT's Apple Developer ID Team ID (shared between GOAT 1 and GOAT 2 for zero-regrant helper
/// adoption and atomic helper installs).
pub const GOAT_DEVELOPER_ID_TEAM: &str = "U9ATA49N28";

/// Code signature identity extracted from an app bundle (`codesign -d --verbose=4`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeSignatureInfo {
    pub bundle_id: String,
    pub cdhash: String,
    /// Apple Developer ID Team ID; None for ad-hoc signatures (`TeamIdentifier=not set`).
    pub team_id: Option<String>,
}

/// A valid generation/cdhash token: non-empty ASCII alphanumerics only (no separators, no dots).
pub fn is_valid_cdhash(cdhash: &str) -> bool {
    !cdhash.is_empty() && cdhash.len() <= 128 && cdhash.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Validates a Team ID (10 ASCII uppercase alphanumerics, or non-empty alphanumeric in tests)
/// and bundle ID before interpolating into a macOS `codesign -R=` requirement string.
pub fn team_requirement(team_id: &str, bundle_id: &str) -> Option<String> {
    let valid_team = !team_id.is_empty()
        && team_id.len() <= 32
        && team_id.bytes().all(|b| b.is_ascii_alphanumeric());
    let valid_bundle = !bundle_id.is_empty()
        && bundle_id.len() <= 256
        && bundle_id.contains('.')
        && bundle_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    if !valid_team || !valid_bundle {
        return None;
    }
    Some(format!(
        "anchor apple generic and certificate leaf[subject.OU] = \"{team_id}\" and identifier \"{bundle_id}\""
    ))
}

/// Parses `Identifier=`, `CDHash=`, and `TeamIdentifier=` from `codesign -d --verbose=4` stderr.
pub fn parse_codesign_verbose(stderr: &str) -> Option<CodeSignatureInfo> {
    let field = |name: &str| {
        stderr
            .lines()
            .find_map(|line| line.strip_prefix(name).map(str::trim))
            .filter(|v| !v.is_empty())
    };
    let bundle_id = field("Identifier=")?.to_owned();
    let cdhash = field("CDHash=")?.to_owned();
    if !is_valid_cdhash(&cdhash) {
        return None;
    }
    let team_id = field("TeamIdentifier=")
        .filter(|t| *t != "not set")
        .map(str::to_owned);
    Some(CodeSignatureInfo {
        bundle_id,
        cdhash,
        team_id,
    })
}

/// Whose TCC grants count for this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostTcc {
    /// macOS: the process macOS holds responsible for the host (TCC charges it), and the bundle
    /// id the host itself read from that process's app bundle, accepted only when the bundle's
    /// code signature verifies and its signing identifier is that bundle id ([signed_bundle_id];
    /// None for a bare binary, an unreadable bundle or a broken / mismatched signature). Grants count only when this bundle is a
    /// GOAT app ([GOAT_APP_BUNDLE_IDS]) and the driver reports this same responsible pid.
    Responsible { pid: u32, bundle_id: Option<String> },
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
                Ok(pid) if pid > 1 => HostTcc::Responsible {
                    pid,
                    bundle_id: executable_of(pid)
                        .and_then(|exe| bundle_id_of_main_executable(&exe)),
                },
                _ => HostTcc::Unknown,
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            HostTcc::NotApplicable
        }
    }

    /// True when the responsible process is a GOAT app the host itself identified.
    pub fn is_goat_app(&self) -> bool {
        matches!(self, HostTcc::Responsible { bundle_id: Some(id), .. }
            if GOAT_APP_BUNDLE_IDS.contains(&id.as_str()))
    }
}

/// The executable of a running process (proc_pidpath).
#[cfg(target_os = "macos")]
fn executable_of(pid: u32) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is writable for its full length, which is passed as the size.
    let len = unsafe {
        libc::proc_pidpath(
            i32::try_from(pid).ok()?,
            buffer.as_mut_ptr().cast(),
            u32::try_from(buffer.len()).ok()?,
        )
    };
    let len = usize::try_from(len).ok().filter(|n| *n > 0)?;
    Some(std::ffi::OsStr::from_bytes(&buffer[..len]).into())
}

/// The app bundle whose main executable `exe` is (`<X>.app/Contents/MacOS/<name>`); None for
/// anything else (a bare binary, a helper nested deeper is still its own `.app`).
pub fn enclosing_app(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    (macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app.extension()? == "app")
        .then(|| app.to_path_buf())
}

/// How long one codesign / plutil run may take before the host gives up and refuses.
#[cfg(target_os = "macos")]
const TOOL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Run a system tool with no input and a deadline; None when it cannot start, fails to be
/// waited on, or is still running at the deadline (then it is killed and reaped). Output goes to
/// private temp files, not pipes, so a descendant that inherited them cannot hold the host past
/// the deadline waiting for end of file.
#[cfg(target_os = "macos")]
pub(crate) fn run_bounded(
    command: &mut std::process::Command,
    timeout: std::time::Duration,
) -> Option<std::process::Output> {
    let out = CaptureFile::new("out")?;
    let err = CaptureFile::new("err")?;
    let child = command
        .stdin(std::process::Stdio::null())
        .stdout(out.file.try_clone().ok()?)
        .stderr(err.file.try_clone().ok()?)
        .spawn()
        .ok()?;
    let status = wait_bounded(child, timeout)?;
    Some(std::process::Output {
        status,
        stdout: out.read()?,
        stderr: err.read()?,
    })
}

/// Wait for `child` until `timeout`; past it the child is killed and reaped and None returned.
#[cfg(target_os = "macos")]
fn wait_bounded(
    mut child: std::process::Child,
    timeout: std::time::Duration,
) -> Option<std::process::ExitStatus> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// A 0600 temp file a tool writes into; removed when dropped.
#[cfg(target_os = "macos")]
struct CaptureFile {
    path: std::path::PathBuf,
    file: std::fs::File,
}

#[cfg(target_os = "macos")]
impl CaptureFile {
    fn new(kind: &str) -> Option<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!(
            "goat2-cua-{}-{}.{kind}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .ok()?;
        Some(Self { path, file })
    }

    fn read(&self) -> Option<Vec<u8>> {
        std::fs::read(&self.path).ok()
    }
}

#[cfg(target_os = "macos")]
impl Drop for CaptureFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The GOAT-checkable bundle id for a running main executable: `exe` must be the bundle's own
/// CFBundleExecutable (another file in Contents/MacOS is not the app), and the bundle must pass
/// [signed_bundle_id].
#[cfg(target_os = "macos")]
pub fn bundle_id_of_main_executable(exe: &std::path::Path) -> Option<String> {
    let app = enclosing_app(exe)?;
    let main = plist_value(&app, "CFBundleExecutable")?;
    if exe.file_name()? != std::ffi::OsStr::new(&main) {
        return None;
    }
    signed_bundle_id(&app)
}

/// The bundle id of a validly signed app bundle: `codesign --verify --strict` must pass (an
/// edited Info.plist or executable breaks the seal, ad-hoc Dev signatures included) and the
/// signing identifier must equal CFBundleIdentifier. Runs the system codesign twice, each bounded
/// by [TOOL_TIMEOUT]; call it once per driver start (it reads the whole bundle). A hung or failed
/// tool means None: refused.
#[cfg(target_os = "macos")]
pub fn signed_bundle_id(app: &std::path::Path) -> Option<String> {
    use std::process::Command;
    let bundle_id = read_bundle_id(app)?;
    let verified = run_bounded(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict"])
            .arg(app),
        TOOL_TIMEOUT,
    )?;
    if !verified.status.success() {
        return None;
    }
    let out = run_bounded(
        Command::new("/usr/bin/codesign")
            .args(["-d", "--verbose=1"])
            .arg(app),
        TOOL_TIMEOUT,
    )?;
    if !out.status.success() {
        return None;
    }
    // codesign -d prints its fields on stderr.
    let fields = String::from_utf8_lossy(&out.stderr);
    let identifier = fields.lines().find_map(|l| l.strip_prefix("Identifier="))?;
    (identifier.trim() == bundle_id).then_some(bundle_id)
}

/// Reads an app bundle's code signature details (`Identifier`, `CDHash`, `TeamIdentifier`) after
/// verifying `Identifier == CFBundleIdentifier`. Does NOT run `--verify`; call
/// [verify_signed_bundle] or [verify_bundle_signature_strict_deep] to check the cryptographic seal.
#[cfg(target_os = "macos")]
pub fn read_code_signature(app: &std::path::Path) -> Option<CodeSignatureInfo> {
    let bundle_id = read_bundle_id(app)?;
    let out = run_bounded(
        std::process::Command::new("/usr/bin/codesign")
            .args(["-d", "--verbose=4"])
            .arg(app),
        TOOL_TIMEOUT,
    )?;
    if !out.status.success() {
        return None;
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let info = parse_codesign_verbose(&stderr)?;
    (info.bundle_id == bundle_id).then_some(info)
}

/// Verifies an app bundle's cryptographic seal strictly and deeply (`--verify --strict --deep`),
/// optionally enforcing a macOS designated requirement (`-R=<requirement>`).
#[cfg(target_os = "macos")]
pub fn verify_bundle_signature_strict_deep(
    app: &std::path::Path,
    requirement: Option<&str>,
) -> bool {
    let mut cmd = std::process::Command::new("/usr/bin/codesign");
    cmd.args(["--verify", "--strict", "--deep"]);
    if let Some(req) = requirement {
        cmd.arg(format!("-R={req}"));
    }
    cmd.arg(app);
    run_bounded(&mut cmd, TOOL_TIMEOUT).is_some_and(|out| out.status.success())
}

/// Verifies an app bundle strictly and deeply, checking `CFBundleIdentifier == Identifier`,
/// optional `expected_bundle_id`, and optional `required_team` (via both `TeamIdentifier` and a
/// macOS `-R=` designated requirement pinning `anchor apple generic` + `subject.OU` + `identifier`).
/// Returns `Some(CodeSignatureInfo)` only when every check passes.
#[cfg(target_os = "macos")]
pub fn verify_signed_bundle(
    app: &std::path::Path,
    required_team: Option<&str>,
    expected_bundle_id: Option<&str>,
) -> Option<CodeSignatureInfo> {
    let info = read_code_signature(app)?;
    if let Some(want_id) = expected_bundle_id
        && info.bundle_id != want_id
    {
        return None;
    }
    match required_team {
        Some(team) => {
            if info.team_id.as_deref() != Some(team) {
                return None;
            }
            let req = team_requirement(team, &info.bundle_id)?;
            verify_bundle_signature_strict_deep(app, Some(&req)).then_some(info)
        }
        None => verify_bundle_signature_strict_deep(app, None).then_some(info),
    }
}

/// CFBundleExecutable of an app bundle (its main executable's file name).
#[cfg(target_os = "macos")]
pub fn bundle_executable(app: &std::path::Path) -> Option<String> {
    plist_value(app, "CFBundleExecutable")
}

/// CFBundleIdentifier of an app bundle, read by the system's plutil (XML or binary plist).
#[cfg(target_os = "macos")]
pub fn read_bundle_id(app: &std::path::Path) -> Option<String> {
    plist_value(app, "CFBundleIdentifier")
}

/// One string value of an app bundle's Info.plist (plutil, bounded by [TOOL_TIMEOUT]).
#[cfg(target_os = "macos")]
fn plist_value(app: &std::path::Path, key: &str) -> Option<String> {
    let out = run_bounded(
        std::process::Command::new("/usr/bin/plutil")
            .args(["-extract", key, "raw", "-o", "-"])
            .arg(app.join("Contents").join("Info.plist")),
        TOOL_TIMEOUT,
    )?;
    let value = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !value.is_empty()).then_some(value)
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
    /// The helper service the driver ran under (G36), from its hello; None for a driver the
    /// host started directly. Set by the host, never read from the driver's answer.
    #[serde(skip)]
    pub helper: Option<super::driver::HelperHello>,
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

    /// True only when the grants are provably a GOAT app's: embedded mode, host attribution, the
    /// driver's responsible process is exactly the host's own and not the driver itself, the
    /// host itself read that process's bundle id as a GOAT app's, and the driver, when it names
    /// the responsible bundle, names the same one. The driver says "host" in embedded mode
    /// whatever launched it; a launcher that disclaims responsibility makes it its own
    /// responsible process (real answer in the tests); a terminal or any other app as the
    /// responsible process says nothing about GOAT.
    ///
    /// Through the computer use helper (G36, v1 ADR-0023) the grants are the helper's: the host
    /// must still run in a GOAT app, the helper must have said it is a GOAT 2 helper
    /// ([super::driver::HELPER_BUNDLE_IDS], its signature checked when it was found), and the
    /// driver's responsible process must be exactly that helper service (its launcher disclaims
    /// responsibility, so the service is its own), naming the same bundle when it names one.
    pub fn host_attributed(&self, host: &HostTcc) -> bool {
        let HostTcc::Responsible {
            pid: host_pid,
            bundle_id: Some(host_bundle),
        } = host
        else {
            return false;
        };
        if !host.is_goat_app() {
            return false;
        }
        let (expected, expected_bundle) = match &self.helper {
            None => (*host_pid, host_bundle.as_str()),
            Some(helper) if super::driver::is_accepted_helper_bundle_id(&helper.bundle_id) => {
                (helper.pid, helper.bundle_id.as_str())
            }
            Some(_) => return false,
        };
        let host_bundle = expected_bundle;
        let Some(source) = self.source.as_ref() else {
            return false;
        };
        let pid = source.get("pid").and_then(Value::as_u64);
        let responsible = source.get("responsible_pid").and_then(Value::as_u64);
        let driver_bundle_agrees = match source.get("responsible_bundle_id") {
            None | Some(Value::Null) => true,
            Some(Value::String(id)) => id == host_bundle,
            Some(_) => false,
        };
        source.get("embedded").and_then(Value::as_bool) == Some(true)
            && source.get("attribution").and_then(Value::as_str) == Some("host")
            && matches!((pid, responsible), (Some(pid), Some(r)) if r == u64::from(expected) && r != pid)
            && driver_bundle_agrees
    }

    /// Not-ready answer when the grants are not provably `app_name`'s (macOS) or one is
    /// missing; None when computer use may run.
    pub fn not_ready(&self, app_name: &str, host: &HostTcc) -> Option<SurfaceError> {
        if *host != HostTcc::NotApplicable && !self.host_attributed(host) {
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
    let mut steps = grant_steps(missing, app_name);
    steps.push("Then make a new request.".into());
    steps.join(" ")
}

/// The steps that turn the `missing` grants on for `app_name` (one per pane, then the restart
/// Screen Recording needs), without the closing step.
pub fn grant_steps(missing: &[Permission], app_name: &str) -> Vec<String> {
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
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The GOAT 2 (Dev) app as the host reads it: responsible pid 500, its bundle id.
    fn app() -> HostTcc {
        HostTcc::Responsible {
            pid: 500,
            bundle_id: Some("si.goat.goat2.dev".into()),
        }
    }

    /// The same responsible pid, but the process is some other app (a terminal).
    fn terminal() -> HostTcc {
        HostTcc::Responsible {
            pid: 500,
            bundle_id: Some("com.apple.Terminal".into()),
        }
    }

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

    /// G36: through the helper, the grants are the helper service's: the driver must report the
    /// helper's pid as its responsible process, the helper must be a GOAT 2 helper, and the
    /// host must still run inside a GOAT app.
    #[test]
    fn through_the_helper_only_the_helper_service_counts() {
        let helper = |pid: u32, id: &str| super::super::driver::HelperHello {
            pid,
            bundle_id: id.into(),
        };
        let mut status = answer(true, true, 900);
        status.helper = Some(helper(900, "si.goat.goat2.dev.computer-use"));
        assert!(status.host_attributed(&app()));
        assert!(
            status
                .not_ready("GOAT 2 Computer Use (Dev)", &app())
                .is_none()
        );
        // Not the helper's grants: the host app's, a terminal's, or the driver's own.
        for responsible in [500, 777, 31688] {
            let mut other = answer(true, true, responsible);
            other.helper = Some(helper(900, "si.goat.goat2.dev.computer-use"));
            assert!(!other.host_attributed(&app()), "{responsible}");
        }
        // A helper that is not an accepted GOAT helper (GOAT 1 dev or unrelated bundle ids).
        for id in [
            "si.goat.desktop.dev.computer-use",
            "com.example.helper",
            "si.goat.goat2.dev",
        ] {
            let mut other = answer(true, true, 900);
            other.helper = Some(helper(900, id));
            assert!(!other.host_attributed(&app()), "{id}");
        }
        // Adopted GOAT 1 nightly and stable signed helpers are accepted when the host verified them.
        for id in [
            "si.goat.desktop.nightly.computer-use",
            "si.goat.desktop.computer-use",
        ] {
            let mut shared = answer(true, true, 900);
            shared.helper = Some(helper(900, id));
            assert!(shared.host_attributed(&app()), "{id}");
        }
        // The host itself must run in a GOAT app.
        assert!(!status.host_attributed(&terminal()));
        assert!(!status.host_attributed(&HostTcc::Unknown));
        // A driver naming another responsible bundle.
        let mut named: PermissionStatus = serde_json::from_value(json!({
            "accessibility": true, "screen_recording": true,
            "source": {"attribution": "host", "embedded": true, "pid": 31688,
                       "responsible_pid": 900, "responsible_bundle_id": "si.goat.goat2.dev"}
        }))
        .unwrap();
        named.helper = Some(helper(900, "si.goat.goat2.dev.computer-use"));
        assert!(!named.host_attributed(&app()));
        // The helper field never comes from the driver's answer.
        let forged: PermissionStatus = serde_json::from_value(json!({
            "accessibility": true, "screen_recording": true,
            "helper": {"pid": 900, "bundle_id": "si.goat.goat2.dev.computer-use"},
            "source": {"attribution": "host", "embedded": true, "pid": 31688, "responsible_pid": 900}
        }))
        .unwrap();
        assert!(forged.helper.is_none());
        assert!(!forged.host_attributed(&app()));
    }

    #[test]
    fn a_driver_that_is_its_own_responsible_process_proves_nothing_about_the_app() {
        let status: PermissionStatus = serde_json::from_str(REAL_SELF_RESPONSIBLE).unwrap();
        assert!(status.accessibility, "the booleans look fine...");
        // ...but they are the driver's own, even if the host happened to be that pid.
        assert!(!status.host_attributed(&app()));
        assert!(!status.host_attributed(&HostTcc::Responsible {
            pid: 31688,
            bundle_id: Some("si.goat.goat2.dev".into())
        }));
        let error = status.not_ready("GOAT 2 (Dev)", &app()).expect("not ready");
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
        assert!(!terminal.host_attributed(&app()));
        assert_eq!(
            terminal.not_ready("GOAT 2 (Dev)", &app()).unwrap().reason,
            "computer_use_identity_unverified"
        );
    }

    #[test]
    fn a_host_that_cannot_read_its_own_responsible_process_accepts_nothing() {
        let status = answer(true, true, 500);
        assert!(!status.host_attributed(&HostTcc::Unknown));
        assert_eq!(
            status
                .not_ready("GOAT 2 (Dev)", &HostTcc::Unknown)
                .unwrap()
                .reason,
            "computer_use_identity_unverified"
        );
    }

    #[test]
    fn under_the_app_a_missing_screen_recording_grant_names_the_pane_and_the_restart() {
        let status = answer(true, false, 500);
        assert!(status.host_attributed(&app()));
        assert_eq!(status.missing(), [Permission::ScreenRecording]);
        let error = status.not_ready("GOAT 2 (Dev)", &app()).expect("not ready");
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
                .not_ready("GOAT 2 (Dev)", &app())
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
            assert!(!status.host_attributed(&app()), "{source}");
            assert!(
                status.not_ready("GOAT 2 (Dev)", &app()).is_some(),
                "{source}"
            );
        }
        let no_source: PermissionStatus =
            serde_json::from_value(json!({"accessibility": true, "screen_recording": true}))
                .unwrap();
        assert_eq!(
            no_source.not_ready("GOAT 2 (Dev)", &app()).unwrap().reason,
            "computer_use_identity_unverified"
        );
    }

    #[test]
    fn off_macos_only_the_grants_count() {
        assert!(
            answer(true, true, 777)
                .not_ready("GOAT 2", &HostTcc::NotApplicable)
                .is_none()
        );
        assert_eq!(
            answer(false, true, 777)
                .not_ready("GOAT 2", &HostTcc::NotApplicable)
                .unwrap()
                .reason,
            "computer_use_permission_missing"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_host_reads_its_own_responsible_process_on_macos() {
        // A test binary is not inside a GOAT app bundle: read, but never a GOAT app.
        let host = HostTcc::current();
        assert!(
            matches!(host, HostTcc::Responsible { pid, .. } if pid > 1),
            "{host:?}"
        );
        assert!(!host.is_goat_app(), "{host:?}");
    }
    #[test]
    fn the_same_responsible_pid_is_not_enough_when_it_is_not_a_goat_app() {
        // P2 from the slice 1 closure check: driver and host share a responsible process, but
        // that process is a terminal (or the host is not in an app bundle at all).
        let status = answer(true, true, 500);
        assert!(status.host_attributed(&app()));
        assert!(!status.host_attributed(&terminal()));
        assert!(!status.host_attributed(&HostTcc::Responsible {
            pid: 500,
            bundle_id: None
        }));
        assert_eq!(
            status
                .not_ready("GOAT 2 (Dev)", &terminal())
                .unwrap()
                .reason,
            "computer_use_identity_unverified"
        );
    }

    #[test]
    fn a_driver_naming_another_responsible_bundle_is_refused() {
        let mut status = answer(true, true, 500);
        status.source.as_mut().unwrap()["responsible_bundle_id"] = json!("com.apple.Terminal");
        assert!(!status.host_attributed(&app()));
        status.source.as_mut().unwrap()["responsible_bundle_id"] = json!("si.goat.goat2.dev");
        assert!(status.host_attributed(&app()));
        status.source.as_mut().unwrap()["responsible_bundle_id"] = json!(7);
        assert!(!status.host_attributed(&app()));
    }

    #[test]
    fn only_a_main_executable_inside_an_app_bundle_has_an_app() {
        use std::path::Path;
        assert_eq!(
            enclosing_app(Path::new(
                "/Applications/GOAT 2 (Dev).app/Contents/MacOS/GOAT 2 (Dev)"
            )),
            Some("/Applications/GOAT 2 (Dev).app".into())
        );
        for exe in [
            "/usr/bin/cargo",
            "/Applications/X.app/Contents/Resources/goat2-host",
            "/opt/X.bundle/Contents/MacOS/x",
            "/MacOS/x",
        ] {
            assert_eq!(enclosing_app(Path::new(exe)), None, "{exe}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_bundle_id_is_read_from_the_app_itself() {
        let app = std::path::Path::new("/System/Applications/TextEdit.app");
        assert_eq!(read_bundle_id(app).as_deref(), Some("com.apple.TextEdit"));
        assert_eq!(
            read_bundle_id(std::path::Path::new("/nonexistent/None.app")),
            None
        );
    }
    /// A minimal app bundle, ad-hoc signed by the system codesign with `identifier`.
    #[cfg(target_os = "macos")]
    fn signed_app(dir: &std::path::Path, bundle_id: &str, identifier: &str) -> std::path::PathBuf {
        signed_app_with(dir, bundle_id, identifier, &[])
    }

    /// [signed_app] with extra executables in Contents/MacOS, added before signing (sealed).
    #[cfg(target_os = "macos")]
    fn signed_app_with(
        dir: &std::path::Path,
        bundle_id: &str,
        identifier: &str,
        extra: &[&str],
    ) -> std::path::PathBuf {
        use std::process::Command;
        let app = dir.join("Probe.app");
        let macos = app.join("Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::copy("/usr/bin/true", macos.join("Probe")).unwrap();
        for name in extra {
            std::fs::copy("/usr/bin/true", macos.join(name)).unwrap();
        }
        std::fs::write(
            app.join("Contents/Info.plist"),
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{bundle_id}</string><key>CFBundleExecutable</key><string>Probe</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>\n"
            ),
        )
        .unwrap();
        let signed = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-", "--identifier", identifier])
            .arg(&app)
            .output()
            .unwrap();
        assert!(
            signed.status.success(),
            "{}",
            String::from_utf8_lossy(&signed.stderr)
        );
        app
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_a_validly_signed_bundle_with_a_matching_identifier_is_identified() {
        assert_eq!(
            signed_bundle_id(std::path::Path::new("/System/Applications/TextEdit.app")).as_deref(),
            Some("com.apple.TextEdit")
        );
        let good = tempfile::tempdir().unwrap();
        let app = signed_app(good.path(), "si.goat.goat2.dev", "si.goat.goat2.dev");
        assert_eq!(signed_bundle_id(&app).as_deref(), Some("si.goat.goat2.dev"));

        // Editing the sealed Info.plist after signing breaks the seal: not believed.
        let plist = app.join("Contents/Info.plist");
        let text = std::fs::read_to_string(&plist).unwrap();
        std::fs::write(&plist, text.replace("si.goat.goat2.dev", "si.goat.goat2")).unwrap();
        assert_eq!(read_bundle_id(&app).as_deref(), Some("si.goat.goat2"));
        assert_eq!(
            signed_bundle_id(&app),
            None,
            "a bundle edited after signing is refused"
        );

        // Validly signed, but under another identity than the bundle id it claims.
        let other = tempfile::tempdir().unwrap();
        let app = signed_app(other.path(), "si.goat.goat2.dev", "com.example.other");
        assert_eq!(
            signed_bundle_id(&app),
            None,
            "signing identifier != bundle id is refused"
        );
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn only_the_bundles_own_main_executable_is_the_app() {
        // "Other" is sealed into the signature, so only the CFBundleExecutable rule refuses it.
        let dir = tempfile::tempdir().unwrap();
        let app = signed_app_with(
            dir.path(),
            "si.goat.goat2.dev",
            "si.goat.goat2.dev",
            &["Other"],
        );
        assert_eq!(
            signed_bundle_id(&app).as_deref(),
            Some("si.goat.goat2.dev"),
            "seal intact"
        );
        let main = app.join("Contents/MacOS/Probe");
        assert_eq!(
            bundle_id_of_main_executable(&main).as_deref(),
            Some("si.goat.goat2.dev")
        );
        let other = app.join("Contents/MacOS/Other");
        assert_eq!(bundle_id_of_main_executable(&other), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_tool_that_hangs_is_killed_and_reaped_at_the_deadline() {
        use std::time::{Duration, Instant};
        // AGENTS.md: the child proves it started (pid file) before the deadline is armed.
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let child = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("echo $$ > \"$1\"; exec /bin/sleep 30")
            .arg("sh")
            .arg(&pid_file)
            .stdin(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let started = Instant::now();
        let pid: i32 = loop {
            if let Some(pid) = std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|s| s.trim().parse().ok())
            {
                break pid;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "child never started"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(u32::try_from(pid).unwrap(), child.id());
        let armed = Instant::now();
        assert!(wait_bounded(child, Duration::from_millis(300)).is_none());
        assert!(
            armed.elapsed() < Duration::from_secs(25),
            "{:?}",
            armed.elapsed()
        );
        // Killed and reaped: the pid no longer names a process (no zombie left behind).
        // SAFETY: kill with signal 0 only checks whether the pid exists.
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            -1,
            "pid {pid} is still there"
        );

        let quick = run_bounded(
            std::process::Command::new("/bin/echo").arg("ok"),
            Duration::from_secs(20),
        )
        .expect("a quick tool returns");
        assert_eq!(String::from_utf8_lossy(&quick.stdout).trim(), "ok");
        assert!(quick.status.success());
    }
}
