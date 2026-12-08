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

/// GOAT's Apple Developer ID Team ID (pinned for GOAT 2 app bundles and atomic managed helper
/// installs).
pub const GOAT_DEVELOPER_ID_TEAM: &str = "U9ATA49N28";

/// Dev-channel GOAT bundle ids that may run ad-hoc signed during local dev/test runs when
/// [BundleTrustMode::AllowAdHocDevOnly] is active.
pub const GOAT_DEV_BUNDLE_IDS: &[&str] = &["si.goat.goat2.dev", "si.goat.goat2.dev.computer-use"];

/// Release and Nightly GOAT 2 bundle ids (GOAT 2 apps and GOAT 2 helpers).
/// These ALWAYS require Developer ID Team [GOAT_DEVELOPER_ID_TEAM] (`U9ATA49N28`).
pub const GOAT_RELEASE_OR_NIGHTLY_BUNDLE_IDS: &[&str] = &[
    "si.goat.goat2",
    "si.goat.goat2.nightly",
    "si.goat.goat2.computer-use",
    "si.goat.goat2.nightly.computer-use",
];

/// True ONLY for dev-channel GOAT bundle IDs (`si.goat.goat2.dev` and
/// `si.goat.goat2.dev.computer-use`).
pub fn is_dev_goat_bundle_id(bundle_id: &str) -> bool {
    GOAT_DEV_BUNDLE_IDS.contains(&bundle_id)
}

/// True for release and nightly GOAT 2 bundle IDs (apps and computer-use helpers).
pub fn is_release_or_nightly_goat_bundle_id(bundle_id: &str) -> bool {
    GOAT_RELEASE_OR_NIGHTLY_BUNDLE_IDS.contains(&bundle_id)
}

/// True for any known GOAT app or computer-use helper bundle ID.
pub fn is_known_goat_bundle_id(bundle_id: &str) -> bool {
    is_dev_goat_bundle_id(bundle_id) || is_release_or_nightly_goat_bundle_id(bundle_id)
}

/// Policy governing whether ad-hoc signatures are permitted for `.dev` GOAT bundles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BundleTrustMode {
    /// Strict Developer ID pinning (`U9ATA49N28`): required for ALL release/nightly bundles and
    /// for dev signed mode (when the enclosing host app is Developer ID signed with `U9ATA49N28`
    /// or when strict verification is explicitly requested). Refuses all ad-hoc bundles.
    StrictTeamPin,
    /// Local ad-hoc dev/test mode: permits ad-hoc (`team_id: None`) ONLY for `.dev` bundle IDs
    /// ([is_dev_goat_bundle_id]). NEVER permits unsigned bundles, wrong Team IDs, or ad-hoc
    /// release/nightly bundles.
    AllowAdHocDevOnly,
}

/// Reason a GOAT code signature failed trust policy evaluation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignatureRefusal {
    #[error("invalid or missing CDHash in code signature")]
    InvalidCdHash,
    #[error("bundle identifier mismatch (expected '{expected}', got '{actual}')")]
    BundleIdMismatch { expected: String, actual: String },
    #[error("unrecognized GOAT bundle identifier '{bundle_id}'")]
    UnknownGoatBundleId { bundle_id: String },
    #[error(
        "bundle '{bundle_id}' is ad-hoc signed, but Developer ID team {GOAT_DEVELOPER_ID_TEAM} is required"
    )]
    MissingTeamId { bundle_id: String },
    #[error("bundle '{bundle_id}' is signed by team '{actual}', expected '{expected}'")]
    TeamIdMismatch {
        expected: String,
        actual: String,
        bundle_id: String,
    },
    #[error(
        "cannot build macOS designated requirement for team '{team_id}' and bundle '{bundle_id}'"
    )]
    InvalidRequirement { team_id: String, bundle_id: String },
}

/// Derives the bundle trust mode for helpers/children inside an enclosing GOAT app bundle:
/// - Release/nightly enclosing apps ALWAYS require [BundleTrustMode::StrictTeamPin].
/// - Dev enclosing apps signed with Developer ID (`team_id.is_some()`, "dev signed mode") ALWAYS
///   require [BundleTrustMode::StrictTeamPin], refusing ad-hoc helpers.
/// - Unreadable/missing enclosing signatures fail closed to [BundleTrustMode::StrictTeamPin].
/// - Only an ad-hoc signed `.dev` enclosing app (`is_dev_goat_bundle_id` + `team_id.is_none()`)
///   uses [BundleTrustMode::AllowAdHocDevOnly].
pub fn mode_for_enclosing_app(enclosing_sig: Option<&CodeSignatureInfo>) -> BundleTrustMode {
    match enclosing_sig {
        Some(sig) if is_dev_goat_bundle_id(&sig.bundle_id) && sig.team_id.is_none() => {
            BundleTrustMode::AllowAdHocDevOnly
        }
        _ => BundleTrustMode::StrictTeamPin,
    }
}

/// Pure cross-platform policy check for a GOAT app or helper code signature:
/// - Release and nightly GOAT bundles ALWAYS require `team_id == Some("U9ATA49N28")` (even under
///   [BundleTrustMode::AllowAdHocDevOnly]).
/// - Dev GOAT bundles (`si.goat.goat2.dev`, `si.goat.goat2.dev.computer-use`):
///   - If `team_id` is `Some(team)`, `team` MUST equal `U9ATA49N28` (arbitrary third-party teams
///     are always refused).
///   - If `team_id` is `None` (ad-hoc), refused under [BundleTrustMode::StrictTeamPin] and
///     allowed ONLY under [BundleTrustMode::AllowAdHocDevOnly].
/// - Unknown bundle IDs and invalid CDHashes are always refused.
pub fn evaluate_goat_signature(
    info: &CodeSignatureInfo,
    expected_bundle_id: Option<&str>,
    mode: BundleTrustMode,
) -> Result<(), SignatureRefusal> {
    required_goat_requirement(info, expected_bundle_id, mode).map(|_| ())
}

/// Evaluates [evaluate_goat_signature] and returns the macOS `-R=` designated requirement string
/// that MUST be verified when Team ID pinning applies, or `Ok(None)` ONLY when
/// `mode == BundleTrustMode::AllowAdHocDevOnly && is_dev_goat_bundle_id(&info.bundle_id) && info.team_id.is_none()`.
pub fn required_goat_requirement(
    info: &CodeSignatureInfo,
    expected_bundle_id: Option<&str>,
    mode: BundleTrustMode,
) -> Result<Option<String>, SignatureRefusal> {
    if !is_valid_cdhash(&info.cdhash) {
        return Err(SignatureRefusal::InvalidCdHash);
    }
    if let Some(expected) = expected_bundle_id
        && info.bundle_id != expected
    {
        return Err(SignatureRefusal::BundleIdMismatch {
            expected: expected.to_owned(),
            actual: info.bundle_id.clone(),
        });
    }
    let require_team = |team_opt: Option<&str>| -> Result<Option<String>, SignatureRefusal> {
        match team_opt {
            Some(team) if team == GOAT_DEVELOPER_ID_TEAM => {
                let req = team_requirement(team, &info.bundle_id).ok_or_else(|| {
                    SignatureRefusal::InvalidRequirement {
                        team_id: team.to_owned(),
                        bundle_id: info.bundle_id.clone(),
                    }
                })?;
                Ok(Some(req))
            }
            Some(other) => Err(SignatureRefusal::TeamIdMismatch {
                expected: GOAT_DEVELOPER_ID_TEAM.to_owned(),
                actual: other.to_owned(),
                bundle_id: info.bundle_id.clone(),
            }),
            None => Err(SignatureRefusal::MissingTeamId {
                bundle_id: info.bundle_id.clone(),
            }),
        }
    };

    if is_release_or_nightly_goat_bundle_id(&info.bundle_id) {
        return require_team(info.team_id.as_deref());
    }
    if is_dev_goat_bundle_id(&info.bundle_id) {
        return match info.team_id.as_deref() {
            Some(_) => require_team(info.team_id.as_deref()),
            None => match mode {
                BundleTrustMode::StrictTeamPin => Err(SignatureRefusal::MissingTeamId {
                    bundle_id: info.bundle_id.clone(),
                }),
                BundleTrustMode::AllowAdHocDevOnly => Ok(None),
            },
        };
    }
    Err(SignatureRefusal::UnknownGoatBundleId {
        bundle_id: info.bundle_id.clone(),
    })
}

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
    /// id + Developer ID Team ID the host itself read from that process's app bundle, accepted
    /// only when the bundle's code signature verifies, its signing identifier is that bundle id,
    /// and GOAT's Team-ID pin policy passes ([signed_bundle_info]; None for a bare binary, an
    /// unreadable bundle or a broken / mismatched / untrusted signature). Grants count only when
    /// this bundle is a GOAT app ([GOAT_APP_BUNDLE_IDS]) satisfying the Team-ID pin and the driver
    /// reports this same responsible pid.
    Responsible {
        pid: u32,
        bundle_id: Option<String>,
        team_id: Option<String>,
    },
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
                Ok(pid) if pid > 1 => {
                    let sig = executable_of(pid).and_then(|exe| signature_of_main_executable(&exe));
                    HostTcc::Responsible {
                        pid,
                        bundle_id: sig.as_ref().map(|s| s.bundle_id.clone()),
                        team_id: sig.and_then(|s| s.team_id),
                    }
                }
                _ => HostTcc::Unknown,
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            HostTcc::NotApplicable
        }
    }
}

/// True when `helper_bundle_id` belongs to the same release channel as `app_bundle_id`
/// (prevents a release/nightly app from accepting a `.dev` helper even if Developer ID signed).
pub fn helper_matches_app_channel(app_bundle_id: &str, helper_bundle_id: &str) -> bool {
    match app_bundle_id {
        "si.goat.goat2" => helper_bundle_id == "si.goat.goat2.computer-use",
        "si.goat.goat2.nightly" => helper_bundle_id == "si.goat.goat2.nightly.computer-use",
        "si.goat.goat2.dev" => helper_bundle_id == "si.goat.goat2.dev.computer-use",
        _ => false,
    }
}

/// Evaluates GOAT's Team-ID trust policy on a `(bundle_id, team_id)` pair without requiring a
/// synthetic CDHash. Used by [HostTcc::is_goat_app_with_mode] and [evaluate_goat_signature].
pub fn evaluate_goat_identity(
    bundle_id: &str,
    team_id: Option<&str>,
    mode: BundleTrustMode,
) -> Result<Option<String>, SignatureRefusal> {
    if is_release_or_nightly_goat_bundle_id(bundle_id) {
        return match team_id {
            Some(GOAT_DEVELOPER_ID_TEAM) => team_requirement(GOAT_DEVELOPER_ID_TEAM, bundle_id)
                .map(Some)
                .ok_or_else(|| SignatureRefusal::InvalidRequirement {
                    team_id: GOAT_DEVELOPER_ID_TEAM.to_owned(),
                    bundle_id: bundle_id.to_owned(),
                }),
            Some(other) => Err(SignatureRefusal::TeamIdMismatch {
                expected: GOAT_DEVELOPER_ID_TEAM.to_owned(),
                actual: other.to_owned(),
                bundle_id: bundle_id.to_owned(),
            }),
            None => Err(SignatureRefusal::MissingTeamId {
                bundle_id: bundle_id.to_owned(),
            }),
        };
    }
    if is_dev_goat_bundle_id(bundle_id) {
        return match team_id {
            Some(GOAT_DEVELOPER_ID_TEAM) => team_requirement(GOAT_DEVELOPER_ID_TEAM, bundle_id)
                .map(Some)
                .ok_or_else(|| SignatureRefusal::InvalidRequirement {
                    team_id: GOAT_DEVELOPER_ID_TEAM.to_owned(),
                    bundle_id: bundle_id.to_owned(),
                }),
            Some(other) => Err(SignatureRefusal::TeamIdMismatch {
                expected: GOAT_DEVELOPER_ID_TEAM.to_owned(),
                actual: other.to_owned(),
                bundle_id: bundle_id.to_owned(),
            }),
            None => match mode {
                BundleTrustMode::StrictTeamPin => Err(SignatureRefusal::MissingTeamId {
                    bundle_id: bundle_id.to_owned(),
                }),
                BundleTrustMode::AllowAdHocDevOnly => Ok(None),
            },
        };
    }
    Err(SignatureRefusal::UnknownGoatBundleId {
        bundle_id: bundle_id.to_owned(),
    })
}

impl HostTcc {
    /// Developer ID Team ID of the host's responsible bundle, if signed with one.
    pub fn team_id(&self) -> Option<&str> {
        match self {
            HostTcc::Responsible { team_id, .. } => team_id.as_deref(),
            _ => None,
        }
    }

    /// True when the host's responsible bundle is signed by GOAT's Developer ID Team (`U9ATA49N28`).
    pub fn is_team_signed(&self) -> bool {
        self.team_id() == Some(GOAT_DEVELOPER_ID_TEAM)
    }

    /// The trust mode derived from this host's own responsible bundle: ad-hoc dev only for an
    /// ad-hoc `.dev` app; strict Team-ID pin for Developer ID signed apps (including dev signed
    /// mode) and all release/nightly apps.
    pub fn trust_mode(&self) -> BundleTrustMode {
        match self {
            HostTcc::Responsible {
                bundle_id: Some(id),
                team_id: None,
                ..
            } if is_dev_goat_bundle_id(id) => BundleTrustMode::AllowAdHocDevOnly,
            _ => BundleTrustMode::StrictTeamPin,
        }
    }

    /// True when the responsible process is a GOAT app the host itself identified and its Team ID
    /// satisfies the GOAT signing policy (release/nightly ALWAYS require `U9ATA49N28`; `.dev`
    /// allows `U9ATA49N28` or ad-hoc and refuses arbitrary third-party teams).
    pub fn is_goat_app(&self) -> bool {
        self.is_goat_app_with_mode(BundleTrustMode::AllowAdHocDevOnly)
    }

