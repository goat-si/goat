use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

const TOOL_VERSIONS_JSON: &str =
    include_str!("../../../../../apps/server/src/device/deviceToolVersions.json");

pub const DEVICE_HUB_PACKAGE: &str = "expo-device-hub";

pub(super) const HUB_ENTRY: &[&str] = &["dist", "server", "cli.mjs"];

/// Exact pinned tool versions loaded from `deviceToolVersions.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PinnedToolVersions {
    #[serde(rename = "expo-device-hub")]
    pub expo_device_hub: String,
}

/// Which managed device tool to operate on.
///
/// `Agent` is retained only for wire compatibility with mixed-version Pen peers; the external
/// agent CLI is retired and `Agent` operations are no-ops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceToolKind {
    Hub,
    Agent,
}

/// Resolved filesystem paths for one pinned tool installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceToolPaths {
    pub install_dir: PathBuf,
    pub entry_path: PathBuf,
    pub sentinel_path: PathBuf,
}

/// Helper binaries bundled inside `expo-device-hub`'s vendored `serve-sim`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceHelperPaths {
    pub serve_sim_ax_settings: Option<PathBuf>,
    pub serve_sim_cli: Option<PathBuf>,
}

pub(super) struct ToolSpec {
    pub(super) name: &'static str,
    pub(super) version: &'static str,
    pub(super) entry: &'static [&'static str],
}

/// Return the compile-time pinned tool versions from `deviceToolVersions.json`.
pub fn pinned_versions() -> &'static PinnedToolVersions {
    static VERSIONS: OnceLock<PinnedToolVersions> = OnceLock::new();
    VERSIONS.get_or_init(|| {
        serde_json::from_str::<PinnedToolVersions>(TOOL_VERSIONS_JSON)
            .expect("embedded deviceToolVersions.json must be valid")
    })
}

pub fn device_hub_version() -> &'static str {
    &pinned_versions().expo_device_hub
}

pub(super) fn hub_spec() -> ToolSpec {
    ToolSpec {
        name: DEVICE_HUB_PACKAGE,
        version: device_hub_version(),
        entry: HUB_ENTRY,
    }
}

pub(super) fn version_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[a-zA-Z0-9.-]+)?$").expect("valid semver regex")
    })
}

/// Compute paths for a specific tool name + version under `data_dir`.
pub fn tool_paths_for(
    data_dir: &Path,
    package: &str,
    version: &str,
    entry: &[&str],
) -> DeviceToolPaths {
    let install_dir = data_dir.join("tools").join(package).join(version);
    let mut entry_path = install_dir.join("node_modules").join(package);
    for segment in entry {
        entry_path.push(segment);
    }
    let sentinel_path = install_dir.join(".install-complete");
    DeviceToolPaths {
        install_dir,
        entry_path,
        sentinel_path,
    }
}

/// Paths for the pinned `expo-device-hub` installation.
pub fn hub_tool_paths(data_dir: &Path) -> DeviceToolPaths {
    let spec = hub_spec();
    tool_paths_for(data_dir, spec.name, spec.version, spec.entry)
}

/// State directory for local device hub metadata (`hub.json`).
pub fn device_state_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("device")
}

/// Resolve `serve-sim` helper paths inside an installed `expo-device-hub` directory.
pub fn resolve_helper_paths(hub_paths: &DeviceToolPaths) -> DeviceHelperPaths {
    let serve_sim_dist = hub_paths
        .install_dir
        .join("node_modules")
        .join(DEVICE_HUB_PACKAGE)
        .join("vendor")
        .join("serve-sim")
        .join("dist");
    let ax = serve_sim_dist.join("simax").join("serve-sim-ax-settings");
    let cli = serve_sim_dist.join("serve-sim.js");
    DeviceHelperPaths {
        serve_sim_ax_settings: ax.is_file().then_some(ax),
        serve_sim_cli: cli.is_file().then_some(cli),
    }
}

/// Expected staging directory path inside `<dataDir>/tools/<pkg>/.staging-<nonce>`.
pub fn staging_dir_path(install_dir: &Path, nonce: &str) -> PathBuf {
    let parent = install_dir.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!(".staging-{nonce}"))
}

/// Verify both the entry file and the `.install-complete` sentinel match `version`.
pub fn is_tool_installed_at(paths: &DeviceToolPaths, version: &str) -> bool {
    if !paths.entry_path.is_file() {
        return false;
    }
    match std::fs::read_to_string(&paths.sentinel_path) {
        Ok(raw) => raw.trim() == version,
        Err(_) => false,
    }
}

pub fn is_device_hub_installed(data_dir: &Path) -> bool {
    let paths = hub_tool_paths(data_dir);
    is_tool_installed_at(&paths, device_hub_version())
}
