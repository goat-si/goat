//! Which connected browser profile a call on the Chrome engine means, and what to do when none is ready.

use super::*;
use crate::chrome_bridge::installer::{self, BridgeChannel, InstallEnv};

/// The browserFamily the extension reports when it runs in Aside.
const ASIDE_FAMILY: &str = "aside";

const NEXT_START_HOST: &str =
    "Start GOAT host with Chrome bridge enabled and run `goat2-host chrome-bridge install`.";
const NEXT_INSTALL: &str = "Run `goat2-host chrome-bridge install` (add `--extension-id <id>` for an extension loaded from a folder), then restart that browser.";
const NEXT_CONNECT: &str =
    "Open Chrome or Aside with the GOAT Browser Bridge extension enabled so it connects to GOAT.";

impl ChromeExtensionEngine {
    pub(in crate::screen) fn connection_step(
        requested: &BrowserEngine,
        connected: &[ConnectedProfileInfo],
    ) -> &'static str {
        if connected.is_empty() {
            "No Chrome or Aside profile is connected to GOAT. Open the requested browser with the GOAT Browser Bridge extension enabled. Run `goat2-host chrome-bridge doctor` to check the bridge setup."
        } else if *requested == BrowserEngine::Chrome && connected.iter().all(is_aside) {
            r#"No Chrome profile is connected. Aside is connected. Use engine: "aside" to work in Aside, or connect Chrome with the GOAT Browser Bridge extension enabled."#
        } else {
            "The requested browser profile is not connected. Open that profile with the GOAT Browser Bridge extension enabled."
        }
    }

    /// Diagnoses Chrome extension readiness, optionally narrowed to a requested `profile` label/key.
    pub async fn diagnose_for_profile(&self, profile: Option<&str>) -> EngineDiagnosis {
        let checked_at = Utc::now().to_rfc3339();
        let make = |state: EngineDiagnosisState, next_step: Option<String>| EngineDiagnosis {
            device: self.device.clone(),
            engine: BrowserEngine::Chrome,
            state,
            next_step,
            checked_at: checked_at.clone(),
        };
        let Some(broker) = &self.broker else {
            return make(
                EngineDiagnosisState::NotRunning,
                Some(NEXT_START_HOST.to_owned()),
            );
        };
        match broker.resolve_profile(profile) {
            Ok(_) => make(EngineDiagnosisState::Ready, None),
            Err(ChromeBridgeError::ExtensionNotConnected) => {
                let next = if self.manifests_installed() {
                    NEXT_CONNECT
                } else {
                    NEXT_INSTALL
                };
                make(
                    EngineDiagnosisState::ExtensionNotConnected,
                    Some(next.to_owned()),
                )
            }
            Err(ChromeBridgeError::ProfileSelectionRequired { profiles }) => {
                let labels = format_profile_labels(&profiles);
                make(
                    EngineDiagnosisState::ProfileSelectionRequired,
                    Some(format!(
                        "Multiple Chrome profiles are connected ({labels}); pass `profile` (e.g. profile: \"{}\").",
                        profiles
                            .first()
                            .map(|p| p.profile_label.as_str())
                            .unwrap_or("Work")
                    )),
                )
            }
            Err(ChromeBridgeError::ProfileNotFound(wanted)) => {
                let connected = broker.connected_profiles();
                let labels = format_profile_labels(&connected);
                let step = if connected.is_empty() {
                    NEXT_CONNECT.to_owned()
                } else {
                    format!(
                        "Chrome profile `{wanted}` is not connected. Connected profiles: {labels}."
                    )
                };
                make(EngineDiagnosisState::ProfileSelectionRequired, Some(step))
            }
            Err(ChromeBridgeError::Remote { code, .. })
                if matches!(
                    code.as_str(),
                    "version_mismatch" | "extension_update_required" | "host_update_required"
                ) =>
            {
                make(
                    EngineDiagnosisState::VersionMismatch,
                    Some(
                        "Update the GOAT Browser Bridge extension and GOAT host to matching protocol versions."
                            .to_owned(),
                    ),
                )
            }
            Err(_) => make(
                EngineDiagnosisState::NotRunning,
                Some(NEXT_CONNECT.to_owned()),
            ),
        }
    }

    fn manifests_installed(&self) -> bool {
        let Some(dir) = &self.data_dir else {
            return true;
        };
        InstallEnv::from_system(dir.clone(), None)
            .map(|env| {
                installer::status(&env, BridgeChannel::for_data_dir(dir))
                    .browsers
                    .iter()
                    .any(|b| b.installed)
            })
            .unwrap_or(true)
    }
}