    /// Like [HostTcc::is_goat_app], under an explicit [BundleTrustMode] (pass
    /// [BundleTrustMode::StrictTeamPin] to refuse ad-hoc `.dev` hosts too).
    pub fn is_goat_app_with_mode(&self, mode: BundleTrustMode) -> bool {
        let HostTcc::Responsible {
            bundle_id: Some(id),
            team_id,
            ..
        } = self
        else {
            return false;
        };
        if !GOAT_APP_BUNDLE_IDS.contains(&id.as_str()) {
            return false;
        }
        evaluate_goat_identity(id, team_id.as_deref(), mode).is_ok()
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
pub fn run_bounded(
    command: &mut std::process::Command,
    timeout: std::time::Duration,
) -> Option<std::process::Output> {
    let out = CaptureFile::new("out")?;
    let err = CaptureFile::new("err")?;
    command
        .stdin(std::process::Stdio::null())
        .stdout(out.file.try_clone().ok()?)
        .stderr(err.file.try_clone().ok()?);
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard); the bounded
    // wait runs outside it.
    let child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()).ok()?;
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

/// Verified code signature of a running main executable's enclosing app bundle: `exe` must be
/// the bundle's own CFBundleExecutable (another file in Contents/MacOS is not the app), and the
/// bundle must pass [signed_bundle_info] (enforcing Team ID `U9ATA49N28` for all GOAT
/// release/nightly bundles and rejecting arbitrary third-party teams on dev bundles).
#[cfg(target_os = "macos")]
pub fn signature_of_main_executable(exe: &std::path::Path) -> Option<CodeSignatureInfo> {
    let app = enclosing_app(exe)?;
    let main = plist_value(&app, "CFBundleExecutable")?;
    if exe.file_name()? != std::ffi::OsStr::new(&main) {
        return None;
    }
    signed_bundle_info(&app, BundleTrustMode::AllowAdHocDevOnly)
}

/// The GOAT-checkable bundle id for a running main executable: `exe` must be the bundle's own
/// CFBundleExecutable (another file in Contents/MacOS is not the app), and the bundle must pass
/// [signed_bundle_id].
#[cfg(target_os = "macos")]
pub fn bundle_id_of_main_executable(exe: &std::path::Path) -> Option<String> {
    signature_of_main_executable(exe).map(|info| info.bundle_id)
}

/// Verifies a GOAT app or computer-use helper bundle against GOAT's Team-ID pin policy:
/// - Reads `CodeSignatureInfo` (`CFBundleIdentifier == Identifier`, valid `CDHash`, `TeamIdentifier`).
/// - Evaluates [required_goat_requirement] under `mode`.
/// - Whenever Team ID `U9ATA49N28` is required (ALL release/nightly bundles, dev signed mode, or
///   any bundle carrying a Team ID), enforces [verify_signed_bundle] with strict deep seal and
///   `-R=` designated requirement (`anchor apple generic and certificate leaf[subject.OU] =
///   "U9ATA49N28" and identifier "<bundle_id>"`).
/// - Falls back to strict deep seal without `-R=` ONLY when `mode == AllowAdHocDevOnly &&
///   is_dev_goat_bundle_id(&info.bundle_id) && info.team_id.is_none()`.
#[cfg(target_os = "macos")]
pub fn verify_goat_bundle(
    app: &std::path::Path,
    expected_bundle_id: Option<&str>,
    mode: BundleTrustMode,
) -> Option<CodeSignatureInfo> {
    let info = read_code_signature(app)?;
    let requirement = required_goat_requirement(&info, expected_bundle_id, mode).ok()?;
    verify_bundle_signature_strict_deep(app, requirement.as_deref()).then_some(info)
}

/// Verifies an app bundle and returns its [CodeSignatureInfo] (at most 2 `codesign` calls).
/// For known GOAT bundle IDs, enforces [required_goat_requirement] under `mode` (always pinning
/// Developer ID Team `U9ATA49N28` for release/nightly bundles and refusing arbitrary third-party
/// teams on dev bundles) with `--verify --strict` (without `--deep`, keeping host app checks
/// bounded within [TOOL_TIMEOUT] on large Electron bundles; helpers use [verify_goat_bundle]
/// with `--deep`).
#[cfg(target_os = "macos")]
pub fn signed_bundle_info(
    app: &std::path::Path,
    mode: BundleTrustMode,
) -> Option<CodeSignatureInfo> {
    let info = read_code_signature(app)?;
    if is_known_goat_bundle_id(&info.bundle_id) {
        let requirement = required_goat_requirement(&info, Some(&info.bundle_id), mode).ok()?;
        return verify_bundle_signature_strict(app, requirement.as_deref()).then_some(info);
    }
    verify_bundle_signature_strict(app, None).then_some(info)
}

/// The bundle id of a validly signed app bundle under [BundleTrustMode::AllowAdHocDevOnly]:
/// GOAT release/nightly bundles ALWAYS require Developer ID Team `U9ATA49N28`, strict deep seal
/// and the `-R=` designated requirement; GOAT dev bundles signed with a Team ID MUST be `U9ATA49N28`
/// and pass `-R=`; ad-hoc dev bundles pass strict deep seal only.
#[cfg(target_os = "macos")]
pub fn signed_bundle_id(app: &std::path::Path) -> Option<String> {
    signed_bundle_id_with_mode(app, BundleTrustMode::AllowAdHocDevOnly)
}

/// Like [signed_bundle_id], under an explicit [BundleTrustMode].
#[cfg(target_os = "macos")]
pub fn signed_bundle_id_with_mode(app: &std::path::Path, mode: BundleTrustMode) -> Option<String> {
    signed_bundle_info(app, mode).map(|info| info.bundle_id)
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

/// Verifies an app bundle's cryptographic seal strictly (`--verify --strict`, without `--deep`),
/// optionally enforcing a macOS designated requirement (`-R=<requirement>`). Used for large host
/// Electron bundles where `--deep` can exceed [TOOL_TIMEOUT].
#[cfg(target_os = "macos")]
pub fn verify_bundle_signature_strict(app: &std::path::Path, requirement: Option<&str>) -> bool {
    let mut cmd = std::process::Command::new("/usr/bin/codesign");
    cmd.args(["--verify", "--strict"]);
    if let Some(req) = requirement {
        cmd.arg(format!("-R={req}"));
    }
    cmd.arg(app);
    run_bounded(&mut cmd, TOOL_TIMEOUT).is_some_and(|out| out.status.success())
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

/// CFBundleDisplayName (falling back to CFBundleName) of an app bundle (`DF-703`).
/// Uses macOS `plutil` (strictly requiring a string JSON value, handling both binary and XML
/// plists) and falls back to strict XML `Info.plist` parsing so cross-platform tests work
/// deterministically.
pub fn read_bundle_display_name(app: &std::path::Path) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        if let Some(name) = plist_string_value(app, "CFBundleDisplayName")
            .or_else(|| plist_string_value(app, "CFBundleName"))
        {
            return Some(name);
        }
    }
    let plist_path = app.join("Contents").join("Info.plist");
    let xml = std::fs::read_to_string(plist_path).ok()?;
    parse_plist_xml_string(&xml, "CFBundleDisplayName")
        .or_else(|| parse_plist_xml_string(&xml, "CFBundleName"))
}

fn parse_plist_xml_string(xml: &str, key: &str) -> Option<String> {
    let needle = format!("<key>{key}</key>");
    let start = xml.find(&needle)? + needle.len();
    let rest = &xml[start..];
    // Require the immediately adjacent value element to be `<string>...</string>` so empty
    // `<string/>` or non-string values (`<true/>`, `<dict>`, etc.) never bleed into sibling keys.
    let after_open = rest.trim_start().strip_prefix("<string>")?;
    let str_close = after_open.find("</string>")?;
    let value = after_open[..str_close].trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// Converts a bundle `CFBundleDisplayName` into a safe single-component `<DisplayName>.app`
/// directory name, rejecting path separators, parent traversal, hidden dotfiles, or control chars.
pub fn sanitize_helper_app_dir_name(display_name: &str) -> Option<String> {
    let trimmed = display_name.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.chars().any(|c| c.is_control())
    {
        return None;
    }
    let has_app_ext = trimmed
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("app"));
    if has_app_ext {
        let stem = &trimmed[..trimmed.len() - 4];
        if stem.trim().is_empty() {
            return None;
        }
        Some(trimmed.to_owned())
    } else {
        Some(format!("{trimmed}.app"))
    }
}

/// One strictly-typed string value of an app bundle's Info.plist (`plutil -extract <key> json`),
/// rejecting non-string values such as booleans, numbers, arrays, or dicts.
#[cfg(target_os = "macos")]
fn plist_string_value(app: &std::path::Path, key: &str) -> Option<String> {
    let out = run_bounded(
        std::process::Command::new("/usr/bin/plutil")
            .args(["-extract", key, "json", "-o", "-"])
            .arg(app.join("Contents").join("Info.plist")),
        TOOL_TIMEOUT,
    )?;
    if !out.status.success() {
        return None;
    }
    let parsed: Value = serde_json::from_slice(&out.stdout).ok()?;
    let value = parsed.as_str()?.trim();
    (!value.is_empty()).then(|| value.to_owned())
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

pub const ENFORCE_GATEKEEPER_ENV: &str = "GOAT2_CUA_ENFORCE_GATEKEEPER";
pub const AUTOMATION_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Automation";
pub const AUTOMATION_SETTINGS_PANE: &str = "Automation";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GatekeeperPolicy {
    Advisory,
    EnforceRelease,
}
impl GatekeeperPolicy {
    pub fn from_env() -> Self {
        if std::env::var(ENFORCE_GATEKEEPER_ENV).ok().is_some_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        }) {
            Self::EnforceRelease
        } else {
            Self::Advisory
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatekeeperAssessment {
    Accepted {
        source: Option<String>,
    },
    SkippedAdHocDev,
    /// Non-blocking advisory for locally Developer ID-signed unnotarized bundles under
    /// [GatekeeperPolicy::Advisory] (or `.dev` bundles). Kept distinct from hard `Rejected`.
    Advisory {
        reason: String,
    },
    Rejected {
        reason: String,
    },
    Unavailable {
        reason: String,
    },
}
impl GatekeeperAssessment {
    pub fn is_blocking(&self, bundle_id: &str, policy: GatekeeperPolicy) -> bool {
        policy == GatekeeperPolicy::EnforceRelease
            && is_release_or_nightly_goat_bundle_id(bundle_id)
            && matches!(self, Self::Rejected { .. })
    }
    pub fn diagnostic_note(&self, bundle_id: &str) -> Option<String> {
        match self {
            Self::Advisory { reason } => Some(format!(
                "Gatekeeper advisory (local Developer ID unnotarized) for {bundle_id}: {}",
                reason.split_whitespace().collect::<Vec<_>>().join(" ")
            )),
            Self::Rejected { reason } => Some(format!(
                "Gatekeeper rejected {bundle_id}: {}",
                reason.split_whitespace().collect::<Vec<_>>().join(" ")
            )),
            _ => None,
        }
    }
    /// Separates non-blocking local Developer ID unnotarized diagnostics into
    /// [GatekeeperAssessment::Advisory] when `policy` does not enforce notarization for this
    /// bundle (`DF-701`).
    pub fn classify_for_policy(self, info: &CodeSignatureInfo, policy: GatekeeperPolicy) -> Self {
        match self {
            Self::Rejected { reason }
                if info.team_id.as_deref() == Some(GOAT_DEVELOPER_ID_TEAM)
                    && reason.to_ascii_lowercase().contains("unnotarized")
                    && (policy == GatekeeperPolicy::Advisory
                        || is_dev_goat_bundle_id(&info.bundle_id)) =>
            {
                Self::Advisory { reason }
            }
            other => other,
        }
    }
}
pub fn parse_spctl_assessment(stdout: &str, stderr: &str, success: bool) -> GatekeeperAssessment {
    let lines: Vec<&str> = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if success {
        GatekeeperAssessment::Accepted {
            source: lines
                .into_iter()
                .filter_map(|line| line.strip_prefix("source="))
                .next()
                .map(str::to_owned),
        }
    } else {
        let reason = if lines.is_empty() {
            "assessment failed".to_owned()
        } else {
            lines.into_iter().take(3).collect::<Vec<_>>().join(" ")
        };
        GatekeeperAssessment::Rejected { reason }
    }
}

/// Process-local cache for `spctl` Gatekeeper assessments keyed by `(cdhash, policy)` plus
/// once-per-`(cdhash, process)` warning deduplication (`DF-102`).
#[derive(Debug, Default)]
pub struct SpctlAssessmentCache {
    entries: std::collections::HashMap<(String, GatekeeperPolicy), GatekeeperAssessment>,
    warned: std::collections::HashSet<(String, u32)>,
}

impl SpctlAssessmentCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, cdhash: &str, policy: GatekeeperPolicy) -> Option<GatekeeperAssessment> {
        self.entries.get(&(cdhash.to_owned(), policy)).cloned()
    }

    pub fn insert(
        &mut self,
        cdhash: &str,
        policy: GatekeeperPolicy,
        assessment: GatekeeperAssessment,
    ) {
        if !matches!(assessment, GatekeeperAssessment::Unavailable { .. })
            && is_valid_cdhash(cdhash)
        {
            if self.entries.len() >= 128 {
                self.entries.clear();
            }
            self.entries.insert((cdhash.to_owned(), policy), assessment);
        }
    }

    /// Returns a cached definitive assessment for `(cdhash, policy)` or runs `assess` once.
    pub fn get_or_assess<F>(
        &mut self,
        cdhash: &str,
        policy: GatekeeperPolicy,
        assess: F,
    ) -> GatekeeperAssessment
    where
        F: FnOnce() -> GatekeeperAssessment,
    {
        if let Some(cached) = self.get(cdhash, policy) {
            return cached;
        }
        let result = assess();
        self.insert(cdhash, policy, result.clone());
        result
    }

    /// Returns `true` only on the first call for `(cdhash, pid)` in this process.
    pub fn record_warn_once(&mut self, cdhash: &str, pid: u32) -> bool {
        if self.warned.len() >= 256 {
            self.warned.clear();
        }
        self.warned.insert((cdhash.to_owned(), pid))
    }
}

static SPCTL_CACHE: std::sync::LazyLock<std::sync::Mutex<SpctlAssessmentCache>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(SpctlAssessmentCache::new()));

/// Rate-limits Gatekeeper rejection/advisory logs to once per `(cdhash, process)` (`DF-102`).
pub fn should_log_gatekeeper_warning(cdhash: &str) -> bool {
    let mut cache = SPCTL_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.record_warn_once(cdhash, std::process::id())
}

pub fn assess_gatekeeper(
    app: &std::path::Path,
    info: &CodeSignatureInfo,
    mode: BundleTrustMode,
) -> GatekeeperAssessment {
    assess_gatekeeper_with_policy(app, info, mode, GatekeeperPolicy::from_env())
}

