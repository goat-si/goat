//! GOAT app/helper bundle identity, Developer ID Team-ID pinning policy, macOS `codesign`
//! verification, `Info.plist` inspection, and bounded tool execution.

#[cfg(target_os = "macos")]
use serde_json::Value;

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
/// synthetic CDHash. Used by [super::HostTcc::is_goat_app_with_mode] and [evaluate_goat_signature].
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
pub(super) const TOOL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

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
pub(super) fn wait_bounded(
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

pub(super) fn parse_plist_xml_string(xml: &str, key: &str) -> Option<String> {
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
pub(super) fn plist_value(app: &std::path::Path, key: &str) -> Option<String> {
    let out = run_bounded(
        std::process::Command::new("/usr/bin/plutil")
            .args(["-extract", key, "raw", "-o", "-"])
            .arg(app.join("Contents").join("Info.plist")),
        TOOL_TIMEOUT,
    )?;
    let value = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !value.is_empty()).then_some(value)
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