pub(in crate::screen::engines) fn format_profile_labels<'a>(
    profiles: impl IntoIterator<Item = &'a ConnectedProfileInfo>,
) -> String {
    profiles
        .into_iter()
        // A stored reason must not hold an address, and a label is free text.
        .map(|p| p.profile_label.replace("://", ":"))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(in crate::screen::engines) fn is_aside(profile: &ConnectedProfileInfo) -> bool {
    profile.browser_family.eq_ignore_ascii_case(ASIDE_FAMILY)
}

/// Derives the user-facing browser engine for a connected extension profile from `browser_family`.
pub(in crate::screen::engines) fn engine_for_profile(
    profile: &ConnectedProfileInfo,
) -> BrowserEngine {
    if is_aside(profile) {
        BrowserEngine::Aside
    } else {
        BrowserEngine::Chrome
    }
}

/// Strips any leading `<family>:` from `profile_key` (e.g. `chrome:0a1b2c3d` -> `0a1b2c3d`) so
/// tab IDs format cleanly as `<engine>:<8hex>:<external_tab_id>` without double prefixes.
pub(in crate::screen::engines) fn short_profile_token(profile_key: &str) -> String {
    let raw = profile_key
        .split_once(':')
        .map_or(profile_key, |(_, rest)| rest);
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(14)
        .collect()
}

pub(in crate::screen::engines) fn format_tab_id_for_engine(
    engine: &BrowserEngine,
    profile_key: &str,
    external_tab_id: i64,
) -> String {
    let prefix = match engine {
        BrowserEngine::Aside => "aside",
        _ => "chrome",
    };
    let short = short_profile_token(profile_key);
    if short.is_empty() {
        format!("{prefix}:{external_tab_id}")
    } else {
        format!("{prefix}:{short}:{external_tab_id}")
    }
}

pub(in crate::screen::engines) fn format_tab_id_for_profile(
    info: &ConnectedProfileInfo,
    external_tab_id: i64,
) -> String {
    format_tab_id_for_engine(
        &engine_for_profile(info),
        &info.profile_key,
        external_tab_id,
    )
}

/// Legacy double-prefixed tab ID shape (`chrome:chrome<8hex>:<id>`) kept for backward-compatible matching.
pub(in crate::screen::engines) fn format_legacy_tab_id(
    profile_key: &str,
    external_tab_id: i64,
) -> String {
    let short: String = profile_key
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(14)
        .collect();
    if short.is_empty() {
        format!("chrome:{external_tab_id}")
    } else {
        format!("chrome:{short}:{external_tab_id}")
    }
}

pub(crate) fn parse_external_tab_id(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if let Ok(n) = trimmed.parse::<i64>()
        && n > 0
    {
        return Some(n);
    }
    if let Some(rest) = trimmed
        .strip_prefix("chrome:")
        .or_else(|| trimmed.strip_prefix("aside:"))
    {
        let tail = rest.rsplit(':').next()?;
        let n = tail.parse::<i64>().ok()?;
        return (n > 0).then_some(n);
    }
    None
}

/// Infers the external engine from a tab ID when `engine` was omitted:
/// `aside:...` -> `BrowserEngine::Aside`, `chrome:...` or positive integer -> `BrowserEngine::Chrome`.
pub(crate) fn external_tab_id_engine(raw: &str) -> Option<BrowserEngine> {
    parse_external_tab_id(raw)?;
    let trimmed = raw.trim();
    if trimmed.starts_with("aside:") {
        Some(BrowserEngine::Aside)
    } else {
        Some(BrowserEngine::Chrome)
    }
}

fn profile_matches_tab_id(profile: &ConnectedProfileInfo, raw: &str, number: i64) -> bool {
    if format_tab_id_for_profile(profile, number) == raw {
        return true;
    }
    if format_legacy_tab_id(&profile.profile_key, number) == raw {
        return true;
    }
    if is_aside(profile) {
        let short = short_profile_token(&profile.profile_key);
        let legacy_chrome_key = format!("chrome:{short}");
        if format_legacy_tab_id(&legacy_chrome_key, number) == raw
            || format_tab_id_for_engine(&BrowserEngine::Chrome, &profile.profile_key, number) == raw
        {
            return true;
        }
    }
    false
}

/// The key of the one connected profile a call means. `aside` accepts only Aside, `wanted` is a profile key or label,
/// and a `<engine>:<profile>:<tab>` id accepts only the profile it was minted for. A Chrome call that names neither
/// leaves Aside out, and a label both have means Chrome's. None when the call goes on without a pin: no Aside for
/// `aside`, or nothing connected to open in.
pub(in crate::screen::engines) fn pinned_profile(
    connected: &[ConnectedProfileInfo],
    aside: bool,
    tab_id: Option<&str>,
    wanted: Option<&str>,
) -> Result<Option<String>, ScreenTabRefusalReason> {
    let minted = tab_id
        .map(str::trim)
        .filter(|id| id.matches(':').count() > 1);
    let mut fit: Vec<&ConnectedProfileInfo> = connected
        .iter()
        .filter(|p| match is_aside(p) {
            true => aside || wanted.is_some() || minted.is_some(),
            false => !aside,
        })
        .collect();
    if fit.is_empty() {
        return if aside || (connected.is_empty() && tab_id.is_none()) {
            Ok(None)
        } else {
            Err(ScreenTabRefusalReason::ExtensionNotConnected)
        };
    }
    if let Some(wanted) = wanted.map(str::trim).filter(|w| !w.is_empty()) {
        if fit.iter().any(|p| p.profile_key == wanted) {
            fit.retain(|p| p.profile_key == wanted);
        } else {
            fit.retain(|p| p.profile_label.eq_ignore_ascii_case(wanted));
            if minted.is_none() && fit.iter().any(|p| !is_aside(p)) {
                fit.retain(|p| !is_aside(p));
            }
        }
        if fit.is_empty() {
            return Err(ScreenTabRefusalReason::ProfileSelectionRequired);
        }
    }
    if let Some(raw) = minted
        && let Some(number) = parse_external_tab_id(raw)
    {
        fit.retain(|p| profile_matches_tab_id(p, raw, number));
        if fit.is_empty() {
            return Err(ScreenTabRefusalReason::StaleTabMention);
        }
    }
    match fit.as_slice() {
        [one] => Ok(Some(one.profile_key.clone())),
        _ => Err(ScreenTabRefusalReason::ProfileSelectionRequired),
    }
}

pub(super) fn is_effecting_request(request: &ScreenTabRequest) -> bool {
    !matches!(
        request,
        ScreenTabRequest::Observe { .. }
            | ScreenTabRequest::Screenshot { .. }
            | ScreenTabRequest::Logs { .. }
            | ScreenTabRequest::ListTabs {}
            | ScreenTabRequest::ListEngineTabs { .. }
            | ScreenTabRequest::SelectTab { .. }
            | ScreenTabRequest::Status { .. }
            | ScreenTabRequest::ReadPage { .. }
            | ScreenTabRequest::Fetch { .. }
            | ScreenTabRequest::VerifyState { .. }
            | ScreenTabRequest::WaitFor { .. }
            | ScreenTabRequest::WaitForFunction { .. }
            | ScreenTabRequest::DomSettle { .. }
            | ScreenTabRequest::WaitForDownload { .. }
            | ScreenTabRequest::Network { .. }
            | ScreenTabRequest::WsFrames { .. }
            | ScreenTabRequest::Analyze { .. }
            | ScreenTabRequest::Pdf { .. }
            | ScreenTabRequest::ExportHar { .. }
            | ScreenTabRequest::Receipt { .. }
    )
}

#[cfg(test)]
mod family_tests {
    use super::*;

    fn profile(family: &str, key: &str, label: &str) -> ConnectedProfileInfo {
        ConnectedProfileInfo {
            profile_key: key.into(),
            profile_label: label.into(),
            instance_id: "1".repeat(32),
            extension_id: "a".repeat(32),
            extension_version: "1.0.0".into(),
            browser_family: family.into(),
            chrome_version: "130.0".into(),
            negotiated_capabilities: Vec::new(),
            file_scheme_access: None,
            attached_tabs: Vec::new(),
        }
    }

    #[test]
    fn engine_identity_clean_tab_ids_and_legacy_matching() {
        let chrome = profile("chrome", "chrome:11111111", "Work");
        let aside = profile("aside", "aside:22222222", "Personal");
        assert_eq!(engine_for_profile(&chrome), BrowserEngine::Chrome);
        assert_eq!(engine_for_profile(&aside), BrowserEngine::Aside);
        assert_eq!(format_tab_id_for_profile(&chrome, 10), "chrome:11111111:10");
        assert_eq!(format_tab_id_for_profile(&aside, 20), "aside:22222222:20");
        assert_eq!(parse_external_tab_id("aside:22222222:20"), Some(20));
        assert_eq!(parse_external_tab_id("chrome:chrome11111111:10"), Some(10));
        assert_eq!(
            external_tab_id_engine("aside:22222222:20"),
            Some(BrowserEngine::Aside)
        );
        assert_eq!(
            external_tab_id_engine("chrome:11111111:10"),
            Some(BrowserEngine::Chrome)
        );
        let connected = [chrome, aside];
        assert_eq!(
            pinned_profile(&connected, false, Some("chrome:chrome22222222:20"), None),
            Ok(Some("aside:22222222".into()))
        );
        assert_eq!(
            pinned_profile(&connected, true, Some("aside:22222222:20"), None),
            Ok(Some("aside:22222222".into()))
        );
        assert_eq!(
            pinned_profile(&connected, true, Some("chrome:11111111:10"), None),
            Err(ScreenTabRefusalReason::StaleTabMention)
        );
    }
}