pub fn assess_gatekeeper_with_policy(
    app: &std::path::Path,
    info: &CodeSignatureInfo,
    mode: BundleTrustMode,
    policy: GatekeeperPolicy,
) -> GatekeeperAssessment {
    if mode == BundleTrustMode::AllowAdHocDevOnly
        && is_dev_goat_bundle_id(&info.bundle_id)
        && info.team_id.is_none()
    {
        return GatekeeperAssessment::SkippedAdHocDev;
    }
    if is_valid_cdhash(&info.cdhash) {
        let cached = SPCTL_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&info.cdhash, policy);
        if let Some(hit) = cached {
            return hit;
        }
    }
    #[cfg(target_os = "macos")]
    let raw = match run_bounded(
        std::process::Command::new("/usr/sbin/spctl")
            .args(["--assess", "--type", "execute", "--verbose=4"])
            .arg(app),
        TOOL_TIMEOUT,
    ) {
        Some(out) => parse_spctl_assessment(
            &String::from_utf8_lossy(&out.stdout),
            &String::from_utf8_lossy(&out.stderr),
            out.status.success(),
        ),
        None => GatekeeperAssessment::Unavailable {
            reason: "spctl timed out or could not start".into(),
        },
    };
    #[cfg(not(target_os = "macos"))]
    let raw = {
        let _ = app;
        GatekeeperAssessment::Unavailable {
            reason: "Gatekeeper assessment is macOS only".into(),
        }
    };
    let assessment = raw.classify_for_policy(info, policy);
    SPCTL_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(&info.cdhash, policy, assessment.clone());
    assessment
}
pub fn read_bundle_short_version(app: &std::path::Path) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        plist_value(app, "CFBundleShortVersionString")
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationGrantStatus {
    Granted,
    Denied,
    NotDetermined,
    AppNotRunning,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationTargetStatus {
    pub bundle_id: String,
    pub status: AutomationGrantStatus,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationDiagnostics {
    pub status: AutomationGrantStatus,
    #[serde(default)]
    pub targets: Vec<AutomationTargetStatus>,
    #[serde(default = "default_automation_pane")]
    pub settings_pane: String,
    #[serde(default = "default_automation_url")]
    pub settings_url: String,
}
fn default_automation_pane() -> String {
    AUTOMATION_SETTINGS_PANE.into()
}
fn default_automation_url() -> String {
    AUTOMATION_SETTINGS_URL.into()
}
impl Default for AutomationDiagnostics {
    fn default() -> Self {
        Self {
            status: AutomationGrantStatus::Unknown,
            targets: Vec::new(),
            settings_pane: default_automation_pane(),
            settings_url: default_automation_url(),
        }
    }
}
impl AutomationDiagnostics {
    pub fn from_targets(targets: Vec<AutomationTargetStatus>) -> Self {
        use AutomationGrantStatus::*;
        let status = [Denied, Granted, NotDetermined, AppNotRunning]
            .into_iter()
            .find(|s| targets.iter().any(|t| t.status == *s))
            .unwrap_or(Unknown);
        Self {
            status,
            targets,
            ..Self::default()
        }
    }
    pub fn diagnostic_note(&self, app_name: &str) -> Option<String> {
        if self.status != AutomationGrantStatus::Denied {
            return None;
        }
        let ids = self
            .targets
            .iter()
            .filter(|t| t.status == AutomationGrantStatus::Denied)
            .map(|t| t.bundle_id.as_str())
            .collect::<Vec<_>>();
        let targets = if ids.is_empty() {
            String::new()
        } else {
            format!(" for {}", ids.join(", "))
        };
        Some(format!(
            "Allow {app_name} automation{targets} in System Settings > Privacy & Security > Automation."
        ))
    }
}
pub fn automation_status_from_osstatus(code: i32) -> AutomationGrantStatus {
    match code {
        0 => AutomationGrantStatus::Granted,
        -1743 => AutomationGrantStatus::Denied,
        -1744 => AutomationGrantStatus::NotDetermined,
        -600 => AutomationGrantStatus::AppNotRunning,
        _ => AutomationGrantStatus::Unknown,
    }
}
pub fn probe_automation_tcc(target_bundle_id: &str) -> AutomationGrantStatus {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::c_void;
        #[repr(C)]
        struct AEDesc {
            descriptor_type: u32,
            data_handle: *mut c_void,
        }
        #[link(name = "CoreServices", kind = "framework")]
        unsafe extern "C" {
            fn AECreateDesc(kind: u32, data: *const c_void, size: isize, desc: *mut AEDesc) -> i32;
            fn AEDisposeDesc(desc: *mut AEDesc) -> i32;
            fn AEDeterminePermissionToAutomateTarget(
                target: *const AEDesc,
                event_class: u32,
                event_id: u32,
                ask: u8,
            ) -> i32;
        }
        if target_bundle_id.is_empty() || !target_bundle_id.is_ascii() {
            return AutomationGrantStatus::Unknown;
        }
        let bytes = target_bundle_id.as_bytes();
        let mut desc = AEDesc {
            descriptor_type: 0,
            data_handle: std::ptr::null_mut(),
        };
        // AEDesc is initialized by AECreateDesc and disposed exactly once on success.
        unsafe {
            if AECreateDesc(
                0x62756e64,
                bytes.as_ptr().cast(),
                bytes.len() as isize,
                &mut desc,
            ) != 0
            {
                return AutomationGrantStatus::Unknown;
            }
            let result = AEDeterminePermissionToAutomateTarget(&desc, 0x2a2a2a2a, 0x2a2a2a2a, 0);
            AEDisposeDesc(&mut desc);
            automation_status_from_osstatus(result)
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = target_bundle_id;
        AutomationGrantStatus::Unknown
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionDiagnostics {
    pub accessibility: bool,
    pub screen_recording: bool,
    pub automation: AutomationDiagnostics,
    pub gatekeeper: Option<GatekeeperAssessment>,
}

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    /// CoreGraphics read-only preflight for Input Monitoring (`ListenEvent` TCC service).
    /// Never raises a system permission prompt.
    fn CGPreflightListenEventAccess() -> bool;
}

/// Whether macOS Input Monitoring (`CGPreflightListenEventAccess`) is granted to this process.
/// Read-only preflight that never prompts; returns `true` on non-macOS platforms.
pub fn input_monitoring_granted() -> bool {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: read-only TCC preflight query with no arguments; never prompts.
        unsafe { CGPreflightListenEventAccess() }
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Non-blocking guidance surfaced when macOS Input Monitoring is missing (physical Esc tap needs it).
pub fn input_monitoring_warning(app_name: &str) -> String {
    format!(
        "Physical Esc emergency stop needs Input Monitoring: open System Settings > Privacy & Security > Input Monitoring and turn on {app_name}."
    )
}
#[derive(Debug, Clone, Deserialize)]
struct RawPermissionStatus {
    #[serde(default)]
    accessibility: Option<bool>,
    #[serde(default)]
    screen_recording: Option<bool>,
    #[serde(default)]
    automation: Option<AutomationDiagnostics>,
    #[serde(default, alias = "inputMonitoring")]
    input_monitoring: Option<bool>,
    #[serde(default)]
    source: Option<Value>,
    // Windows `check_permissions` fields (`goat-cu` `platform-windows`):
    #[serde(default)]
    elevated: Option<bool>,
    #[serde(default, alias = "helperElevated")]
    helper_elevated: Option<bool>,
    #[serde(default)]
    integrity_level: Option<String>,
    #[serde(default)]
    integrity_level_rid: Option<u32>,
    #[serde(default)]
    uia: Option<bool>,
    #[serde(default)]
    post_message: Option<bool>,
    #[serde(default, alias = "inputDesktop")]
    input_desktop: Option<String>,
    #[serde(default, alias = "connectState")]
    connect_state: Option<String>,
    #[serde(default, alias = "interactiveSession")]
    session_interactive: Option<bool>,
    // Linux `check_permissions` fields (`goat-cu` `platform-linux`):
    #[serde(default)]
    x11: Option<bool>,
    #[serde(default)]
    wayland: Option<bool>,
    #[serde(default)]
    wayland_enabled: Option<bool>,
    #[serde(default)]
    atspi: Option<bool>,
    #[serde(default)]
    atspi_bus_address: Option<String>,
    #[serde(default)]
    toolkit_accessibility: Option<bool>,
    #[serde(default)]
    accessibility_enabled_env: Option<String>,
    #[serde(default)]
    dbus_session_bus_address: Option<String>,
    #[serde(default)]
    xsend_event: Option<bool>,
    #[serde(default)]
    portal_capture: Option<bool>,
}

/// Windows-specific fields reported by `goat-cu`'s `check_permissions` (`platform-windows`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowsPermissionStatus {
    pub elevated: Option<bool>,
    pub helper_elevated: Option<bool>,
    pub integrity_level: Option<String>,
    pub integrity_level_rid: Option<u32>,
    pub uia: Option<bool>,
    pub post_message: Option<bool>,
    pub input_desktop: Option<String>,
    pub connect_state: Option<String>,
    pub session_interactive: Option<bool>,
}

/// Linux-specific fields reported by `goat-cu`'s `check_permissions` (`platform-linux`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinuxPermissionStatus {
    pub x11: Option<bool>,
    pub wayland: Option<bool>,
    pub wayland_enabled: Option<bool>,
    pub atspi: Option<bool>,
    pub atspi_bus_address: Option<String>,
    pub toolkit_accessibility: Option<bool>,
    pub accessibility_enabled_env: Option<String>,
    pub dbus_session_bus_address: Option<String>,
    pub xsend_event: Option<bool>,
    pub portal_capture: Option<bool>,
}

/// The driver's `check_permissions` structuredContent (macOS TCC grants, Windows integrity/UIA
/// status, and Linux X11/Wayland/AT-SPI/portal status).
#[derive(Debug, Clone, Deserialize)]
#[serde(from = "RawPermissionStatus")]
pub struct PermissionStatus {
    pub accessibility: bool,
    pub screen_recording: bool,
    /// Explicit macOS `accessibility` value when reported by the driver (`None` on Windows/Linux).
    pub accessibility_grant: Option<bool>,
    /// Explicit macOS `screen_recording` value when reported by the driver (`None` on Windows/Linux).
    pub screen_recording_grant: Option<bool>,
    pub automation: Option<AutomationDiagnostics>,
    /// Optional Input Monitoring grant status (non-blocking; used for physical Esc emergency stop).
    pub input_monitoring: Option<bool>,
    /// Who the grants belong to (`attribution`, `embedded`, responsible process).
    pub source: Option<Value>,
    /// Populated when the driver answered with Windows `check_permissions` fields.
    pub windows: Option<Box<WindowsPermissionStatus>>,
    /// Populated when the driver answered with Linux `check_permissions` fields.
    pub linux: Option<Box<LinuxPermissionStatus>>,
    /// The helper service the driver ran under (G36), from its hello; None for a driver the
    /// host started directly. Set by the host, never read from the driver's answer.
    pub helper: Option<super::driver::HelperHello>,
}

impl From<RawPermissionStatus> for PermissionStatus {
    fn from(raw: RawPermissionStatus) -> Self {
        let has_windows = raw.elevated.is_some()
            || raw.helper_elevated.is_some()
            || raw.integrity_level.is_some()
            || raw.integrity_level_rid.is_some()
            || raw.uia.is_some()
            || raw.post_message.is_some()
            || raw.input_desktop.is_some()
            || raw.connect_state.is_some()
            || raw.session_interactive.is_some();
        let has_linux = raw.x11.is_some()
            || raw.wayland.is_some()
            || raw.wayland_enabled.is_some()
            || raw.atspi.is_some()
            || raw.atspi_bus_address.is_some()
            || raw.toolkit_accessibility.is_some()
            || raw.accessibility_enabled_env.is_some()
            || raw.dbus_session_bus_address.is_some()
            || raw.xsend_event.is_some()
            || raw.portal_capture.is_some();
        let windows = has_windows.then(|| {
            Box::new(WindowsPermissionStatus {
                elevated: raw.elevated,
                helper_elevated: raw.helper_elevated,
                integrity_level: raw.integrity_level,
                integrity_level_rid: raw.integrity_level_rid,
                uia: raw.uia,
                post_message: raw.post_message,
                input_desktop: raw.input_desktop,
                connect_state: raw.connect_state,
                session_interactive: raw.session_interactive,
            })
        });
        let linux = has_linux.then(|| {
            Box::new(LinuxPermissionStatus {
                x11: raw.x11,
                wayland: raw.wayland,
                wayland_enabled: raw.wayland_enabled,
                atspi: raw.atspi,
                atspi_bus_address: raw.atspi_bus_address,
                toolkit_accessibility: raw.toolkit_accessibility,
                accessibility_enabled_env: raw.accessibility_enabled_env,
                dbus_session_bus_address: raw.dbus_session_bus_address,
                xsend_event: raw.xsend_event,
                portal_capture: raw.portal_capture,
            })
        });
        Self {
            accessibility: raw.accessibility.unwrap_or(false),
            screen_recording: raw.screen_recording.unwrap_or(false),
            accessibility_grant: raw.accessibility,
            screen_recording_grant: raw.screen_recording,
            automation: raw.automation,
            input_monitoring: raw.input_monitoring,
            source: raw.source,
            windows,
            linux,
            helper: None,
        }
    }
}

impl PermissionStatus {
    /// True when the driver reported Windows or Linux platform fields without macOS TCC grants.
    pub fn is_non_macos_platform(&self) -> bool {
        self.accessibility_grant.is_none()
            && self.screen_recording_grant.is_none()
            && (self.windows.is_some() || self.linux.is_some())
    }

    pub fn diagnostics(&self) -> PermissionDiagnostics {
        PermissionDiagnostics {
            accessibility: self.accessibility,
            screen_recording: self.screen_recording,
            automation: self.automation.clone().unwrap_or_default(),
            gatekeeper: None,
        }
    }
    /// Missing macOS TCC grants, Accessibility first. Empty for Windows/Linux payloads that have
    /// no macOS TCC grants.
    pub fn missing(&self) -> Vec<Permission> {
        if self.is_non_macos_platform() {
            return Vec::new();
        }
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
    /// Through the computer use helper the grants are the helper's: the host must still run in a
    /// GOAT app, the helper must have said it is an accepted GOAT helper
    /// ([super::driver::HELPER_BUNDLE_IDS], its signature checked when it was found), and the
    /// driver's responsible process must be exactly that helper service (its launcher disclaims
    /// responsibility, so the service is its own), naming the same bundle when it names one.
    pub fn host_attributed(&self, host: &HostTcc) -> bool {
        self.host_attributed_with_mode(host, BundleTrustMode::AllowAdHocDevOnly)
    }

    /// Like [PermissionStatus::host_attributed], under an explicit [BundleTrustMode] (e.g.
    /// [BundleTrustMode::StrictTeamPin] to require Developer ID `U9ATA49N28` even for `.dev`).
    pub fn host_attributed_with_mode(&self, host: &HostTcc, mode: BundleTrustMode) -> bool {
        let HostTcc::Responsible {
            pid: host_pid,
            bundle_id: Some(host_bundle),
            ..
        } = host
        else {
            return false;
        };
        if !host.is_goat_app_with_mode(mode) {
            return false;
        }
        let (expected, expected_bundle) = match &self.helper {
            None => (*host_pid, host_bundle.as_str()),
            Some(helper)
                if super::driver::HELPER_BUNDLE_IDS.contains(&helper.bundle_id.as_str()) =>
            {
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
        self.not_ready_for_os(app_name, host, std::env::consts::OS)
    }

    /// Platform-aware [Self::not_ready] for deterministic cross-OS tests (`WL-108` / `WL-210`).
    pub fn not_ready_for_os(
        &self,
        app_name: &str,
        host: &HostTcc,
        os: &str,
    ) -> Option<SurfaceError> {
        if *host != HostTcc::NotApplicable && !self.host_attributed(host) {
            return Some(identity_unverified_error(self.source.as_ref(), app_name));
        }
        let missing = self.missing();
        if missing.is_empty() {
            return None;
        }
        Some(not_ready_error_for_os(&missing, app_name, os))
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
    not_ready_error_for_os(missing, app_name, std::env::consts::OS)
}

/// Platform-aware `computer_use_permission_missing` error (`WL-108` / `WL-210`), ensuring Windows
/// and Linux never emit macOS or System Settings copy.
pub fn not_ready_error_for_os(missing: &[Permission], app_name: &str, os: &str) -> SurfaceError {
    let panes: Vec<&str> = missing.iter().map(|p| p.settings_pane()).collect();
    let message = match os {
        "windows" => format!(
            "{app_name} cannot access Windows desktop controls or capture ({}); no app was touched.",
            panes.join(", ")
        ),
        "linux" => format!(
            "{app_name} cannot access Linux desktop controls or capture ({}); no app was touched.",
            panes.join(", ")
        ),
        _ => format!(
            "{app_name} does not have macOS permission to use the screen ({}); no app was touched.",
            panes.join(", ")
        ),
    };
    let mut error = SurfaceError::new(
        ErrorCode::Unavailable,
        "computer_use_permission_missing",
        message,
        false,
    );
    error.details = Some(json!({
        "missing": missing.iter().map(|p| p.id()).collect::<Vec<_>>(),
        "nextStep": next_step_for_os(missing, app_name, os),
    }));
    error
}

/// `computer_use_permission_missing` enriched with the single authoritative helper bundle path,
/// exact `CFBundleDisplayName`, and per-session `showPermissionGuide` flag (`DF-703`).
pub fn not_ready_error_for_bundle(
    missing: &[Permission],
    app_name: &str,
    bundle_path: Option<&std::path::Path>,
    show_permission_guide: bool,
) -> SurfaceError {
    let mut error = not_ready_error_for_os(missing, app_name, std::env::consts::OS);
    let bundle_path_str = bundle_path.map(|p| p.display().to_string());
    let mut next = next_step_for_os(missing, app_name, std::env::consts::OS);
    if let Some(ref path) = bundle_path_str {
        next = format!("{next} Bundle path: {path}.");
    }
    error.details = Some(json!({
        "missing": missing.iter().map(|p| p.id()).collect::<Vec<_>>(),
        "displayName": app_name,
        "bundlePath": bundle_path_str,
        "settingsPanes": missing.iter().map(|p| p.settings_pane()).collect::<Vec<_>>(),
        "showPermissionGuide": show_permission_guide,
        "nextStep": next,
    }));
    error
}

/// Structured Screen Recording permission guide payload emitted by [ScreenRecordingGuideGate]
/// (`DF-703`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenRecordingGuideDetails {
    pub display_name: String,
    pub bundle_path: Option<String>,
    pub settings_pane: &'static str,
    pub next_step: String,
    /// True only on the first denied check in a session so repeated CUA calls never re-trigger
    /// macOS TCC prompt loops.
    pub show_permission_guide: bool,
}

/// Per-session 1x Screen Recording permission guide gate (`DF-703`).
///
/// When `CGPreflightScreenCaptureAccess() == false`, callers evaluate this gate so the UI shows
/// the permission guide card (naming the exact `CFBundleDisplayName` and single bundle path) at
/// most once per session instead of triggering endless OS TCC prompt loops on every CUA action.
#[derive(Debug, Default)]
pub struct ScreenRecordingGuideGate {
    shown_sessions: std::sync::Mutex<std::collections::HashSet<String>>,
}

impl ScreenRecordingGuideGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn evaluate(
        &self,
        session_id: &str,
        screen_recording_granted: bool,
        display_name: &str,
        bundle_path: Option<&std::path::Path>,
    ) -> Option<ScreenRecordingGuideDetails> {
        let mut shown = self
            .shown_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if screen_recording_granted {
            shown.remove(session_id);
            return None;
        }
        let first_in_session = shown.insert(session_id.to_owned());
        let bundle_path_str = bundle_path.map(|p| p.display().to_string());
        let mut next = next_step_for_os(&[Permission::ScreenRecording], display_name, "macos");
        if let Some(ref path) = bundle_path_str {
            next = format!("{next} Bundle path: {path}.");
        }
        Some(ScreenRecordingGuideDetails {
            display_name: display_name.to_owned(),
            bundle_path: bundle_path_str,
            settings_pane: Permission::ScreenRecording.settings_pane(),
            next_step: next,
            show_permission_guide: first_in_session,
        })
    }

    pub fn reset_session(&self, session_id: &str) {
        let mut shown = self
            .shown_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        shown.remove(session_id);
    }

    pub fn to_surface_error(
        &self,
        session_id: &str,
        display_name: &str,
        bundle_path: Option<&std::path::Path>,
    ) -> SurfaceError {
        let details = self
            .evaluate(session_id, false, display_name, bundle_path)
            .expect("denied evaluation always returns guide details");
        not_ready_error_for_bundle(
            &[Permission::ScreenRecording],
            &details.display_name,
            bundle_path,
            details.show_permission_guide,
        )
    }
}

/// What a person does, in order. macOS applies a new Screen Recording grant only after the app
/// restarts.
pub fn next_step(missing: &[Permission], app_name: &str) -> String {
    next_step_for_os(missing, app_name, std::env::consts::OS)
}

/// Platform-aware [next_step] (`WL-108` / `WL-210`).
pub fn next_step_for_os(missing: &[Permission], app_name: &str, os: &str) -> String {
    let mut steps = grant_steps_for_os(missing, app_name, os);
    steps.push("Then make a new request.".into());
    steps.join(" ")
}

/// The steps that turn the `missing` grants on for `app_name` (one per pane, then the restart
/// Screen Recording needs), without the closing step.
pub fn grant_steps(missing: &[Permission], app_name: &str) -> Vec<String> {
    grant_steps_for_os(missing, app_name, std::env::consts::OS)
}

/// Platform-aware [grant_steps] (`WL-108` / `WL-210`).
pub fn grant_steps_for_os(missing: &[Permission], app_name: &str, os: &str) -> Vec<String> {
    match os {
        "windows" => {
            let mut steps = Vec::new();
            if missing.contains(&Permission::Accessibility) {
                steps.push(format!(
                    "Ensure {app_name} is running unelevated in an active Windows desktop session with UI Automation available."
                ));
            }
            if missing.contains(&Permission::ScreenRecording) {
                steps.push(format!(
                    "Unlock the Windows desktop and confirm {app_name} can capture the active screen."
                ));
            }
            steps
        }
        "linux" => {
            let mut steps = Vec::new();
            if missing.contains(&Permission::Accessibility) {
                steps.push(
                    "Enable Linux desktop accessibility (AT-SPI2: gsettings set org.gnome.desktop.interface toolkit-accessibility true)."
                        .to_owned(),
                );
            }
            if missing.contains(&Permission::ScreenRecording) {
                steps.push(format!(
                    "Confirm your X11 or Wayland session allows desktop screen capture for {app_name}."
                ));
            }
            steps
        }
        _ => {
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
    }
}

/// Cross-OS preflight diagnostics surfaced alongside permission status on Windows and Linux.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlatformPreflightDiagnostics {
    /// Issues that prevent computer use from operating reliably in the current session.
    pub blocking_issues: Vec<String>,
    /// Non-blocking environment or companion guidance.
    pub advisory_notes: Vec<String>,
    /// Primary actionable next step when a blocking issue is present.
    pub next_step: Option<String>,
    /// True when a Windows secure desktop / lock screen / UAC prompt (`inputDesktop != "Default"`)
    /// is currently active (`WL-105` / `WL-108`).
    pub secure_desktop: bool,
    /// Typed refusal code of the first blocking issue when it has one (Linux: `no_display`,
    /// `display_unavailable`, `dbus_session_unavailable`, `xdg_runtime_dir_invalid`,
    /// `wayland_session_unsupported`, `wayland_backend_disabled`), so readiness answers with it
    /// and its own next step instead of a generic `computer_use_unavailable`.
    pub blocking_code: Option<&'static str>,
}

impl PlatformPreflightDiagnostics {
    pub fn is_empty(&self) -> bool {
        self.blocking_issues.is_empty() && self.advisory_notes.is_empty()
    }

    pub fn has_blocking(&self) -> bool {
        !self.blocking_issues.is_empty()
    }

    /// Single combined diagnostic line suitable for `ComputerUsePermissions.diagnostic_reason`.
    pub fn diagnostic_note(&self) -> Option<String> {
        let mut all = Vec::with_capacity(self.blocking_issues.len() + self.advisory_notes.len());
        all.extend(self.blocking_issues.iter().cloned());
        all.extend(self.advisory_notes.iter().cloned());
        (!all.is_empty()).then(|| all.join("; "))
    }
}

/// Pure input snapshot for Windows computer-use preflight evaluation (`WL-105`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowsPreflightSnapshot {
    /// `Some(false)` when running in a non-interactive Windows session (e.g. Session 0 / Services).
    pub interactive_session: Option<bool>,
    /// Windows `SESSIONNAME` environment variable when set (e.g. `"Console"`, `"Services"`).
    pub session_name: Option<String>,
    /// True when UIPI elevation mismatch prevents interacting with elevated/unelevated targets.
    pub uipi_elevation_mismatch: bool,
    /// `Some(false)` when sibling `cua-driver-uia.exe` is missing beside `cua-driver.exe`.
    pub uia_helper_present: Option<bool>,
    /// Expected path to sibling `cua-driver-uia.exe`, if known.
    pub uia_helper_path: Option<std::path::PathBuf>,
    /// Whether the Windows driver or helper is running elevated (Administrator / High IL).
    /// ADR-0023 forbids running CUA elevated (`Some(true)` blocks; `None` when the Windows driver
    /// answered also fails closed).
    pub elevated: Option<bool>,
    /// True when the Windows driver answered `check_permissions`, so missing `elevated` fails closed.
    pub driver_windows_reported: bool,
    /// Whether Windows UI Automation answered (`Some(false)` blocks).
    pub uia_available: Option<bool>,
    /// Active Windows input desktop name (e.g. `"Default"`, `"Winlogon"`, `"unavailable"`).
    /// Anything other than `"Default"` indicates a lock screen or UAC secure desktop and blocks.
    pub input_desktop: Option<String>,
    /// WTS session connect state (e.g. `"active"`, `"disconnected"`). `"disconnected"` blocks.
    pub connect_state: Option<String>,
}

/// Pure evaluator for Windows computer-use preflight diagnostics (`WL-105`).
pub fn evaluate_windows_preflight(
    snapshot: &WindowsPreflightSnapshot,
) -> PlatformPreflightDiagnostics {
    let mut out = PlatformPreflightDiagnostics::default();
    let non_interactive_by_name = snapshot
        .session_name
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("services"));
    if snapshot.interactive_session == Some(false) || non_interactive_by_name {
        let msg = "Windows session is non-interactive (Session 0 / service session); desktop input and screen capture require an interactive user desktop session.".to_owned();
        out.blocking_issues.push(msg);
        out.next_step = Some(
            "Launch GOAT 2 from an interactive Windows desktop session (not as a background Session 0 service), then check again."
                .to_owned(),
        );
    }
    if snapshot.elevated == Some(true) {
        out.blocking_issues.push(
            "GOAT 2 is running as Administrator; computer use never runs elevated (ADR-0023)."
                .to_owned(),
        );
        if out.next_step.is_none() {
            out.next_step =
                Some("Restart GOAT 2 without Run as administrator, then check again.".to_owned());
        }
    } else if snapshot.driver_windows_reported && snapshot.elevated.is_none() {
        out.blocking_issues.push(
            "Could not confirm whether the Windows computer use driver is running unelevated (ADR-0023 fail-closed)."
                .to_owned(),
        );
        if out.next_step.is_none() {
            out.next_step = Some(
                "Restart GOAT 2 from a standard (non-Administrator) Windows session, then check again."
                    .to_owned(),
            );
        }
    }
    if snapshot
        .connect_state
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("disconnected"))
    {
        out.blocking_issues.push(
            "This Windows session is disconnected, so there is no active desktop to capture or control."
                .to_owned(),
        );
        if out.next_step.is_none() {
            out.next_step =
                Some("Reconnect to your Windows desktop session, then check again.".to_owned());
        }
    }
    if let Some(desktop) = snapshot
        .input_desktop
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !desktop.eq_ignore_ascii_case("Default")
    {
        out.secure_desktop = true;
        out.blocking_issues.push(format!(
            "Windows input desktop is '{desktop}' (lock screen or UAC secure desktop); computer use is paused until the normal Default desktop returns."
        ));
        if out.next_step.is_none() {
            out.next_step = Some(
                "Unlock the Windows screen or dismiss the Windows security prompt, then check again."
                    .to_owned(),
            );
        }
    }
    if snapshot.uia_available == Some(false) {
        out.blocking_issues
            .push("Windows UI Automation did not answer on this desktop.".to_owned());
        if out.next_step.is_none() {
            out.next_step = Some(
                "Ensure your Windows desktop session is active and retry computer use.".to_owned(),
            );
        }
    }
    if snapshot.uia_helper_present == Some(false) {
        let location = snapshot
            .uia_helper_path
            .as_ref()
            .map(|p| format!(" at {}", p.display()))
            .unwrap_or_default();
        let msg =
            format!("Missing sibling Windows UI Automation helper cua-driver-uia.exe{location}.");
        out.blocking_issues.push(msg);
        if out.next_step.is_none() {
            out.next_step = Some(
                "Reinstall a complete GOAT 2 Windows build (or re-provision the pinned cua-driver archive) so cua-driver-uia.exe sits beside cua-driver.exe, then check again."
                    .to_owned(),
            );
        }
    }
    if snapshot.uipi_elevation_mismatch {
        out.advisory_notes.push(
            "Windows UIPI elevation mismatch detected: an unelevated host cannot send input to Administrator windows. Run target apps unelevated or match privilege levels."
                .to_owned(),
        );
    }
    out
}

#[cfg(target_os = "windows")]
fn probe_windows_input_desktop() -> Option<String> {
    use std::ffi::c_void;
    const DESKTOP_READOBJECTS: u32 = 0x0001;
    const UOI_NAME: i32 = 2;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenInputDesktop(dw_flags: u32, f_inherit: i32, dw_desired_access: u32) -> *mut c_void;
        fn GetUserObjectInformationW(
            h_obj: *mut c_void,
            n_index: i32,
            pv_info: *mut c_void,
            n_length: u32,
            lpn_length_needed: *mut u32,
        ) -> i32;
        fn CloseDesktop(h_desktop: *mut c_void) -> i32;
    }
    // SAFETY: Read-only Win32 desktop name query; desktop handle is closed when non-null.
    unsafe {
        let desk = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desk.is_null() {
            return Some("unavailable".to_owned());
        }
        let mut buf = [0u16; 256];
        let mut needed: u32 = 0;
        let ok = GetUserObjectInformationW(
            desk,
            UOI_NAME,
            buf.as_mut_ptr().cast(),
            (buf.len() * std::mem::size_of::<u16>()) as u32,
            &mut needed,
        );
        let _ = CloseDesktop(desk);
        if ok == 0 {
            return Some("unavailable".to_owned());
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

#[cfg(target_os = "windows")]
fn probe_windows_connect_state() -> Option<String> {
    use std::ffi::c_void;
    const WTS_CURRENT_SERVER_HANDLE: *mut c_void = std::ptr::null_mut();
    const WTS_CURRENT_SESSION: u32 = u32::MAX;
    const WTS_CONNECT_STATE: i32 = 8;
    #[link(name = "wtsapi32")]
    unsafe extern "system" {
        fn WTSQuerySessionInformationW(
            h_server: *mut c_void,
            session_id: u32,
            wts_info_class: i32,
            pp_buffer: *mut *mut c_void,
            p_bytes_returned: *mut u32,
        ) -> i32;
        fn WTSFreeMemory(p_memory: *mut c_void);
    }
    // SAFETY: Read-only WTS connect state query; returned buffer is freed via WTSFreeMemory.
    unsafe {
        let mut buf: *mut c_void = std::ptr::null_mut();
        let mut bytes: u32 = 0;
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTS_CONNECT_STATE,
            &mut buf,
            &mut bytes,
        ) == 0
            || buf.is_null()
            || (bytes as usize) < std::mem::size_of::<i32>()
        {
            if !buf.is_null() {
                WTSFreeMemory(buf);
            }
            return None;
        }
        let state_code = std::ptr::read_unaligned(buf.cast::<i32>());
        WTSFreeMemory(buf);
        // WTS_CONNECTSTATE_CLASS: 0 = Active, 4 = Disconnected.
        let label = match state_code {
            0 => "active",
            4 => "disconnected",
            _ => "other",
        };
        Some(label.to_owned())
    }
}

/// Inspects live Windows session interactivity, elevation, secure desktop, RDP state, UIPI
/// signals, and sibling `cua-driver-uia.exe` (`WL-105`).
pub fn probe_windows_preflight(
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
) -> PlatformPreflightDiagnostics {
    probe_windows_preflight_with_status(driver_exe, driver_source, None)
}

/// Like [probe_windows_preflight], directly wiring top-level [WindowsPermissionStatus] fields
/// (`elevated`, `uia`, `input_desktop`, `connect_state`, `session_interactive`) from
/// `check_permissions` (`WL-102` / `WL-105`).
pub fn probe_windows_preflight_with_status(
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
    windows_status: Option<&WindowsPermissionStatus>,
) -> PlatformPreflightDiagnostics {
    let session_name = std::env::var("SESSIONNAME")
        .ok()
        .filter(|s| !s.trim().is_empty());
    #[cfg(target_os = "windows")]
    let host_interactive_session = {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcessId() -> u32;
            fn ProcessIdToSessionId(dw_process_id: u32, p_session_id: *mut u32) -> i32;
        }
        let mut session_id: u32 = 0;
        // SAFETY: passing valid pointer to local u32; kernel32 read-only query.
        let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) } != 0;
        if ok { Some(session_id != 0) } else { None }
    };
    #[cfg(not(target_os = "windows"))]
    let host_interactive_session: Option<bool> = None;

    let interactive_session = windows_status
        .and_then(|w| w.session_interactive)
        .or(host_interactive_session)
        .or_else(|| {
            driver_source
                .and_then(|s| s.get("session_interactive"))
                .and_then(Value::as_bool)
        });

    let elevated = match (
        windows_status.and_then(|w| w.elevated),
        windows_status.and_then(|w| w.helper_elevated),
    ) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (Some(false), Some(false) | None) => Some(false),
        (None, Some(false)) => None,
        (None, None) => driver_source
            .and_then(|s| s.get("elevated"))
            .and_then(Value::as_bool),
    };
    let uia_available = windows_status.and_then(|w| w.uia).or_else(|| {
        driver_source
            .and_then(|s| s.get("uia"))
            .and_then(Value::as_bool)
    });

    #[cfg(target_os = "windows")]
    let host_input_desktop = probe_windows_input_desktop();
    #[cfg(not(target_os = "windows"))]
    let host_input_desktop: Option<String> = None;

    let input_desktop = windows_status
        .and_then(|w| w.input_desktop.clone())
        .or_else(|| {
            driver_source
                .and_then(|s| s.get("input_desktop").or_else(|| s.get("inputDesktop")))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or(host_input_desktop);

    #[cfg(target_os = "windows")]
    let host_connect_state = probe_windows_connect_state();
    #[cfg(not(target_os = "windows"))]
    let host_connect_state: Option<String> = None;

    let connect_state = windows_status
        .and_then(|w| w.connect_state.clone())
        .or_else(|| {
            driver_source
                .and_then(|s| s.get("connect_state").or_else(|| s.get("connectState")))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .or(host_connect_state);

    let source_uipi = driver_source.is_some_and(|s| {
        s.get("uipi_elevation_mismatch")
            .or_else(|| s.get("elevation_mismatch"))
            .or_else(|| s.get("uipi_elevated"))
            .and_then(Value::as_bool)
            == Some(true)
    });
    let (uia_helper_present, uia_helper_path) = match driver_exe.and_then(|p| p.parent()) {
        Some(dir) => {
            let uia = dir.join("cua-driver-uia.exe");
            let present = std::fs::symlink_metadata(&uia).is_ok_and(|m| m.file_type().is_file());
            (Some(present), Some(uia))
        }
        None => (None, None),
    };
    evaluate_windows_preflight(&WindowsPreflightSnapshot {
        interactive_session,
        session_name,
        uipi_elevation_mismatch: source_uipi,
        uia_helper_present,
        uia_helper_path,
        elevated,
        driver_windows_reported: windows_status.is_some(),
        uia_available,
        input_desktop,
        connect_state,
    })
}

/// Pure input snapshot for Linux computer-use preflight evaluation (`WL-206` / `WL-209`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinuxPreflightSnapshot {
    pub xdg_session_type: Option<String>,
    pub wayland_display: Option<String>,
    pub display: Option<String>,
    /// Wayland compositor socket env vars detected even when `XDG_SESSION_TYPE=tty`.
    pub swaysock: Option<String>,
    pub hyprland_instance_signature: Option<String>,
    pub niri_socket: Option<String>,
    pub xdg_runtime_dir: Option<std::path::PathBuf>,
    /// Problem describing why `XDG_RUNTIME_DIR` is missing, not a real dir, wrong owner, or not `0700`.
    pub xdg_runtime_dir_issue: Option<String>,
    pub xdg_current_desktop: Option<String>,
    /// `Some(true)` when `$XDG_DATA_HOME/gnome-shell/extensions/winrects@cua/metadata.json` exists.
    pub gnome_winrects_installed: Option<bool>,
    /// Path to `wayland-helper/install.sh` (sibling of driver when known).
    pub wayland_install_script: Option<std::path::PathBuf>,
    /// `Some(false)` when `org.a11y.Status.IsEnabled` / `toolkit_accessibility` is disabled.
    pub a11y_enabled: Option<bool>,
    /// `Some(false)` when `DBUS_SESSION_BUS_ADDRESS` is absent in a live session (`WL-206`).
    pub dbus_session_bus_present: Option<bool>,
    /// Parsed GNOME Shell major version on pure Wayland GNOME (`>= 50` blocks, `WL-206`).
    pub gnome_shell_major: Option<u32>,
    /// `Some(false)` when `/dev/uinput` is not writable on X11/XWayland (foreground-only advisory).
    pub uinput_writable: Option<bool>,
    /// `Some(true)` when running under an Xvfb virtual X11 display (`WL-206`).
    pub is_xvfb: Option<bool>,
    /// Top-level `atspi` answer from Linux `check_permissions` (`WL-203` / `WL-206`).
    pub atspi_ok: Option<bool>,
    /// Top-level `wayland_enabled` answer from Linux `check_permissions` (`WL-204`).
    pub wayland_enabled: Option<bool>,
    /// `Some(false)` when `gdbus` is missing on the host while AT-SPI failed (`WL-206` / `WL-211`).
    pub gdbus_available: Option<bool>,
}

/// Inspects `XDG_RUNTIME_DIR`: must exist as a real (non-symlink) directory owned by current euid
/// with mode `0700`. Returns `None` when valid, or an actionable issue description.
pub fn validate_xdg_runtime_dir(path: Option<&std::path::Path>) -> Option<String> {
    let Some(dir) = path.filter(|p| !p.as_os_str().is_empty()) else {
        return Some(
            "XDG_RUNTIME_DIR is unset; set XDG_RUNTIME_DIR to a private 0700 directory owned by your user."
                .to_owned(),
        );
    };
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return Some(format!(
            "XDG_RUNTIME_DIR ({}) does not exist; create it with mode 0700 owned by your user.",
            dir.display()
        ));
    };
    if !meta.file_type().is_dir() {
        return Some(format!(
            "XDG_RUNTIME_DIR ({}) must be a real non-symlink directory with mode 0700.",
            dir.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        if meta.uid() != me {
            return Some(format!(
                "XDG_RUNTIME_DIR ({}) is owned by uid {}, expected current user uid {me}.",
                dir.display(),
                meta.uid()
            ));
        }
        let perms = meta.mode() & 0o777;
        if perms != 0o700 {
            return Some(format!(
                "XDG_RUNTIME_DIR ({}) has permissions {:04o}, expected 0700 (run: chmod 0700 {}).",
                dir.display(),
                perms,
                dir.display()
            ));
        }
    }
    None
}

/// Checks whether GNOME Shell's `winrects@cua/metadata.json` is installed as a regular file.
pub fn gnome_winrects_extension_installed(
    xdg_data_home: Option<&std::path::Path>,
    home_dir: Option<&std::path::Path>,
) -> bool {
    let base = xdg_data_home
        .filter(|p| !p.as_os_str().is_empty())
        .map(std::path::Path::to_path_buf)
        .or_else(|| home_dir.map(|h| h.join(".local").join("share")));
    let Some(base) = base else {
        return false;
    };
    let metadata = base
        .join("gnome-shell")
        .join("extensions")
        .join("winrects@cua")
        .join("metadata.json");
    std::fs::symlink_metadata(&metadata).is_ok_and(|m| m.file_type().is_file())
}

/// Parses `busctl --user get-property ... org.a11y.Status IsEnabled` (`b true`/`b false`) or
/// `gdbus call ... Properties.Get org.a11y.Status IsEnabled` (`(<true>,)`/`(<false>,)`).
pub fn parse_a11y_is_enabled_output(output: &str) -> Option<bool> {
    let trimmed = output.trim();
    if trimmed == "b true" || trimmed.contains("<true>") {
        Some(true)
    } else if trimmed == "b false" || trimmed.contains("<false>") {
        Some(false)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn probe_linux_a11y_enabled() -> Option<bool> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    fn run_short(mut cmd: Command) -> Option<String> {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()?;
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        return None;
                    }
                    let mut buf = Vec::new();
                    if let Some(stdout) = child.stdout.take() {
                        use std::io::Read;
                        let _ = stdout.take(1024).read_to_end(&mut buf);
                    }
                    return String::from_utf8(buf).ok();
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(15));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }

    let mut busctl = Command::new("busctl");
    busctl.args([
        "--user",
        "get-property",
        "org.a11y.Bus",
        "/org/a11y/bus",
        "org.a11y.Status",
        "IsEnabled",
    ]);
    if let Some(out) = run_short(busctl)
        && let Some(val) = parse_a11y_is_enabled_output(&out)
    {
        return Some(val);
    }

    let mut gdbus = Command::new("gdbus");
    gdbus.args([
        "call",
        "--session",
        "--dest",
        "org.a11y.Bus",
        "--object-path",
        "/org/a11y/bus",
        "--method",
        "org.freedesktop.DBus.Properties.Get",
        "org.a11y.Status",
        "IsEnabled",
    ]);
    run_short(gdbus).and_then(|out| parse_a11y_is_enabled_output(&out))
}

/// Parses `GNOME Shell <major>.<minor>` from `gnome-shell --version` output (`WL-206`).
pub fn parse_gnome_shell_major(output: &str) -> Option<u32> {
    let idx = output.find("GNOME Shell ")?;
    let rest = &output[idx + "GNOME Shell ".len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<u32>().ok()
}

/// Probes `gnome-shell --version` with a short bounded timeout ONLY when `env` indicates a pure
/// Wayland GNOME session (`!DISPLAY && WAYLAND_DISPLAY && XDG_CURRENT_DESKTOP ~ GNOME`), matching
/// GOAT 1 `linuxSession.ts:137-142` (`WL-204` / `WL-206`).
#[cfg(target_os = "linux")]
pub(crate) fn probe_gnome_shell_major_for_env(env: &[(String, String)]) -> Option<u32> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let get = |name: &str| {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
    };
    let pure_wayland_gnome = get("DISPLAY").is_none()
        && get("WAYLAND_DISPLAY").is_some()
        && get("XDG_CURRENT_DESKTOP")
            .or_else(|| get("XDG_SESSION_DESKTOP"))
            .or_else(|| get("DESKTOP_SESSION"))
            .is_some_and(|d| d.to_ascii_lowercase().contains("gnome"));
    if !pure_wayland_gnome {
        return None;
    }
    let mut cmd = Command::new("gnome-shell");
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()?;
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let mut buf = Vec::new();
                if let Some(stdout) = child.stdout.take() {
                    let _ = stdout.take(1024).read_to_end(&mut buf);
                }
                return parse_gnome_shell_major(&String::from_utf8_lossy(&buf));
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn is_dev_uinput_writable() -> bool {
    std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/uinput")
        .is_ok()
}

#[cfg(target_os = "linux")]
fn command_exists_in_path(name: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    goat2_engine_api::path_env::executable_folders(&path_var).any(|dir| {
        let candidate = dir.join(name);
        std::fs::metadata(&candidate).is_ok_and(|m| m.is_file())
    })
}

#[cfg(target_os = "linux")]
fn detect_xvfb_display(display: Option<&str>) -> Option<bool> {
    let display = display.map(str::trim).filter(|s| !s.is_empty())?;
    let disp_num = display.strip_prefix(':')?.split('.').next()?;
    if disp_num.is_empty() || !disp_num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let lock_path = format!("/tmp/.X{disp_num}-lock");
    let pid_text = std::fs::read_to_string(&lock_path).ok()?;
    let pid: u32 = pid_text.trim().parse().ok()?;
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(comm.trim().eq_ignore_ascii_case("xvfb"))
}

/// Pure evaluator for Linux computer-use preflight diagnostics.
///
/// Wayland sessions using `xdg-desktop-portal` + `libei` are treated as valid out of the box
/// without requiring `/dev/uinput` write access. Wayland compositors launched from a TTY
/// (`SWAYSOCK`, `HYPRLAND_INSTANCE_SIGNATURE`, `NIRI_SOCKET`) are recognized even when
/// `XDG_SESSION_TYPE=tty`.
pub fn evaluate_linux_preflight(snapshot: &LinuxPreflightSnapshot) -> PlatformPreflightDiagnostics {
    let mut out = PlatformPreflightDiagnostics::default();
    let session = snapshot
        .xdg_session_type
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase());
    let has_wayland_display = snapshot
        .wayland_display
        .as_deref()
        .is_some_and(|v| !v.trim().is_empty());
    let has_wayland_compositor_socket = snapshot
        .swaysock
        .as_deref()
        .is_some_and(|v| !v.trim().is_empty())
        || snapshot
            .hyprland_instance_signature
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty())
        || snapshot
            .niri_socket
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty());
    let has_wayland = has_wayland_display || has_wayland_compositor_socket;
    let has_x11 = snapshot
        .display
        .as_deref()
        .is_some_and(|v| !v.trim().is_empty());

    if !has_wayland && !has_x11 {
        let session_desc = session.as_deref().unwrap_or("unset");
        out.blocking_issues.push(format!(
            "No graphical Linux display session detected (XDG_SESSION_TYPE={session_desc}, WAYLAND_DISPLAY and DISPLAY are both unset)."
        ));
        out.blocking_code.get_or_insert("no_display");
        out.next_step = Some(
            "Start GOAT 2 inside an active Wayland or X11 desktop session with WAYLAND_DISPLAY or DISPLAY set, then check again."
                .to_owned(),
        );
    } else if session.as_deref() == Some("wayland") && !has_wayland {
        out.blocking_issues.push(
            "XDG_SESSION_TYPE=wayland but WAYLAND_DISPLAY is unset; Wayland desktop access cannot connect."
                .to_owned(),
        );
        out.blocking_code.get_or_insert("display_unavailable");
        out.next_step = Some(
            "Export WAYLAND_DISPLAY from your Wayland session (or launch GOAT 2 from your desktop session), then check again."
                .to_owned(),
        );
    } else if session.as_deref() == Some("x11") && !has_x11 {
        out.blocking_issues.push(
            "XDG_SESSION_TYPE=x11 but DISPLAY is unset; X11 desktop access cannot connect."
                .to_owned(),
        );
        out.blocking_code.get_or_insert("display_unavailable");
        out.next_step = Some(
            "Export DISPLAY from your X11 session (for example DISPLAY=:0), then check again."
                .to_owned(),
        );
    }

    if (has_wayland || has_x11) && snapshot.dbus_session_bus_present == Some(false) {
        out.blocking_issues.push(
            "No D-Bus session bus is set (DBUS_SESSION_BUS_ADDRESS); AT-SPI2 and desktop portals require a session bus."
                .to_owned(),
        );
        out.blocking_code.get_or_insert("dbus_session_unavailable");
        if out.next_step.is_none() {
            out.next_step = Some(
                "Start GOAT 2 inside a session with DBUS_SESSION_BUS_ADDRESS set (for example via dbus-run-session or your desktop login), then check again."
                    .to_owned(),
            );
        }
    }

    if let Some(issue) = &snapshot.xdg_runtime_dir_issue {
        out.blocking_issues.push(issue.clone());
        out.blocking_code.get_or_insert("xdg_runtime_dir_invalid");
        if out.next_step.is_none() {
            out.next_step = Some(
                "Ensure XDG_RUNTIME_DIR points to a private 0700 directory owned by your user, then check again."
                    .to_owned(),
            );
        }
    }

    let is_wayland = match session.as_deref() {
        Some("wayland") => true,
        Some("x11") => false,
        _ => has_wayland,
    };
    let is_pure_wayland = is_wayland && !has_x11;
    let is_gnome = snapshot
        .xdg_current_desktop
        .as_deref()
        .is_some_and(|d| d.to_ascii_lowercase().contains("gnome"));
    let gnome_50_plus_wayland =
        is_pure_wayland && is_gnome && snapshot.gnome_shell_major.is_some_and(|v| v >= 50);

    if gnome_50_plus_wayland {
        let major = snapshot.gnome_shell_major.unwrap_or(50);
        out.blocking_issues.push(format!(
            "GNOME Shell {major} on Wayland is unsupported for session safety (winrects@cua only supports GNOME Shell 45-49)."
        ));
        out.blocking_code
            .get_or_insert("wayland_session_unsupported");
        if out.next_step.is_none() {
            out.next_step = Some(
                "Switch to an X11 session (or GNOME Shell 45-49 on Wayland) to use desktop computer use, then check again."
                    .to_owned(),
            );
        }
    } else if is_wayland && is_gnome && snapshot.gnome_winrects_installed == Some(false) {
        let install_sh = snapshot
            .wayland_install_script
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "wayland-helper/install.sh".to_owned());
        out.advisory_notes.push(format!(
            "GNOME Wayland window-geometry extension (winrects@cua/metadata.json) is not installed; run `{install_sh}` and restart GNOME Shell for accurate window bounds."
        ));
    }

    if is_pure_wayland && !gnome_50_plus_wayland && snapshot.wayland_enabled == Some(false) {
        out.blocking_issues.push(
            "Native Wayland backend is disabled in cua-driver (CUA_DRIVER_RS_ENABLE_WAYLAND=1 is required for pure Wayland sessions)."
                .to_owned(),
        );
        out.blocking_code.get_or_insert("wayland_backend_disabled");
        if out.next_step.is_none() {
            out.next_step = Some(
                "Ensure CUA_DRIVER_RS_ENABLE_WAYLAND=1 is enabled for this Wayland session, then check again."
                    .to_owned(),
            );
        }
    }

    if has_x11 && snapshot.uinput_writable == Some(false) {
        out.advisory_notes.push(
            "Foreground-only input on X11: /dev/uinput is not writable by this user, so background input (MPX/uinput) is unavailable."
                .to_owned(),
        );
    }

    if snapshot.is_xvfb == Some(true) {
        out.advisory_notes.push(
            "Xvfb virtual X11 display detected; run a compositor (for example xcompmgr or picom) for reliable window capture and note input runs foreground-only."
                .to_owned(),
        );
    }

    if snapshot.a11y_enabled == Some(false) {
        out.advisory_notes.push(
            "Linux accessibility bus is disabled (org.a11y.Status.IsEnabled=false); enable toolkit accessibility for semantic UI inspection (run: gsettings set org.gnome.desktop.interface toolkit-accessibility true)."
                .to_owned(),
        );
    } else if snapshot.atspi_ok == Some(false) {
        if snapshot.gdbus_available == Some(false) {
            out.advisory_notes.push(
                "AT-SPI did not answer and gdbus is not installed; install libglib2.0-bin (Debian/Ubuntu) or glib2 (Fedora/Arch) and at-spi2-core."
                    .to_owned(),
            );
        } else {
            out.advisory_notes.push(
                "AT-SPI did not answer on the session bus; turn on assistive technologies or install at-spi2-core for semantic UI inspection."
                    .to_owned(),
            );
        }
    }
    out
}

