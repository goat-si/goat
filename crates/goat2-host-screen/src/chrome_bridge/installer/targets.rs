//! Where each supported browser looks for the bridge, and the paths of this installation.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::BridgeChannel;

/// Target operating system for path discovery (injectable for cross-OS unit tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetOs {
    MacOs,
    Linux,
    Windows,
}

impl TargetOs {
    pub fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        {
            Self::Linux
        }
    }
}

/// One supported Chromium-family browser target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTarget {
    pub id: &'static str,
    pub display_name: &'static str,
    /// Directory whose presence indicates the browser is installed (for POSIX targets).
    pub detect_dir: PathBuf,
    /// Directory where `com.goat.browser_bridge.json` is written (POSIX) or manifest path (Windows).
    pub manifest_dir: PathBuf,
    /// Windows `HKCU` registry subkey (present only on Windows).
    pub windows_registry_key: Option<String>,
}

/// One browser per row: id, display name and its folder under the user's application data.
const MACOS_BROWSERS: &[(&str, &str, &str)] = &[
    ("chrome", "Google Chrome", "Google/Chrome"),
    ("chrome-beta", "Google Chrome Beta", "Google/Chrome Beta"),
    (
        "chrome-canary",
        "Google Chrome Canary",
        "Google/Chrome Canary",
    ),
    (
        "chrome-for-testing",
        "Google Chrome for Testing",
        "Google/Chrome for Testing",
    ),
    ("chromium", "Chromium", "Chromium"),
    ("brave", "Brave", "BraveSoftware/Brave-Browser"),
    ("edge", "Microsoft Edge", "Microsoft Edge"),
    ("arc", "Arc", "Arc/User Data"),
    ("vivaldi", "Vivaldi", "Vivaldi"),
    ("opera", "Opera", "com.operasoftware.Opera"),
    ("aside", "Aside", "Aside"),
];

const LINUX_BROWSERS: &[(&str, &str, &str)] = &[
    ("chrome", "Google Chrome", "google-chrome"),
    ("chrome-beta", "Google Chrome Beta", "google-chrome-beta"),
    (
        "chrome-unstable",
        "Google Chrome Unstable",
        "google-chrome-unstable",
    ),
    (
        "chrome-for-testing",
        "Google Chrome for Testing",
        "google-chrome-for-testing",
    ),
    ("chromium", "Chromium", "chromium"),
    ("brave", "Brave", "BraveSoftware/Brave-Browser"),
    ("edge", "Microsoft Edge", "microsoft-edge"),
    ("vivaldi", "Vivaldi", "vivaldi"),
    ("opera", "Opera", "opera"),
];

/// On Windows the last column is the browser's registry key under HKCU.
const WINDOWS_BROWSERS: &[(&str, &str, &str)] = &[
    ("chrome", "Google Chrome", "Software\\Google\\Chrome"),
    ("chromium", "Chromium", "Software\\Chromium"),
    ("brave", "Brave", "Software\\BraveSoftware\\Brave-Browser"),
    ("edge", "Microsoft Edge", "Software\\Microsoft\\Edge"),
];

/// Injectable environment paths so macOS/Linux/Windows installation logic is testable on any OS.
#[derive(Debug, Clone)]
pub struct InstallEnv {
    pub os: TargetOs,
    pub home_dir: PathBuf,
    pub xdg_config_home: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
    pub data_dir: PathBuf,
    pub host_binary: PathBuf,
}

impl InstallEnv {
    pub fn from_system(data_dir: PathBuf, host_binary: Option<PathBuf>) -> Result<Self, String> {
        let home_dir = goat2_engine_api::home::host_home()
            .ok_or_else(|| "could not determine user home directory".to_owned())?;
        let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let resolved_bin = match host_binary {
            Some(p) => p,
            None => std::env::current_exe()
                .map_err(|e| format!("could not resolve current executable path: {e}"))?,
        };
        Ok(Self {
            os: TargetOs::current(),
            home_dir,
            xdg_config_home,
            local_app_data,
            data_dir,
            host_binary: resolved_bin,
        })
    }

    /// Stable wrapper path referenced by the Chrome Native Messaging manifest `path` field.
    pub fn wrapper_path(&self) -> PathBuf {
        match self.os {
            TargetOs::MacOs | TargetOs::Linux => self
                .data_dir
                .join("chrome-bridge")
                .join("goat2-chrome-native-host"),
            TargetOs::Windows => self
                .windows_bridge_dir()
                .join("goat2-chrome-native-host.exe"),
        }
    }

    /// Windows stable bridge directory (`%LOCALAPPDATA%\GOAT\chrome-bridge`).
    pub fn windows_bridge_dir(&self) -> PathBuf {
        self.local_app_data
            .clone()
            .unwrap_or_else(|| self.home_dir.join("AppData").join("Local"))
            .join("GOAT")
            .join("chrome-bridge")
    }

    /// Enumerate every browser target for `self.os` and `channel`.
    pub fn browser_targets(&self, channel: BridgeChannel) -> Vec<BrowserTarget> {
        let in_data_folders = |root: PathBuf, browsers: &[(&'static str, &'static str, &str)]| {
            browsers
                .iter()
                .map(|(id, display_name, folder)| BrowserTarget {
                    id,
                    display_name,
                    detect_dir: root.join(folder),
                    manifest_dir: root.join(folder).join("NativeMessagingHosts"),
                    windows_registry_key: None,
                })
                .collect()
        };
        match self.os {
            TargetOs::MacOs => in_data_folders(
                self.home_dir.join("Library").join("Application Support"),
                MACOS_BROWSERS,
            ),
            TargetOs::Linux => in_data_folders(
                self.xdg_config_home
                    .clone()
                    .unwrap_or_else(|| self.home_dir.join(".config")),
                LINUX_BROWSERS,
            ),
            TargetOs::Windows => WINDOWS_BROWSERS
                .iter()
                .map(|(id, display_name, registry_key)| BrowserTarget {
                    id,
                    display_name,
                    detect_dir: self.windows_bridge_dir(),
                    manifest_dir: self.windows_bridge_dir(),
                    windows_registry_key: Some(format!(
                        "{registry_key}\\NativeMessagingHosts\\{}",
                        channel.host_name()
                    )),
                })
                .collect(),
        }
    }
}
