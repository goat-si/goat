//! Finding the computer use helper app: bundled helper discovery, its signatures and the enclosing bundle.

use super::*;

/// The helper app that holds computer use's TCC grants and runs the driver as its own child:
/// the host starts its executable in `--mcp` mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperApp {
    pub app: PathBuf,
    pub executable: PathBuf,
    pub bundle_id: String,
    pub source: crate::cua::helper::HelperSource,
}

impl HelperApp {
    /// The helper app at `app`, accepted only when its code signature passes GOAT's Team-ID pin
    /// policy ([crate::cua::permissions::verify_goat_bundle] under
    /// [crate::cua::permissions::BundleTrustMode::AllowAdHocDevOnly]: release/nightly helpers ALWAYS
    /// require [crate::cua::permissions::GOAT_DEVELOPER_ID_TEAM] + strict deep `-R=`; dev helpers
    /// signed with a Team ID pass `-R=` pinned to that team; ad-hoc is allowed only for `.dev`
    /// helpers) and its bundle id is in [HELPER_BUNDLE_IDS].
    pub fn at(app: &Path) -> Option<Self> {
        Self::at_with_mode(
            app,
            crate::cua::permissions::BundleTrustMode::AllowAdHocDevOnly,
        )
    }

    /// Like [HelperApp::at], under an explicit [crate::cua::permissions::BundleTrustMode]. When the
    /// enclosing app is Developer ID signed (even `.dev`), callers pass
    /// [crate::cua::permissions::BundleTrustMode::StrictTeamPin] so ad-hoc helpers are refused.
    #[cfg(target_os = "macos")]
    pub fn at_with_mode(
        app: &Path,
        mode: crate::cua::permissions::BundleTrustMode,
    ) -> Option<Self> {
        Self::at_with_mode_and_sig(app, mode).map(|(helper, _, _)| helper)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn at_with_mode_and_sig(
        app: &Path,
        mode: crate::cua::permissions::BundleTrustMode,
    ) -> Option<(
        Self,
        crate::cua::permissions::CodeSignatureInfo,
        Option<String>,
    )> {
        let info = crate::cua::permissions::read_code_signature(app)?;
        if !HELPER_BUNDLE_IDS.contains(&info.bundle_id.as_str()) {
            return None;
        }
        let requirement =
            crate::cua::permissions::required_goat_requirement(&info, None, mode).ok()?;
        if !crate::cua::permissions::verify_bundle_signature_strict_deep(
            app,
            requirement.as_deref(),
        ) {
            return None;
        }
        let name = crate::cua::permissions::bundle_executable(app)?;
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return None;
        }
        let executable = app.join("Contents").join("MacOS").join(&name);
        let is_regular =
            std::fs::symlink_metadata(&executable).is_ok_and(|meta| meta.file_type().is_file());
        is_regular.then(|| {
            let helper = Self {
                app: app.to_path_buf(),
                executable,
                bundle_id: info.bundle_id.clone(),
                source: crate::cua::helper::HelperSource::Bundled,
            };
            (helper, info, requirement)
        })
    }

    #[cfg(not(target_os = "macos"))]
    pub fn at_with_mode(
        _app: &Path,
        _mode: crate::cua::permissions::BundleTrustMode,
    ) -> Option<Self> {
        None
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn at_with_mode_and_sig(
        _app: &Path,
        _mode: crate::cua::permissions::BundleTrustMode,
    ) -> Option<(
        Self,
        crate::cua::permissions::CodeSignatureInfo,
        Option<String>,
    )> {
        None
    }

    /// The person-facing name of the app the grants belong to.
    pub fn display_name(&self) -> &'static str {
        helper_display_name(&self.bundle_id)
    }
}

/// The person-facing name of a GOAT 2 computer use helper by its bundle id.
pub fn helper_display_name(bundle_id: &str) -> &'static str {
    match bundle_id {
        "si.goat.goat2.dev.computer-use" => "GOAT 2 Computer Use (Dev)",
        "si.goat.goat2.nightly.computer-use" => "GOAT 2 Computer Use (Nightly)",
        _ if bundle_id.ends_with(".dev.computer-use") => "GOAT 2 Computer Use (Dev)",
        _ => "GOAT 2 Computer Use",
    }
}

/// Bundled helper plus already-verified signature metadata so `install_managed_helper` avoids
/// duplicate `codesign` subprocesses (`DF-102`).
#[derive(Debug, Clone)]
pub(crate) struct VerifiedBundledHelper {
    pub helper: HelperApp,
    pub app_sig: Option<crate::cua::permissions::CodeSignatureInfo>,
    pub source_sig: crate::cua::permissions::CodeSignatureInfo,
    pub verified_requirement: Option<String>,
}