/// The session-level part of the Linux preflight, read from an environment list alone: no display
/// (SSH, a headless service), a session type without its display variable, no D-Bus session bus or
/// an unusable `XDG_RUNTIME_DIR`. It starts nothing and reads only `XDG_RUNTIME_DIR`'s metadata, so
/// readiness can refuse such a session before it starts a driver that would wait on a display or a
/// portal prompt nobody can answer. It runs the same [evaluate_linux_preflight] decision (compositor
/// sockets, session type precedence, XWayland), leaving out the driver-dependent checks.
pub fn linux_session_gate(env: &[(String, String)]) -> Option<&'static str> {
    let env_nonempty = |k: &str| {
        env.iter()
            .find(|(name, _)| name == k)
            .map(|(_, v)| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let xdg_runtime_dir = env_nonempty("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    let xdg_runtime_dir_issue = validate_xdg_runtime_dir(xdg_runtime_dir.as_deref());
    evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: env_nonempty("XDG_SESSION_TYPE"),
        wayland_display: env_nonempty("WAYLAND_DISPLAY"),
        display: env_nonempty("DISPLAY"),
        swaysock: env_nonempty("SWAYSOCK"),
        hyprland_instance_signature: env_nonempty("HYPRLAND_INSTANCE_SIGNATURE"),
        niri_socket: env_nonempty("NIRI_SOCKET"),
        xdg_runtime_dir,
        xdg_runtime_dir_issue,
        dbus_session_bus_present: Some(env_nonempty("DBUS_SESSION_BUS_ADDRESS").is_some()),
        ..LinuxPreflightSnapshot::default()
    })
    .blocking_code
}

