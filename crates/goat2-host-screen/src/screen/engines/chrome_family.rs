//! Which connected browser profile a call on the Chrome engine means, and what to do when none is ready.

use super::*;
use crate::chrome_bridge::installer::{self, BridgeChannel, InstallEnv};

/// The browserFamily the extension reports when it runs in Aside.
const ASIDE_FAMILY: &str = "aside";

const NEXT_START_HOST: &str =
    "Start GOAT host with Chrome bridge enabled and run `goat2-host chrome-bridge install`.";
const NEXT_INSTALL: &str = "Run `goat2-host chrome-bridge install --extension-id <id>` with the id of the installed GOAT Browser Bridge extension, then restart that browser.";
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
    profile.browser_family == ASIDE_FAMILY
}

/// The key of the one connected profile a call means. `aside` accepts only Aside, `wanted` is a profile key or label,
/// and a `chrome:<profile>:<tab>` id accepts only the profile it was minted for. A Chrome call that names neither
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
        fit.retain(|p| format_tab_id(&p.profile_key, number) == raw);
        if fit.is_empty() {
            return Err(ScreenTabRefusalReason::StaleTabMention);
        }
    }
    match fit.as_slice() {
        [one] => Ok(Some(one.profile_key.clone())),
        _ => Err(ScreenTabRefusalReason::ProfileSelectionRequired),
    }
}