/// Finds a verified GOAT 2 helper bundle inside `<app>/Contents/Helpers/`, returning the host app
/// and helper signature info read during discovery so callers do not re-run `codesign` (`DF-102`).
pub(crate) fn find_bundled_helper_with_sigs(app: &Path) -> Option<VerifiedBundledHelper> {
    // The host app's own signature is verified (strict seal, and for GOAT bundle ids the -R= team
    // requirement) before its team decides which helper it may run: fields read from an altered
    // bundle never vouch for a helper.
    #[cfg(target_os = "macos")]
    let app_sig = crate::cua::permissions::signed_bundle_info(
        app,
        crate::cua::permissions::BundleTrustMode::AllowAdHocDevOnly,
    );
    #[cfg(not(target_os = "macos"))]
    let app_sig: Option<crate::cua::permissions::CodeSignatureInfo> = None;

    let mode = crate::cua::permissions::mode_for_enclosing_app(app_sig.as_ref());
    let helpers = app.join("Contents").join("Helpers");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&helpers)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
        .collect();
    found.sort();
    found.iter().find_map(|p| {
        let (helper, source_sig, verified_requirement) = HelperApp::at_with_mode_and_sig(p, mode)?;
        if !bundled_helper_fits_app(app_sig.as_ref(), &source_sig) {
            return None;
        }
        Some(VerifiedBundledHelper {
            helper,
            app_sig: app_sig.clone(),
            source_sig,
            verified_requirement,
        })
    })
}

/// Whether a bundled helper may serve the GOAT app it sits in, given that app's verified
/// signature: the same channel ([crate::cua::permissions::helper_matches_app_channel]) and, for a
/// team-signed app (any maintainer's Dev certificate included), the app's own team
/// ([crate::cua::permissions::helper_team_matches_app]). An app whose signature did not verify
/// vouches for nothing: only a helper signed by the release team
/// ([crate::cua::permissions::GOAT_DEVELOPER_ID_TEAM]) passes then, as before maintainer teams were
/// accepted. A helper that does not fit is skipped, so a later one that does is still found.
pub(crate) fn bundled_helper_fits_app(
    app_sig: Option<&crate::cua::permissions::CodeSignatureInfo>,
    helper_sig: &crate::cua::permissions::CodeSignatureInfo,
) -> bool {
    match app_sig {
        Some(app) => {
            crate::cua::permissions::helper_matches_app_channel(
                &app.bundle_id,
                &helper_sig.bundle_id,
            ) && crate::cua::permissions::helper_team_matches_app(app, helper_sig).is_ok()
        }
        None => {
            helper_sig.team_id.as_deref() == Some(crate::cua::permissions::GOAT_DEVELOPER_ID_TEAM)
        }
    }
}

/// Finds a verified GOAT 2 helper bundle inside `<app>/Contents/Helpers/`.
pub fn find_bundled_helper(app: &Path) -> Option<HelperApp> {
    find_bundled_helper_with_sigs(app).map(|v| v.helper)
}

/// The helper a host uses: in a packaged host, the GOAT 2 helper in its own app's
/// `Contents/Helpers` (ad-hoc and dev helpers run in place); elsewhere the one [HELPER_ENV]
/// names. None when there is none (the host then runs its bundled driver directly).
pub(super) fn find_helper(
    host_exe: Option<&Path>,
    env: Option<std::ffi::OsString>,
) -> Option<HelperApp> {
    let host_exe = host_exe?;
    match enclosing_bundle(host_exe) {
        Some(app) => find_bundled_helper(&app),
        None => env
            .filter(|v| !v.is_empty())
            .and_then(|p| HelperApp::at(Path::new(&p))),
    }
}

/// The `.app` a path lies in (`<X>.app/Contents/...`), outermost first.
pub fn enclosing_bundle(path: &Path) -> Option<PathBuf> {
    let mut built = PathBuf::new();
    let parts: Vec<_> = path.components().collect();
    for (i, part) in parts.iter().enumerate() {
        built.push(part);
        if let std::path::Component::Normal(name) = part
            && Path::new(name).extension().is_some_and(|e| e == "app")
            && matches!(parts.get(i + 1), Some(std::path::Component::Normal(n)) if *n == "Contents")
        {
            return Some(built);
        }
    }
    None
}