/// [linux_session_gate] on this process's environment, hydrated from `systemctl --user
/// show-environment` (bounded 500 ms) exactly as a driver launch would be.
#[cfg(target_os = "linux")]
pub(crate) fn probe_linux_session_gate() -> Option<&'static str> {
    // vars_os: a non-UTF-8 variable must not panic the gate.
    let mut env: Vec<(String, String)> = std::env::vars_os()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    super::driver::hydrate_linux_display_env_sync(&mut env);
    linux_session_gate(&env)
}

/// The next step readiness gives for a typed Linux preflight code (see
/// [PlatformPreflightDiagnostics::blocking_code]).
pub fn linux_preflight_next_step(code: &str) -> &'static str {
    match code {
        "no_display" => {
            "No graphical desktop session is available (WAYLAND_DISPLAY and DISPLAY are unset, as in SSH or a headless service), so computer use cannot see or control apps; nothing was sent. Start GOAT 2 inside a logged-in Wayland or X11 desktop session, then make a new request."
        }
        "display_unavailable" => {
            "XDG_SESSION_TYPE names a Wayland or X11 session but its display variable (WAYLAND_DISPLAY or DISPLAY) is unset; nothing was sent. Launch GOAT 2 from the desktop session, then make a new request."
        }
        "dbus_session_unavailable" => {
            "No D-Bus session bus (DBUS_SESSION_BUS_ADDRESS) is set, so accessibility and desktop portals cannot answer; nothing was sent. Start GOAT 2 from the desktop login session, then make a new request."
        }
        "xdg_runtime_dir_invalid" => {
            "XDG_RUNTIME_DIR is missing or is not a private 0700 directory owned by this user; nothing was sent. Start GOAT 2 from the desktop login session, then make a new request."
        }
        "wayland_session_unsupported" => {
            "GNOME Shell 50 or newer on Wayland is not supported for computer use; nothing was sent. Log in to an X11 session (or GNOME Shell 45-49 on Wayland), then make a new request."
        }
        "wayland_backend_disabled" => {
            "The computer use driver's Wayland backend is off for this Wayland session; nothing was sent. Repair computer use in Settings > Computer use, then make a new request."
        }
        _ => {
            "Start GOAT 2 inside an interactive desktop session with display access configured, then make a new request."
        }
    }
}

/// Evaluates Linux preflight diagnostics from an explicit (optionally `systemctl --user`-hydrated)
/// environment list and top-level [LinuxPermissionStatus] (`WL-203` / `WL-206` / `WL-209` / `WL-211`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn probe_linux_preflight_from_env(
    env: &[(String, String)],
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
    linux_status: Option<&LinuxPermissionStatus>,
    gnome_shell_major: Option<u32>,
    uinput_writable: Option<bool>,
    is_xvfb: Option<bool>,
    gdbus_available: Option<bool>,
) -> PlatformPreflightDiagnostics {
    let env_nonempty = |k: &str| {
        env.iter()
            .find(|(name, _)| name == k)
            .map(|(_, v)| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let xdg_runtime_dir = env_nonempty("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    let xdg_runtime_dir_issue = validate_xdg_runtime_dir(xdg_runtime_dir.as_deref());
    let xdg_data_home = env_nonempty("XDG_DATA_HOME").map(std::path::PathBuf::from);
    let home_dir = env_nonempty("HOME").map(std::path::PathBuf::from);
    let xdg_current_desktop = env_nonempty("XDG_CURRENT_DESKTOP")
        .or_else(|| env_nonempty("XDG_SESSION_DESKTOP"))
        .or_else(|| env_nonempty("DESKTOP_SESSION"));
    let gnome_winrects_installed = Some(gnome_winrects_extension_installed(
        xdg_data_home.as_deref(),
        home_dir.as_deref(),
    ));
    let wayland_install_script = driver_exe
        .and_then(|p| p.parent())
        .map(|d| d.join("wayland-helper").join("install.sh"));

    let dbus_present = env_nonempty("DBUS_SESSION_BUS_ADDRESS").is_some()
        || linux_status
            .and_then(|l| l.dbus_session_bus_address.as_deref())
            .is_some_and(|s| !s.trim().is_empty());

    // WL-203 / WL-211: Prefer driver's top-level `toolkit_accessibility` / `atspi` before falling
    // back to legacy `source` keys or external `busctl`/`gdbus` subprocesses.
    let driver_a11y = linux_status
        .and_then(|l| l.toolkit_accessibility)
        .or_else(|| {
            driver_source.and_then(|s| {
                s.get("a11y_enabled")
                    .or_else(|| s.get("atspi_enabled"))
                    .and_then(Value::as_bool)
            })
        });
    #[cfg(target_os = "linux")]
    let a11y_enabled = driver_a11y.or_else(|| {
        if linux_status.and_then(|l| l.atspi) == Some(true) {
            Some(true)
        } else {
            probe_linux_a11y_enabled()
        }
    });
    #[cfg(not(target_os = "linux"))]
    let a11y_enabled = driver_a11y;

    let display = env_nonempty("DISPLAY");
    let wayland_display = env_nonempty("WAYLAND_DISPLAY");
    let has_x11 = display.is_some();

    evaluate_linux_preflight(&LinuxPreflightSnapshot {
        xdg_session_type: env_nonempty("XDG_SESSION_TYPE"),
        wayland_display,
        display,
        swaysock: env_nonempty("SWAYSOCK"),
        hyprland_instance_signature: env_nonempty("HYPRLAND_INSTANCE_SIGNATURE"),
        niri_socket: env_nonempty("NIRI_SOCKET"),
        xdg_runtime_dir,
        xdg_runtime_dir_issue,
        xdg_current_desktop,
        gnome_winrects_installed,
        wayland_install_script,
        a11y_enabled,
        dbus_session_bus_present: Some(dbus_present),
        gnome_shell_major,
        uinput_writable: if has_x11 { uinput_writable } else { None },
        is_xvfb: if has_x11 { is_xvfb } else { None },
        atspi_ok: linux_status.and_then(|l| l.atspi),
        wayland_enabled: linux_status.and_then(|l| l.wayland_enabled),
        gdbus_available,
    })
}

/// Inspects live Linux display session env (including `systemctl --user` hydration for SSH/service
/// shells and TTY-launched Wayland compositors), `XDG_RUNTIME_DIR` (`0700` owned by euid), GNOME
/// 50+ Wayland safety, `DBUS_SESSION_BUS_ADDRESS`, `/dev/uinput`, Xvfb, and AT-SPI status.
pub fn probe_linux_preflight(
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
) -> PlatformPreflightDiagnostics {
    probe_linux_preflight_with_status(driver_exe, driver_source, None)
}

/// Like [probe_linux_preflight], wiring top-level [LinuxPermissionStatus] fields directly and
/// hydrating SSH/`systemd --user` session env via `systemctl --user show-environment` (`WL-203` /
/// `WL-206` / `WL-209`).
pub fn probe_linux_preflight_with_status(
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
    linux_status: Option<&LinuxPermissionStatus>,
) -> PlatformPreflightDiagnostics {
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut env: Vec<(String, String)> = std::env::vars().collect();
    #[cfg(target_os = "linux")]
    super::driver::hydrate_linux_display_env_sync(&mut env);

    #[cfg(target_os = "linux")]
    let (gnome_shell_major, uinput_writable, is_xvfb, gdbus_available) = {
        let display_val = env
            .iter()
            .find(|(k, _)| k == "DISPLAY")
            .map(|(_, v)| v.as_str());
        let gnome_major = probe_gnome_shell_major_for_env(&env);
        let uinput = Some(is_dev_uinput_writable());
        let xvfb = detect_xvfb_display(display_val);
        let gdbus = Some(command_exists_in_path("gdbus"));
        (gnome_major, uinput, xvfb, gdbus)
    };
    #[cfg(not(target_os = "linux"))]
    let (gnome_shell_major, uinput_writable, is_xvfb, gdbus_available) = (None, None, None, None);

    probe_linux_preflight_from_env(
        &env,
        driver_exe,
        driver_source,
        linux_status,
        gnome_shell_major,
        uinput_writable,
        is_xvfb,
        gdbus_available,
    )
}

/// Probes platform-specific preflight diagnostics on Windows and Linux (empty on macOS).
pub fn probe_platform_preflight(
    driver_exe: Option<&std::path::Path>,
    driver_source: Option<&Value>,
) -> PlatformPreflightDiagnostics {
    #[cfg(target_os = "windows")]
    {
        probe_windows_preflight(driver_exe, driver_source)
    }
    #[cfg(target_os = "linux")]
    {
        probe_linux_preflight(driver_exe, driver_source)
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = (driver_exe, driver_source);
        PlatformPreflightDiagnostics::default()
    }
}

/// Probes platform-specific preflight diagnostics wiring top-level [PermissionStatus] fields
/// (`windows`, `linux`, `source`) directly (`WL-102` / `WL-105` / `WL-203` / `WL-206` / `WL-209`).
pub fn probe_platform_preflight_with_status(
    driver_exe: Option<&std::path::Path>,
    status: Option<&PermissionStatus>,
) -> PlatformPreflightDiagnostics {
    let source = status.and_then(|s| s.source.as_ref());
    #[cfg(target_os = "windows")]
    {
        probe_windows_preflight_with_status(
            driver_exe,
            source,
            status.and_then(|s| s.windows.as_deref()),
        )
    }
    #[cfg(target_os = "linux")]
    {
        probe_linux_preflight_with_status(
            driver_exe,
            source,
            status.and_then(|s| s.linux.as_deref()),
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = (driver_exe, source);
        PlatformPreflightDiagnostics::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The GOAT 2 (Dev) app as the host reads it: responsible pid 500, its bundle id (ad-hoc dev).
    fn app() -> HostTcc {
        HostTcc::Responsible {
            pid: 500,
            bundle_id: Some("si.goat.goat2.dev".into()),
            team_id: None,
        }
    }

    /// The same responsible pid, but the process is some other app (a terminal).
    fn terminal() -> HostTcc {
        HostTcc::Responsible {
            pid: 500,
            bundle_id: Some("com.apple.Terminal".into()),
            team_id: None,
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
    fn gatekeeper_and_automation_diagnostics_are_non_breaking() {
        let accepted =
            parse_spctl_assessment("", "/path: accepted\nsource=Notarized Developer ID\n", true);
        assert_eq!(
            accepted,
            GatekeeperAssessment::Accepted {
                source: Some("Notarized Developer ID".into())
            }
        );
        let rejected = parse_spctl_assessment("", "/path: rejected\nsource=Unnotarized\n", false);
        assert!(!rejected.is_blocking("si.goat.goat2", GatekeeperPolicy::Advisory));
        assert!(rejected.is_blocking("si.goat.goat2", GatekeeperPolicy::EnforceRelease));
        assert!(!rejected.is_blocking("si.goat.goat2.dev", GatekeeperPolicy::EnforceRelease));
        assert!(
            rejected
                .diagnostic_note("si.goat.goat2")
                .unwrap()
                .contains("rejected")
        );
        let info = CodeSignatureInfo {
            bundle_id: "si.goat.goat2.dev".into(),
            cdhash: "abc".into(),
            team_id: None,
        };
        assert_eq!(
            assess_gatekeeper(
                std::path::Path::new("/absent"),
                &info,
                BundleTrustMode::AllowAdHocDevOnly
            ),
            GatekeeperAssessment::SkippedAdHocDev
        );
        for (code, expected) in [
            (0, AutomationGrantStatus::Granted),
            (-1743, AutomationGrantStatus::Denied),
            (-1744, AutomationGrantStatus::NotDetermined),
            (-600, AutomationGrantStatus::AppNotRunning),
            (4, AutomationGrantStatus::Unknown),
        ] {
            assert_eq!(automation_status_from_osstatus(code), expected);
        }
        let diag = AutomationDiagnostics::from_targets(vec![
            AutomationTargetStatus {
                bundle_id: "com.example.target".into(),
                status: AutomationGrantStatus::Denied,
            },
            AutomationTargetStatus {
                bundle_id: "com.example.ok".into(),
                status: AutomationGrantStatus::Granted,
            },
        ]);
        assert_eq!(diag.status, AutomationGrantStatus::Denied);
        let note = diag.diagnostic_note("GOAT").unwrap();
        assert!(
            note.contains("com.example.target")
                && note.contains("System Settings > Privacy & Security > Automation")
                && !note.contains("com.example.ok")
        );
        assert_eq!(
            AutomationDiagnostics::default().status,
            AutomationGrantStatus::Unknown
        );
    }

    #[test]
    fn through_the_helper_only_the_helper_service_counts() {
        let helper = |pid: u32, id: &str| super::super::driver::HelperHello {
            pid,
            bundle_id: id.into(),
            features: Vec::new(),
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
        // Legacy v1 helper bundle IDs and unrelated bundle IDs are rejected strictly.
        for id in [
            "si.goat.desktop.dev.computer-use",
            "si.goat.desktop.nightly.computer-use",
            "si.goat.desktop.computer-use",
            "com.example.helper",
            "si.goat.goat2.dev",
        ] {
            let mut other = answer(true, true, 900);
            other.helper = Some(helper(900, id));
            assert!(!other.host_attributed(&app()), "{id}");
        }
        // GOAT 2 release, nightly, and dev helpers are accepted.
        for id in [
            "si.goat.goat2.computer-use",
            "si.goat.goat2.nightly.computer-use",
            "si.goat.goat2.dev.computer-use",
        ] {
            let mut valid = answer(true, true, 900);
            valid.helper = Some(helper(900, id));
            assert!(valid.host_attributed(&app()), "{id}");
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
            bundle_id: Some("si.goat.goat2.dev".into()),
            team_id: None,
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
        let error = status
            .not_ready_for_os("GOAT 2 (Dev)", &app(), "macos")
            .expect("not ready");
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
                .not_ready_for_os("GOAT 2 (Dev)", &app(), "macos")
                .is_none()
        );
        let step = next_step_for_os(&[Permission::Accessibility], "GOAT 2 (Dev)", "macos");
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
    fn responsible_goat_channel_from_disk(pid: u32) -> Option<String> {
        let exe = executable_of(pid)?;
        let app = enclosing_app(&exe)?;
        let main = plist_value(&app, "CFBundleExecutable")?;
        if exe.file_name()? != std::ffi::OsStr::new(&main) {
            return None;
        }
        let id = plist_value(&app, "CFBundleIdentifier")?;
        GOAT_APP_BUNDLE_IDS.contains(&id.as_str()).then_some(id)
    }

    #[cfg(target_os = "macos")]
    fn assert_responsible_host(host: &HostTcc, expected_goat_channel: Option<&str>) {
        let HostTcc::Responsible {
            pid,
            bundle_id,
            team_id,
        } = host
        else {
            panic!("expected HostTcc::Responsible on macOS, got {host:?}");
        };
        assert!(*pid > 1, "{host:?}");
        if let Some(expected_id) = expected_goat_channel {
            assert!(host.is_goat_app(), "expected GOAT app identity: {host:?}");
            assert_eq!(bundle_id.as_deref(), Some(expected_id), "{host:?}");
            assert!(
                GOAT_APP_BUNDLE_IDS.contains(&expected_id),
                "unexpected GOAT channel bundle id: {expected_id}"
            );
            if is_release_or_nightly_goat_bundle_id(expected_id) {
                assert_eq!(
                    team_id.as_deref(),
                    Some(GOAT_DEVELOPER_ID_TEAM),
                    "release/nightly GOAT app must carry GOAT Team ID: {host:?}"
                );
            }
        } else {
            assert!(!host.is_goat_app(), "{host:?}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_host_reads_its_own_responsible_process_on_macos() {
        // Outside GOAT 2 (Terminal, SSH, CI) the responsible process is not a GOAT 2 app bundle.
        // Inside a GOAT 2 Nightly/Dev/Release thread, macOS attributes the test binary to the
        // enclosing GOAT 2 app; detect that independently from the responsible bundle's Info.plist
        // and verify the positive identity instead of skipping or weakening the assertion.
        let host = HostTcc::current();
        let expected_goat_channel = match &host {
            HostTcc::Responsible { pid, .. } => responsible_goat_channel_from_disk(*pid),
            _ => None,
        };
        assert_responsible_host(&host, expected_goat_channel.as_deref());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn responsible_host_assertions_cover_in_goat_and_non_goat_contexts() {
        // Positive cases: inside GOAT 2 Release, Nightly, or Dev (Team-ID signed or ad-hoc).
        for (bundle_id, team_id) in [
            ("si.goat.goat2", Some(GOAT_DEVELOPER_ID_TEAM)),
            ("si.goat.goat2.nightly", Some(GOAT_DEVELOPER_ID_TEAM)),
            ("si.goat.goat2.dev", Some(GOAT_DEVELOPER_ID_TEAM)),
            ("si.goat.goat2.dev", None),
        ] {
            let host = HostTcc::Responsible {
                pid: 4242,
                bundle_id: Some(bundle_id.into()),
                team_id: team_id.map(str::to_owned),
            };
            assert_responsible_host(&host, Some(bundle_id));
        }

        // Negative cases: Terminal, bare SSH binary, or GOAT 1 Nightly.
        for bundle_id in [
            None,
            Some("com.apple.Terminal"),
            Some("si.goat.desktop.nightly"),
        ] {
            let host = HostTcc::Responsible {
                pid: 4242,
                bundle_id: bundle_id.map(str::to_owned),
                team_id: None,
            };
            assert_responsible_host(&host, None);
        }

        // Unsigned Nightly bundle must still fail the positive assertion.
        let unsigned_nightly = HostTcc::Responsible {
            pid: 4242,
            bundle_id: Some("si.goat.goat2.nightly".into()),
            team_id: None,
        };
        assert!(
            std::panic::catch_unwind(|| {
                assert_responsible_host(&unsigned_nightly, Some("si.goat.goat2.nightly"));
            })
            .is_err()
        );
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
            bundle_id: None,
            team_id: None,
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

    #[test]
    fn team_id_constant_is_pinned_and_team_requirement_rejects_injection() {
        assert_eq!(GOAT_DEVELOPER_ID_TEAM, "U9ATA49N28");
        assert_eq!(
            team_requirement(GOAT_DEVELOPER_ID_TEAM, "si.goat.goat2").as_deref(),
            Some(
                "anchor apple generic and certificate leaf[subject.OU] = \"U9ATA49N28\" and identifier \"si.goat.goat2\""
            )
        );
        assert_eq!(
            team_requirement(GOAT_DEVELOPER_ID_TEAM, "si.goat.goat2.nightly.computer-use")
                .as_deref(),
            Some(
                "anchor apple generic and certificate leaf[subject.OU] = \"U9ATA49N28\" and identifier \"si.goat.goat2.nightly.computer-use\""
            )
        );
        // Reject injection characters, empty values, or malformed bundle IDs.
        for (team, bundle) in [
            ("", "si.goat.goat2"),
            ("U9ATA49N28\" or true", "si.goat.goat2"),
            ("U9ATA49N28;rm", "si.goat.goat2"),
            ("U9ATA49N28\n", "si.goat.goat2"),
            ("U9ATA49N28", ""),
            ("U9ATA49N28", "nodot"),
            ("U9ATA49N28", "si.goat.goat2\" or true"),
            ("U9ATA49N28", "si.goat.goat2/evil"),
            ("U9ATA49N28", "si.goat.goat2 evil"),
        ] {
            assert_eq!(
                team_requirement(team, bundle),
                None,
                "must reject team={team:?} bundle={bundle:?}"
            );
        }
    }

    #[test]
    fn parse_codesign_verbose_handles_developer_id_ad_hoc_and_invalid_fields() {
        let dev_id_stderr = "\
Executable=/Applications/GOAT 2.app/Contents/MacOS/GOAT 2\n\
Identifier=si.goat.goat2\n\
Format=app bundle with Mach-O thin (arm64)\n\
CodeDirectory v=20500 size=1234 flags=0x10000(runtime) hashes=32+7 location=embedded\n\
CDHash=abcdef0123456789abcdef0123456789abcdef01\n\
Signature size=9024\n\
Authority=Developer ID Application: GOAT (U9ATA49N28)\n\
TeamIdentifier=U9ATA49N28\n";
        assert_eq!(
            parse_codesign_verbose(dev_id_stderr),
            Some(CodeSignatureInfo {
                bundle_id: "si.goat.goat2".into(),
                cdhash: "abcdef0123456789abcdef0123456789abcdef01".into(),
                team_id: Some("U9ATA49N28".into()),
            })
        );

        let ad_hoc_stderr = "\
Identifier=si.goat.goat2.dev\n\
CDHash=0123456789abcdef\n\
TeamIdentifier=not set\n";
        assert_eq!(
            parse_codesign_verbose(ad_hoc_stderr),
            Some(CodeSignatureInfo {
                bundle_id: "si.goat.goat2.dev".into(),
                cdhash: "0123456789abcdef".into(),
                team_id: None,
            })
        );

        // Reject missing Identifier, missing CDHash, or invalid/traversal CDHash.
        for bad in [
            "CDHash=abc123\nTeamIdentifier=U9ATA49N28\n",
            "Identifier=si.goat.goat2\nTeamIdentifier=U9ATA49N28\n",
            "Identifier=si.goat.goat2\nCDHash=../escape\nTeamIdentifier=U9ATA49N28\n",
            "Identifier=si.goat.goat2\nCDHash=abc def\nTeamIdentifier=U9ATA49N28\n",
        ] {
            assert_eq!(parse_codesign_verbose(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn release_and_nightly_goat2_bundles_always_pin_developer_id_team_and_reject_legacy_ids() {
        let release_and_nightly = [
            "si.goat.goat2",
            "si.goat.goat2.nightly",
            "si.goat.goat2.computer-use",
            "si.goat.goat2.nightly.computer-use",
        ];
        // Legacy v1 helper bundle IDs are no longer trusted GOAT 2 bundle IDs.
        for legacy_id in [
            "si.goat.desktop.computer-use",
            "si.goat.desktop.nightly.computer-use",
        ] {
            assert!(
                !is_release_or_nightly_goat_bundle_id(legacy_id),
                "{legacy_id}"
            );
            assert!(!is_known_goat_bundle_id(legacy_id), "{legacy_id}");
            let legacy_sig = CodeSignatureInfo {
                bundle_id: legacy_id.into(),
                cdhash: "a1b2c3d4e5f6".into(),
                team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            };
            assert_eq!(
                evaluate_goat_signature(&legacy_sig, None, BundleTrustMode::AllowAdHocDevOnly),
                Err(SignatureRefusal::UnknownGoatBundleId {
                    bundle_id: legacy_id.into(),
                })
            );
        }
        for id in release_and_nightly {
            assert!(is_release_or_nightly_goat_bundle_id(id), "{id}");
            assert!(!is_dev_goat_bundle_id(id), "{id}");

            let signed = CodeSignatureInfo {
                bundle_id: id.into(),
                cdhash: "a1b2c3d4e5f6".into(),
                team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            };
            for mode in [
                BundleTrustMode::StrictTeamPin,
                BundleTrustMode::AllowAdHocDevOnly,
            ] {
                assert_eq!(evaluate_goat_signature(&signed, Some(id), mode), Ok(()));
                let req = required_goat_requirement(&signed, Some(id), mode)
                    .unwrap()
                    .expect("release/nightly must produce -R= requirement");
                assert_eq!(req, team_requirement(GOAT_DEVELOPER_ID_TEAM, id).unwrap());
            }

            // Ad-hoc (None) is ALWAYS rejected, even in AllowAdHocDevOnly mode!
            let ad_hoc = CodeSignatureInfo {
                bundle_id: id.into(),
                cdhash: "a1b2c3d4e5f6".into(),
                team_id: None,
            };
            for mode in [
                BundleTrustMode::StrictTeamPin,
                BundleTrustMode::AllowAdHocDevOnly,
            ] {
                assert_eq!(
                    evaluate_goat_signature(&ad_hoc, Some(id), mode),
                    Err(SignatureRefusal::MissingTeamId {
                        bundle_id: id.into(),
                    }),
                    "{id} in {mode:?}"
                );
            }

            // Arbitrary third-party Team ID is ALWAYS rejected.
            let evil_team = CodeSignatureInfo {
                bundle_id: id.into(),
                cdhash: "a1b2c3d4e5f6".into(),
                team_id: Some("EVIL123456".into()),
            };
            for mode in [
                BundleTrustMode::StrictTeamPin,
                BundleTrustMode::AllowAdHocDevOnly,
            ] {
                assert_eq!(
                    evaluate_goat_signature(&evil_team, Some(id), mode),
                    Err(SignatureRefusal::TeamIdMismatch {
                        expected: GOAT_DEVELOPER_ID_TEAM.into(),
                        actual: "EVIL123456".into(),
                        bundle_id: id.into(),
                    }),
                    "{id} in {mode:?}"
                );
            }

            // Mismatched expected bundle ID is rejected.
            assert_eq!(
                evaluate_goat_signature(
                    &signed,
                    Some("si.goat.goat2.dev"),
                    BundleTrustMode::StrictTeamPin
                ),
                Err(SignatureRefusal::BundleIdMismatch {
                    expected: "si.goat.goat2.dev".into(),
                    actual: id.into(),
                })
            );
        }

        // Unknown bundle ID and invalid CDHash are rejected.
        let unknown = CodeSignatureInfo {
            bundle_id: "com.example.spoof".into(),
            cdhash: "a1b2c3".into(),
            team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        };
        assert_eq!(
            evaluate_goat_signature(&unknown, None, BundleTrustMode::AllowAdHocDevOnly),
            Err(SignatureRefusal::UnknownGoatBundleId {
                bundle_id: "com.example.spoof".into(),
            })
        );
        let bad_cdhash = CodeSignatureInfo {
            bundle_id: "si.goat.goat2".into(),
            cdhash: "../bad".into(),
            team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        };
        assert_eq!(
            evaluate_goat_signature(&bad_cdhash, None, BundleTrustMode::AllowAdHocDevOnly),
            Err(SignatureRefusal::InvalidCdHash)
        );
    }

    #[test]
    fn dev_bundles_allow_ad_hoc_only_in_dev_mode_and_always_reject_wrong_team() {
        for id in ["si.goat.goat2.dev", "si.goat.goat2.dev.computer-use"] {
            assert!(is_dev_goat_bundle_id(id), "{id}");
            assert!(!is_release_or_nightly_goat_bundle_id(id), "{id}");

            // Dev signed with U9ATA49N28 passes in BOTH modes and emits the -R= requirement.
            let dev_signed = CodeSignatureInfo {
                bundle_id: id.into(),
                cdhash: "deadbeef01".into(),
                team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
            };
            for mode in [
                BundleTrustMode::StrictTeamPin,
                BundleTrustMode::AllowAdHocDevOnly,
            ] {
                assert_eq!(evaluate_goat_signature(&dev_signed, Some(id), mode), Ok(()));
                assert_eq!(
                    required_goat_requirement(&dev_signed, Some(id), mode),
                    Ok(Some(team_requirement(GOAT_DEVELOPER_ID_TEAM, id).unwrap()))
                );
            }

            // Dev signed with an arbitrary third-party team is REFUSED in BOTH modes!
            let wrong_team = CodeSignatureInfo {
                bundle_id: id.into(),
                cdhash: "deadbeef01".into(),
                team_id: Some("EVIL123456".into()),
            };
            for mode in [
                BundleTrustMode::StrictTeamPin,
                BundleTrustMode::AllowAdHocDevOnly,
            ] {
                assert_eq!(
                    evaluate_goat_signature(&wrong_team, Some(id), mode),
                    Err(SignatureRefusal::TeamIdMismatch {
                        expected: GOAT_DEVELOPER_ID_TEAM.into(),
                        actual: "EVIL123456".into(),
                        bundle_id: id.into(),
                    })
                );
            }

            // Ad-hoc dev is REFUSED in StrictTeamPin (dev signed mode), ALLOWED ONLY in AllowAdHocDevOnly.
            let ad_hoc = CodeSignatureInfo {
                bundle_id: id.into(),
                cdhash: "deadbeef01".into(),
                team_id: None,
            };
            assert_eq!(
                evaluate_goat_signature(&ad_hoc, Some(id), BundleTrustMode::StrictTeamPin),
                Err(SignatureRefusal::MissingTeamId {
                    bundle_id: id.into(),
                })
            );
            assert_eq!(
                required_goat_requirement(&ad_hoc, Some(id), BundleTrustMode::AllowAdHocDevOnly),
                Ok(None)
            );
        }
    }

    #[test]
    fn enclosing_app_trust_mode_pins_strict_when_dev_app_is_developer_id_signed() {
        let dev_signed = CodeSignatureInfo {
            bundle_id: "si.goat.goat2.dev".into(),
            cdhash: "abc123".into(),
            team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        };
        assert_eq!(
            mode_for_enclosing_app(Some(&dev_signed)),
            BundleTrustMode::StrictTeamPin
        );

        let dev_adhoc = CodeSignatureInfo {
            bundle_id: "si.goat.goat2.dev".into(),
            cdhash: "abc123".into(),
            team_id: None,
        };
        assert_eq!(
            mode_for_enclosing_app(Some(&dev_adhoc)),
            BundleTrustMode::AllowAdHocDevOnly
        );

        let prod_signed = CodeSignatureInfo {
            bundle_id: "si.goat.goat2".into(),
            cdhash: "abc123".into(),
            team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        };
        assert_eq!(
            mode_for_enclosing_app(Some(&prod_signed)),
            BundleTrustMode::StrictTeamPin
        );

        let prod_adhoc = CodeSignatureInfo {
            bundle_id: "si.goat.goat2".into(),
            cdhash: "abc123".into(),
            team_id: None,
        };
        assert_eq!(
            mode_for_enclosing_app(Some(&prod_adhoc)),
            BundleTrustMode::StrictTeamPin
        );

        // Unreadable enclosing signature fails closed to StrictTeamPin.
        assert_eq!(mode_for_enclosing_app(None), BundleTrustMode::StrictTeamPin);
    }

    #[test]
    fn host_tcc_and_attribution_enforce_team_pin_for_release_nightly_and_strict_mode() {
        let prod_signed = HostTcc::Responsible {
            pid: 500,
            bundle_id: Some("si.goat.goat2".into()),
            team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        };
        let prod_adhoc = HostTcc::Responsible {
            pid: 500,
            bundle_id: Some("si.goat.goat2".into()),
            team_id: None,
        };
        let nightly_wrong_team = HostTcc::Responsible {
            pid: 500,
            bundle_id: Some("si.goat.goat2.nightly".into()),
            team_id: Some("EVIL123456".into()),
        };
        let dev_signed = HostTcc::Responsible {
            pid: 500,
            bundle_id: Some("si.goat.goat2.dev".into()),
            team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        };
        let dev_adhoc = app();
        let dev_wrong_team = HostTcc::Responsible {
            pid: 500,
            bundle_id: Some("si.goat.goat2.dev".into()),
            team_id: Some("EVIL123456".into()),
        };

        assert!(prod_signed.is_team_signed());
        assert_eq!(prod_signed.trust_mode(), BundleTrustMode::StrictTeamPin);
        assert!(dev_signed.is_team_signed());
        assert_eq!(dev_signed.trust_mode(), BundleTrustMode::StrictTeamPin);
        assert!(!dev_adhoc.is_team_signed());
        assert_eq!(dev_adhoc.trust_mode(), BundleTrustMode::AllowAdHocDevOnly);

        let direct = answer(true, true, 500);
        // Signed prod and signed dev pass both default and strict attribution.
        assert!(direct.host_attributed(&prod_signed));
        assert!(direct.host_attributed_with_mode(&prod_signed, BundleTrustMode::StrictTeamPin));
        assert!(direct.host_attributed(&dev_signed));
        assert!(direct.host_attributed_with_mode(&dev_signed, BundleTrustMode::StrictTeamPin));

        // Ad-hoc prod, wrong-team nightly, and wrong-team dev are ALWAYS refused.
        assert!(!direct.host_attributed(&prod_adhoc));
        assert!(!direct.host_attributed(&nightly_wrong_team));
        assert!(!direct.host_attributed(&dev_wrong_team));

        // Ad-hoc dev passes default local dev mode, but is REFUSED in StrictTeamPin mode.
        assert!(direct.host_attributed(&dev_adhoc));
        assert!(!direct.host_attributed_with_mode(&dev_adhoc, BundleTrustMode::StrictTeamPin));

        // Helper attribution under signed prod host succeeds in StrictTeamPin; under ad-hoc prod fails.
        let mut via_helper = answer(true, true, 900);
        via_helper.helper = Some(super::super::driver::HelperHello {
            pid: 900,
            bundle_id: "si.goat.goat2.computer-use".into(),
            features: Vec::new(),
        });
        assert!(via_helper.host_attributed_with_mode(&prod_signed, BundleTrustMode::StrictTeamPin));
        assert!(!via_helper.host_attributed(&prod_adhoc));
        assert!(!via_helper.host_attributed(&dev_wrong_team));
    }

    #[test]
    fn windows_preflight_surfaces_non_interactive_missing_uia_and_uipi_mismatch() {
        // Healthy interactive Windows session with sibling cua-driver-uia.exe.
        let ok = evaluate_windows_preflight(&WindowsPreflightSnapshot {
            interactive_session: Some(true),
            session_name: Some("Console".into()),
            uipi_elevation_mismatch: false,
            uia_helper_present: Some(true),
            uia_helper_path: Some(std::path::PathBuf::from(r"C:\goat2\cua-driver-uia.exe")),
            ..Default::default()
        });
        assert!(ok.is_empty());
        assert!(!ok.has_blocking());
        assert_eq!(ok.diagnostic_note(), None);

        // Non-interactive Session 0 / Services session blocks with actionable guidance.
        let non_interactive = evaluate_windows_preflight(&WindowsPreflightSnapshot {
            interactive_session: Some(false),
            session_name: Some("Services".into()),
            uipi_elevation_mismatch: false,
            uia_helper_present: Some(true),
            uia_helper_path: None,
            ..Default::default()
        });
        assert!(non_interactive.has_blocking());
        assert!(
            non_interactive
                .diagnostic_note()
                .unwrap()
                .contains("non-interactive")
        );
        assert!(
            non_interactive
                .next_step
                .as_deref()
                .unwrap()
                .contains("interactive Windows desktop session")
        );

        // Missing sibling cua-driver-uia.exe + UIPI elevation mismatch.
        let missing_uia_and_uipi = evaluate_windows_preflight(&WindowsPreflightSnapshot {
            interactive_session: Some(true),
            session_name: Some("Console".into()),
            uipi_elevation_mismatch: true,
            uia_helper_present: Some(false),
            uia_helper_path: Some(std::path::PathBuf::from("/win/bin/cua-driver-uia.exe")),
            ..Default::default()
        });
        assert!(missing_uia_and_uipi.has_blocking());
        let note = missing_uia_and_uipi.diagnostic_note().unwrap();
        assert!(note.contains("cua-driver-uia.exe"), "{note}");
        assert!(note.contains("UIPI elevation mismatch"), "{note}");
        assert!(
            missing_uia_and_uipi
                .next_step
                .as_deref()
                .unwrap()
                .contains("cua-driver-uia.exe")
        );
    }

    #[test]
    fn linux_preflight_surfaces_display_runtime_dir_and_gnome_wayland_extension() {
        // Headless session with missing XDG_RUNTIME_DIR.
        let headless = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            xdg_session_type: Some("tty".into()),
            xdg_runtime_dir_issue: Some("XDG_RUNTIME_DIR is unset".into()),
            ..Default::default()
        });
        assert!(headless.has_blocking());
        let note = headless.diagnostic_note().unwrap();
        assert!(note.contains("WAYLAND_DISPLAY and DISPLAY"), "{note}");
        assert!(note.contains("XDG_RUNTIME_DIR is unset"), "{note}");

        // Wayland session without WAYLAND_DISPLAY.
        let broken_wayland = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            xdg_session_type: Some("wayland".into()),
            display: Some(":0".into()),
            xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
            xdg_current_desktop: Some("GNOME".into()),
            gnome_winrects_installed: Some(false),
            wayland_install_script: Some(std::path::PathBuf::from(
                "/opt/goat2/wayland-helper/install.sh",
            )),
            ..Default::default()
        });
        assert!(broken_wayland.has_blocking());
        let note = broken_wayland.diagnostic_note().unwrap();
        assert!(note.contains("WAYLAND_DISPLAY is unset"), "{note}");
        assert!(note.contains("winrects@cua/metadata.json"), "{note}");
        assert!(
            note.contains("/opt/goat2/wayland-helper/install.sh"),
            "{note}"
        );

        // Healthy GNOME Wayland with missing extension surfaces advisory remediation only
        // (zero-root Wayland portal + libei does not require /dev/uinput write access).
        let gnome_missing_ext = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            xdg_session_type: Some("wayland".into()),
            wayland_display: Some("wayland-0".into()),
            xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
            xdg_current_desktop: Some("ubuntu:GNOME".into()),
            gnome_winrects_installed: Some(false),
            wayland_install_script: Some(std::path::PathBuf::from(
                "/opt/goat2/wayland-helper/install.sh",
            )),
            ..Default::default()
        });
        assert!(!gnome_missing_ext.has_blocking());
        let note = gnome_missing_ext.diagnostic_note().unwrap();
        assert!(note.contains("winrects@cua/metadata.json"), "{note}");
        assert!(
            note.contains("/opt/goat2/wayland-helper/install.sh"),
            "{note}"
        );

        // Healthy GNOME Wayland with winrects@cua installed -> completely clean.
        let gnome_ok = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            xdg_session_type: Some("wayland".into()),
            wayland_display: Some("wayland-0".into()),
            xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
            xdg_current_desktop: Some("GNOME".into()),
            gnome_winrects_installed: Some(true),
            a11y_enabled: Some(true),
            ..Default::default()
        });
        assert!(gnome_ok.is_empty());

        // Explicit XDG_SESSION_TYPE=x11 overrides a stale WAYLAND_DISPLAY (matching desktop
        // cuaSafetyBridge.ts): GNOME on X11 does not emit the Wayland winrects@cua advisory.
        let x11_stale_wayland = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            xdg_session_type: Some("x11".into()),
            wayland_display: Some("wayland-0".into()),
            display: Some(":0".into()),
            xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
            xdg_current_desktop: Some("GNOME".into()),
            gnome_winrects_installed: Some(false),
            a11y_enabled: Some(true),
            ..Default::default()
        });
        assert!(
            x11_stale_wayland.is_empty(),
            "explicit XDG_SESSION_TYPE=x11 must override stale WAYLAND_DISPLAY: {x11_stale_wayland:?}"
        );

        // TTY-launched Wayland compositors (Sway, Hyprland, Niri) are recognized even when
        // XDG_SESSION_TYPE=tty and WAYLAND_DISPLAY is unset.
        for compositor_snapshot in [
            LinuxPreflightSnapshot {
                xdg_session_type: Some("tty".into()),
                swaysock: Some("/run/user/1000/sway-ipc.sock".into()),
                xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
                ..Default::default()
            },
            LinuxPreflightSnapshot {
                xdg_session_type: Some("tty".into()),
                hyprland_instance_signature: Some("abc123".into()),
                xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
                ..Default::default()
            },
            LinuxPreflightSnapshot {
                xdg_session_type: Some("tty".into()),
                niri_socket: Some("/run/user/1000/niri.wayland-1.sock".into()),
                xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
                ..Default::default()
            },
        ] {
            let diag = evaluate_linux_preflight(&compositor_snapshot);
            assert!(
                diag.is_empty(),
                "expected TTY-launched Wayland compositor to pass cleanly: {diag:?}"
            );
        }

        // Disabled AT-SPI accessibility bus surfaces actionable gsettings remediation hint.
        let a11y_disabled = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            xdg_session_type: Some("wayland".into()),
            wayland_display: Some("wayland-0".into()),
            xdg_runtime_dir: Some(std::path::PathBuf::from("/run/user/1000")),
            xdg_current_desktop: Some("ubuntu:GNOME".into()),
            gnome_winrects_installed: Some(true),
            a11y_enabled: Some(false),
            ..Default::default()
        });
        assert!(!a11y_disabled.has_blocking());
        let note = a11y_disabled.diagnostic_note().unwrap();
        assert!(note.contains("org.a11y.Status.IsEnabled=false"), "{note}");
        assert!(
            note.contains("gsettings set org.gnome.desktop.interface toolkit-accessibility true"),
            "{note}"
        );

        assert_eq!(parse_a11y_is_enabled_output("b true\n"), Some(true));
        assert_eq!(parse_a11y_is_enabled_output("b false\n"), Some(false));
        assert_eq!(parse_a11y_is_enabled_output("(<true>,)\n"), Some(true));
        assert_eq!(parse_a11y_is_enabled_output("(<false>,)\n"), Some(false));
        assert_eq!(parse_a11y_is_enabled_output("unexpected"), None);
    }

    #[cfg(unix)]
    #[test]
    fn xdg_runtime_dir_and_gnome_winrects_filesystem_checks_enforce_0700_and_regular_files() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let runtime = dir.path().join("runtime");
        std::fs::create_dir(&runtime).unwrap();
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o755)).unwrap();
        let bad_mode = validate_xdg_runtime_dir(Some(&runtime)).unwrap();
        assert!(
            bad_mode.contains("0755") && bad_mode.contains("0700"),
            "{bad_mode}"
        );

        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(validate_xdg_runtime_dir(Some(&runtime)), None);

        let link = dir.path().join("runtime-link");
        std::os::unix::fs::symlink(&runtime, &link).unwrap();
        assert!(
            validate_xdg_runtime_dir(Some(&link))
                .unwrap()
                .contains("non-symlink")
        );

        // GNOME winrects@cua/metadata.json check via XDG_DATA_HOME.
        let data_home = dir.path().join("xdg-data");
        assert!(!gnome_winrects_extension_installed(Some(&data_home), None));
        let meta_path = data_home.join("gnome-shell/extensions/winrects@cua/metadata.json");
        std::fs::create_dir_all(meta_path.parent().unwrap()).unwrap();
        std::fs::write(&meta_path, r#"{"uuid":"winrects@cua"}"#).unwrap();
        assert!(gnome_winrects_extension_installed(Some(&data_home), None));
    }

    #[test]
    fn permission_status_deserializes_macos_windows_and_linux_payloads() {
        // macOS payload (explicit accessibility + screen_recording).
        let mac: PermissionStatus = serde_json::from_value(json!({
            "accessibility": true,
            "screen_recording": false,
            "source": {"embedded": true, "attribution": "host", "pid": 900, "responsible_pid": 500}
        }))
        .expect("macOS check_permissions payload must deserialize");
        assert!(mac.accessibility);
        assert!(!mac.screen_recording);
        assert_eq!(mac.missing(), vec![Permission::ScreenRecording]);

        // Windows payload from goat-cu platform-windows check_permissions (no accessibility/screen_recording).
        let win: PermissionStatus = serde_json::from_value(json!({
            "elevated": false,
            "integrity_level": "Medium",
            "integrity_level_rid": 8192,
            "uia": true,
            "post_message": true
        }))
        .expect("Windows check_permissions payload must deserialize without crashing serde");
        assert!(win.is_non_macos_platform());
        let win_fields = win.windows.as_deref().expect("Windows fields captured");
        assert_eq!(win_fields.elevated, Some(false));
        assert_eq!(win_fields.integrity_level.as_deref(), Some("Medium"));
        assert_eq!(win_fields.integrity_level_rid, Some(8192));
        assert_eq!(win_fields.uia, Some(true));
        assert_eq!(win_fields.post_message, Some(true));
        assert!(
            win.missing().is_empty(),
            "Windows payload has no macOS TCC grants to report missing"
        );
        assert!(win.not_ready("GOAT 2", &HostTcc::NotApplicable).is_none());

        // Linux payload from goat-cu platform-linux check_permissions (no accessibility/screen_recording).
        let linux: PermissionStatus = serde_json::from_value(json!({
            "x11": true,
            "wayland": true,
            "wayland_enabled": true,
            "atspi": true,
            "portal_capture": true,
            "xsend_event": true
        }))
        .expect("Linux check_permissions payload must deserialize without crashing serde");
        assert!(linux.is_non_macos_platform());
        let linux_fields = linux.linux.as_deref().expect("Linux fields captured");
        assert_eq!(linux_fields.x11, Some(true));
        assert_eq!(linux_fields.wayland, Some(true));
        assert_eq!(linux_fields.wayland_enabled, Some(true));
        assert_eq!(linux_fields.atspi, Some(true));
        assert_eq!(linux_fields.portal_capture, Some(true));
        assert_eq!(linux_fields.xsend_event, Some(true));
        assert!(
            linux.missing().is_empty(),
            "Linux payload has no macOS TCC grants to report missing"
        );
        assert!(linux.not_ready("GOAT 2", &HostTcc::NotApplicable).is_none());
    }

    #[test]
    fn spctl_cache_dedupes_by_cdhash_policy_warns_once_and_separates_advisory_unnotarized() {
        let mut cache = SpctlAssessmentCache::new();
        let mut invocations = 0usize;
        let dev_id_info = CodeSignatureInfo {
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            cdhash: "deadbeef01234567".into(),
            team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        };

        // 1. Same (cdhash, policy) invokes spctl runner exactly once across repeated calls.
        for _ in 0..10 {
            let res = cache.get_or_assess(&dev_id_info.cdhash, GatekeeperPolicy::Advisory, || {
                invocations += 1;
                parse_spctl_assessment(
                    "",
                    "/path: rejected\nsource=Unnotarized Developer ID\n",
                    false,
                )
                .classify_for_policy(&dev_id_info, GatekeeperPolicy::Advisory)
            });
            assert!(
                matches!(res, GatekeeperAssessment::Advisory { .. }),
                "DF-701: local Developer ID unnotarized under Advisory must be Advisory, got {res:?}"
            );
            assert!(!res.is_blocking(&dev_id_info.bundle_id, GatekeeperPolicy::Advisory));
            let note = res.diagnostic_note(&dev_id_info.bundle_id).unwrap();
            assert!(note.contains("advisory"), "{note}");
        }
        assert_eq!(invocations, 1, "spctl must run once per (cdhash, policy)");

        // 2. Different policy on the same cdhash runs once more and caches separately.
        let release_info = CodeSignatureInfo {
            bundle_id: "si.goat.goat2.computer-use".into(),
            cdhash: "deadbeef01234567".into(),
            team_id: Some(GOAT_DEVELOPER_ID_TEAM.into()),
        };
        let enforced = cache.get_or_assess(
            &release_info.cdhash,
            GatekeeperPolicy::EnforceRelease,
            || {
                invocations += 1;
                parse_spctl_assessment(
                    "",
                    "/path: rejected\nsource=Unnotarized Developer ID\n",
                    false,
                )
                .classify_for_policy(&release_info, GatekeeperPolicy::EnforceRelease)
            },
        );
        assert!(matches!(enforced, GatekeeperAssessment::Rejected { .. }));
        assert!(enforced.is_blocking(&release_info.bundle_id, GatekeeperPolicy::EnforceRelease));
        assert_eq!(invocations, 2);

        // 3. Warn rate-limit fires strictly once per (cdhash, pid), suppressing 121x spam.
        let pid = 4242;
        let mut warns = 0usize;
        for _ in 0..121 {
            if cache.record_warn_once(&dev_id_info.cdhash, pid) {
                warns += 1;
            }
        }
        assert_eq!(
            warns, 1,
            "Gatekeeper WARN must fire once per (cdhash, process)"
        );
        assert!(
            cache.record_warn_once("differentcdhash99", pid),
            "different cdhash gets its own single warning"
        );
    }

    #[test]
    fn windows_preflight_blocks_elevated_unknown_elevation_secure_desktop_and_disconnected_rdp() {
        // 1. Elevated driver (ADR-0023 violation) blocks.
        let elevated_status: PermissionStatus = serde_json::from_value(json!({
            "elevated": true,
            "integrity_level": "High",
            "integrity_level_rid": 12288,
            "uia": true,
            "input_desktop": "Default",
            "connect_state": "active"
        }))
        .unwrap();
        let elevated_diag =
            probe_windows_preflight_with_status(None, None, elevated_status.windows.as_deref());
        assert!(elevated_diag.has_blocking());
        assert!(
            elevated_diag
                .diagnostic_note()
                .unwrap()
                .contains("Administrator")
        );

        // 2. Windows driver answered without `elevated` -> fail-closed blocking.
        let unknown_elev: PermissionStatus = serde_json::from_value(json!({
            "uia": true,
            "post_message": true
        }))
        .unwrap();
        let unknown_diag =
            probe_windows_preflight_with_status(None, None, unknown_elev.windows.as_deref());
        assert!(unknown_diag.has_blocking());
        assert!(
            unknown_diag
                .diagnostic_note()
                .unwrap()
                .contains("fail-closed")
        );

        // 3. Secure desktop (`Winlogon` / UAC) blocks and sets `secure_desktop = true`.
        let locked_status: PermissionStatus = serde_json::from_value(json!({
            "elevated": false,
            "uia": true,
            "inputDesktop": "Winlogon",
            "connectState": "active"
        }))
        .unwrap();
        let locked_diag =
            probe_windows_preflight_with_status(None, None, locked_status.windows.as_deref());
        assert!(locked_diag.has_blocking());
        assert!(locked_diag.secure_desktop);
        assert!(locked_diag.diagnostic_note().unwrap().contains("Winlogon"));

        // 4. Disconnected RDP session blocks.
        let disconnected_status: PermissionStatus = serde_json::from_value(json!({
            "elevated": false,
            "uia": true,
            "input_desktop": "Default",
            "connect_state": "disconnected"
        }))
        .unwrap();
        let disc_diag =
            probe_windows_preflight_with_status(None, None, disconnected_status.windows.as_deref());
        assert!(disc_diag.has_blocking());
        assert!(!disc_diag.secure_desktop);
        assert!(
            disc_diag
                .diagnostic_note()
                .unwrap()
                .contains("disconnected")
        );

        // 5. Healthy unelevated Default desktop with UIA passes cleanly.
        let healthy_status: PermissionStatus = serde_json::from_value(json!({
            "elevated": false,
            "uia": true,
            "input_desktop": "Default",
            "connect_state": "active",
            "session_interactive": true
        }))
        .unwrap();
        let healthy_diag =
            probe_windows_preflight_with_status(None, None, healthy_status.windows.as_deref());
        assert!(!healthy_diag.has_blocking());
        assert!(!healthy_diag.secure_desktop);
    }

    #[test]
    fn linux_preflight_blocks_gnome50_missing_dbus_disabled_wayland_and_reports_uinput_xvfb_atspi()
    {
        assert_eq!(parse_gnome_shell_major("GNOME Shell 50.1\n"), Some(50));
        assert_eq!(parse_gnome_shell_major("GNOME Shell 49.0"), Some(49));
        assert_eq!(parse_gnome_shell_major("not gnome"), None);

        // 1. GNOME 50+ on pure Wayland blocks and suppresses `install.sh` guidance.
        let gnome50 = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            xdg_session_type: Some("wayland".into()),
            wayland_display: Some("wayland-0".into()),
            xdg_current_desktop: Some("ubuntu:GNOME".into()),
            gnome_shell_major: Some(50),
            gnome_winrects_installed: Some(false),
            dbus_session_bus_present: Some(true),
            ..Default::default()
        });
        assert!(gnome50.has_blocking());
        let note = gnome50.diagnostic_note().unwrap();
        assert!(note.contains("GNOME Shell 50"), "{note}");
        assert!(
            !note.contains("install.sh"),
            "GNOME 50+ must suppress winrects install.sh advisory: {note}"
        );

        // 2. Missing DBUS_SESSION_BUS_ADDRESS blocks.
        let no_dbus = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            xdg_session_type: Some("x11".into()),
            display: Some(":0".into()),
            dbus_session_bus_present: Some(false),
            ..Default::default()
        });
        assert!(no_dbus.has_blocking());
        assert!(
            no_dbus
                .diagnostic_note()
                .unwrap()
                .contains("DBUS_SESSION_BUS_ADDRESS")
        );

        // 3. X11 non-writable /dev/uinput + Xvfb + missing gdbus AT-SPI advisories.
        let x11_diag = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            xdg_session_type: Some("x11".into()),
            display: Some(":99".into()),
            dbus_session_bus_present: Some(true),
            uinput_writable: Some(false),
            is_xvfb: Some(true),
            atspi_ok: Some(false),
            gdbus_available: Some(false),
            ..Default::default()
        });
        assert!(!x11_diag.has_blocking());
        let note = x11_diag.diagnostic_note().unwrap();
        assert!(note.contains("/dev/uinput"), "{note}");
        assert!(note.contains("Xvfb"), "{note}");
        assert!(note.contains("gdbus"), "{note}");

        // 4. SSH env hydrated via `merge_linux_systemd_display_env` passes `probe_linux_preflight_from_env`.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let rt = tempfile::tempdir().unwrap();
            std::fs::set_permissions(rt.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
            let mut env: Vec<(String, String)> = Vec::new();
            let systemd_out = format!(
                "WAYLAND_DISPLAY=wayland-0\nXDG_SESSION_TYPE=wayland\nXDG_RUNTIME_DIR={}\nDBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus\n",
                rt.path().display()
            );
            super::super::driver::merge_linux_systemd_display_env(&mut env, &systemd_out);
            let linux_status = LinuxPermissionStatus {
                wayland: Some(true),
                wayland_enabled: Some(true),
                atspi: Some(true),
                toolkit_accessibility: Some(true),
                ..Default::default()
            };
            let diag = probe_linux_preflight_from_env(
                &env,
                None,
                None,
                Some(&linux_status),
                None,
                None,
                None,
                Some(true),
            );
            assert!(
                !diag.has_blocking(),
                "hydrated SSH env should pass: {diag:?}"
            );
        }
    }

    #[test]
    fn non_macos_grant_steps_and_errors_never_leak_macos_copy() {
        for os in ["windows", "linux"] {
            let steps = grant_steps_for_os(
                &[Permission::Accessibility, Permission::ScreenRecording],
                "GOAT 2",
                os,
            )
            .join(" ");
            assert!(!steps.contains("macOS"), "{os}: {steps}");
            assert!(!steps.contains("System Settings"), "{os}: {steps}");
            let err = not_ready_error_for_os(&[Permission::ScreenRecording], "GOAT 2", os);
            assert!(!err.message.contains("macOS"), "{os}: {}", err.message);
        }
    }

    #[test]
    fn bundle_display_name_and_sanitization_derive_channel_app_names() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("GOAT 2 Computer Use (Nightly).app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleDisplayName</key>
  <string>GOAT 2 Computer Use (Nightly)</string>
  <key>CFBundleName</key>
  <string>Fallback Name</string>
</dict></plist>"#,
        )
        .unwrap();
        assert_eq!(
            read_bundle_display_name(&app).as_deref(),
            Some("GOAT 2 Computer Use (Nightly)")
        );
        assert_eq!(
            sanitize_helper_app_dir_name("GOAT 2 Computer Use (Nightly)").as_deref(),
            Some("GOAT 2 Computer Use (Nightly).app")
        );
        assert_eq!(
            sanitize_helper_app_dir_name("GOAT 2 Computer Use.app").as_deref(),
            Some("GOAT 2 Computer Use.app")
        );
        assert_eq!(sanitize_helper_app_dir_name("../evil"), None);
        assert_eq!(sanitize_helper_app_dir_name("a/b"), None);
        assert_eq!(sanitize_helper_app_dir_name("   "), None);
    }

    #[test]
    fn parse_plist_xml_string_never_bleeds_across_empty_or_non_string_values() {
        let empty_display = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleDisplayName</key>
  <string/>
  <key>CFBundleName</key>
  <string>Fallback</string>
</dict></plist>"#;
        assert_eq!(
            parse_plist_xml_string(empty_display, "CFBundleDisplayName"),
            None,
            "self-closing <string/> must not bleed into the next sibling key's <string>"
        );
        assert_eq!(
            parse_plist_xml_string(empty_display, "CFBundleName").as_deref(),
            Some("Fallback")
        );

        let non_string_display = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleDisplayName</key>
  <true/>
  <key>CFBundleIdentifier</key>
  <string>si.goat.goat2.computer-use</string>
</dict></plist>"#;
        assert_eq!(
            parse_plist_xml_string(non_string_display, "CFBundleDisplayName"),
            None,
            "non-string value must not bleed into a sibling key's <string>"
        );

        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("Fallback.app");
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(app.join("Contents/Info.plist"), empty_display).unwrap();
        assert_eq!(read_bundle_display_name(&app).as_deref(), Some("Fallback"));

        let app_bad = dir.path().join("Bad.app");
        std::fs::create_dir_all(app_bad.join("Contents")).unwrap();
        std::fs::write(app_bad.join("Contents/Info.plist"), non_string_display).unwrap();
        assert_eq!(read_bundle_display_name(&app_bad), None);
    }

    #[test]
    fn screen_recording_guide_gate_emits_once_per_session_with_exact_display_name_and_bundle_path()
    {
        let gate = ScreenRecordingGuideGate::new();
        let bundle = std::path::Path::new(
            "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app",
        );

        let first = gate
            .evaluate(
                "sess-1",
                false,
                "GOAT 2 Computer Use (Nightly)",
                Some(bundle),
            )
            .expect("first denied call returns guide details");
        assert!(first.show_permission_guide);
        assert_eq!(first.display_name, "GOAT 2 Computer Use (Nightly)");
        assert_eq!(
            first.bundle_path.as_deref(),
            Some(
                "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app"
            )
        );
        assert_eq!(first.settings_pane, "Screen & System Audio Recording");
        assert!(first.next_step.contains("GOAT 2 Computer Use (Nightly)"));
        assert!(
            first
                .next_step
                .contains("Contents/Helpers/GOAT 2 Computer Use (Nightly).app")
        );

        // Repeated calls in the same session suppress the guide flag to prevent TCC prompt loops.
        let second = gate
            .evaluate(
                "sess-1",
                false,
                "GOAT 2 Computer Use (Nightly)",
                Some(bundle),
            )
            .expect("subsequent denied call still returns details");
        assert!(!second.show_permission_guide);
        assert_eq!(second.display_name, first.display_name);

        // An independent session still shows the guide once.
        let err = gate.to_surface_error("sess-2", "GOAT 2 Computer Use (Nightly)", Some(bundle));
        let details = err.details.expect("error details");
        assert_eq!(details["showPermissionGuide"], json!(true));
        assert_eq!(
            details["displayName"],
            json!("GOAT 2 Computer Use (Nightly)")
        );
        assert_eq!(
            details["bundlePath"],
            json!(
                "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app"
            )
        );
        let err_repeat =
            gate.to_surface_error("sess-2", "GOAT 2 Computer Use (Nightly)", Some(bundle));
        assert_eq!(
            err_repeat.details.unwrap()["showPermissionGuide"],
            json!(false)
        );

        // Granting permission clears the session gate so a future revocation can guide once again.
        assert!(
            gate.evaluate(
                "sess-1",
                true,
                "GOAT 2 Computer Use (Nightly)",
                Some(bundle)
            )
            .is_none()
        );
        let after_revoke = gate
            .evaluate(
                "sess-1",
                false,
                "GOAT 2 Computer Use (Nightly)",
                Some(bundle),
            )
            .unwrap();
        assert!(after_revoke.show_permission_guide);
    }
    /// The session part of the Linux preflight that readiness runs before it starts any driver
    /// (pure: an env list and XDG_RUNTIME_DIR's metadata; no X11 or Wayland server needed).
    #[test]
    fn linux_session_gate_refuses_headless_sessions_and_keeps_real_desktops() {
        let runtime = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        let runtime_dir = runtime.path().to_string_lossy().into_owned();
        let env = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        };
        let bus = ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus");
        let rt = ("XDG_RUNTIME_DIR", runtime_dir.as_str());
        for (pairs, expected) in [
            // SSH or a headless service: no display at all, whatever else is set.
            (vec![], Some("no_display")),
            (
                vec![bus, rt, ("XDG_SESSION_TYPE", "tty")],
                Some("no_display"),
            ),
            (vec![bus, rt, ("DISPLAY", "  ")], Some("no_display")),
            // A session type without its display variable.
            (
                vec![bus, rt, ("XDG_SESSION_TYPE", "wayland"), ("DISPLAY", ":0")],
                Some("display_unavailable"),
            ),
            (
                vec![
                    bus,
                    rt,
                    ("XDG_SESSION_TYPE", "x11"),
                    ("WAYLAND_DISPLAY", "wayland-0"),
                ],
                Some("display_unavailable"),
            ),
            // A display but no session bus, or no usable runtime dir.
            (
                vec![rt, ("DISPLAY", ":0")],
                Some("dbus_session_unavailable"),
            ),
            (
                vec![bus, ("DISPLAY", ":0")],
                Some("xdg_runtime_dir_invalid"),
            ),
            (
                vec![
                    bus,
                    ("DISPLAY", ":0"),
                    ("XDG_RUNTIME_DIR", "/nonexistent/goat2-r4"),
                ],
                Some("xdg_runtime_dir_invalid"),
            ),
            // Real desktops pass: X11, Wayland, XWayland, and compositors launched from a TTY.
            (
                vec![bus, rt, ("XDG_SESSION_TYPE", "x11"), ("DISPLAY", ":0")],
                None,
            ),
            (
                vec![
                    bus,
                    rt,
                    ("XDG_SESSION_TYPE", "wayland"),
                    ("WAYLAND_DISPLAY", "wayland-0"),
                ],
                None,
            ),
            (
                vec![
                    bus,
                    rt,
                    ("XDG_SESSION_TYPE", "wayland"),
                    ("WAYLAND_DISPLAY", "wayland-0"),
                    ("DISPLAY", ":0"),
                ],
                None,
            ),
            (
                vec![
                    bus,
                    rt,
                    ("XDG_SESSION_TYPE", "tty"),
                    ("SWAYSOCK", "/run/sway.sock"),
                ],
                None,
            ),
            (vec![bus, rt, ("HYPRLAND_INSTANCE_SIGNATURE", "abc")], None),
            (vec![bus, rt, ("NIRI_SOCKET", "/run/niri.sock")], None),
        ] {
            assert_eq!(linux_session_gate(&env(&pairs)), expected, "{pairs:?}");
        }

        // An SSH shell hydrated from `systemctl --user show-environment` passes like the desktop.
        let mut ssh = env(&[("XDG_SESSION_TYPE", "tty")]);
        assert_eq!(linux_session_gate(&ssh), Some("no_display"));
        let systemd = format!(
            "DISPLAY=:0\nXDG_SESSION_TYPE=x11\nDBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus\nXDG_RUNTIME_DIR={runtime_dir}\n"
        );
        ssh.retain(|(k, _)| k != "XDG_SESSION_TYPE");
        super::super::driver::merge_linux_systemd_display_env(&mut ssh, &systemd);
        assert_eq!(linux_session_gate(&ssh), None, "{ssh:?}");

        // Every gate code has its own next step.
        for code in [
            "no_display",
            "display_unavailable",
            "dbus_session_unavailable",
            "xdg_runtime_dir_invalid",
            "wayland_session_unsupported",
            "wayland_backend_disabled",
        ] {
            let step = linux_preflight_next_step(code);
            assert!(step.contains("nothing was sent"), "{code}: {step}");
            assert_ne!(step, linux_preflight_next_step("other"), "{code}");
            assert_eq!(
                crate::cua::refusal_routing::classify_refusal_tier(Some(code), code),
                crate::cua::refusal_routing::RefusalTier::HardBlock,
                "{code}"
            );
        }
    }

    #[test]
    fn linux_preflight_names_the_driver_dependent_blocks() {
        let wayland = LinuxPreflightSnapshot {
            xdg_session_type: Some("wayland".into()),
            wayland_display: Some("wayland-0".into()),
            xdg_current_desktop: Some("GNOME".into()),
            dbus_session_bus_present: Some(true),
            ..LinuxPreflightSnapshot::default()
        };
        let gnome50 = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            gnome_shell_major: Some(50),
            ..wayland.clone()
        });
        assert_eq!(gnome50.blocking_code, Some("wayland_session_unsupported"));
        let disabled = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            gnome_shell_major: Some(47),
            wayland_enabled: Some(false),
            ..wayland.clone()
        });
        assert_eq!(disabled.blocking_code, Some("wayland_backend_disabled"));
        let ready = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            gnome_shell_major: Some(47),
            wayland_enabled: Some(true),
            ..wayland
        });
        assert!(!ready.has_blocking());
        assert_eq!(ready.blocking_code, None);
        // The first blocking issue names the code.
        let headless = evaluate_linux_preflight(&LinuxPreflightSnapshot {
            dbus_session_bus_present: Some(false),
            xdg_runtime_dir_issue: Some("XDG_RUNTIME_DIR is unset".into()),
            ..LinuxPreflightSnapshot::default()
        });
        assert_eq!(headless.blocking_code, Some("no_display"));
    }
}
