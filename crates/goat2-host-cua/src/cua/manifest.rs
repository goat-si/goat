//! The capability manifest the host writes at each cua-driver start: port of v1
//! packages/shared/src/cuaDriverManifest.ts at 25cd07b7ba5 (ADR-0022, v3 schema of the pinned
//! driver's session_manifest.rs). It is a launch-time ceiling the driver enforces on every call,
//! nested run_steps steps included: which tools exist for GOAT and which apps they may reach. It
//! narrows what an agent can do; it cannot judge intent (approvals and leases do).
//! v1's browser claims are not ported: GOAT 2 agents use GOAT's browser.

/// The tools the host sends: observation, input, batching and the host cursor session. The host
/// is the driver's only client, so a tool no host path sends is excluded below.
pub const ALLOWED_TOOLS: &[&str] = &[
    "check_permissions",
    "list_apps",
    "list_windows",
    "get_window_state",
    // The host permits only read-only system/list operations; it never exposes nested scripts or mutating status-item operations.
    "menu_bar_extras",
    "verify_state",
    "zoom",
    "click",
    "right_click",
    "drag",
    "scroll",
    "move_cursor",
    "type_text",
    "press_key",
    "set_value",
    "select_text",
    "invoke_menu",
    "bring_to_front",
    "launch_app",
    "run_steps",
    "start_session",
    "set_agent_cursor_enabled",
    "set_agent_cursor_motion",
    "set_agent_cursor_theme",
    // New in 0.69.0-goat.1 (upstream trycua/cua v0.69); allowed with its set_agent_cursor_* siblings.
    "set_agent_cursor_badge",
];

/// Tools only the host itself sends, never for an agent: the production manifest allows them so
/// the driver admits the host's own call, and the host refuses them on every agent path
/// (`call_raw`, `call_envelope`). `type_secret` (host secret fill) also needs the per-start host
/// key, and the driver refuses it inside `run_steps`.
pub const HOST_ONLY_TOOLS: &[&str] = &["type_secret"];

/// True for a tool in [HOST_ONLY_TOOLS].
pub fn is_host_only_tool(tool: &str) -> bool {
    HOST_ONLY_TOOLS.contains(&tool)
}

/// Every other tool the pinned driver offers, with why GOAT never allows it. Undeclared tools are
/// refused by the driver too; a test keeps the two lists disjoint and covering the driver's list.
pub const EXCLUDED_TOOLS: &[(&str, &str)] = &[
    ("browser_click", "browser tools need per-origin grants"),
    ("browser_dialog", "browser tools need per-origin grants"),
    (
        "browser_download",
        "saves files to disk; the manifest grants no file paths",
    ),
    (
        "browser_fill_secret",
        "host-only secret fill; secrets stay in GOAT's secret store",
    ),
    ("browser_key", "browser tools need per-origin grants"),
    (
        "browser_motion_policy",
        "browser tools need per-origin grants",
    ),
    ("browser_navigate", "browser tools need per-origin grants"),
    ("browser_pointer", "browser tools need per-origin grants"),
    (
        "browser_prepare",
        "browser tools need per-origin grants a launch-time manifest cannot know, and logged-in profiles are never granted; agents drive browsers as ordinary apps or use GOAT's browser",
    ),
    ("browser_select", "browser tools need per-origin grants"),
    (
        "browser_set_input_files",
        "uploads local files; the manifest grants no file paths",
    ),
    ("browser_type", "browser tools need per-origin grants"),
    (
        "check_for_update",
        "GOAT pins the driver; updates ship only with GOAT",
    ),
    (
        "clipboard_read",
        "returns whatever the person last copied, such as passwords, from outside the admitted apps",
    ),
    (
        "clipboard_write",
        "replaces the person's clipboard and can load local files into it",
    ),
    (
        "double_click",
        "not sent: GOAT clicks with click and a count",
    ),
    (
        "end_session",
        "not sent: the host keeps its cursor session for the driver's life",
    ),
    (
        "get_accessibility_tree",
        "not sent: GOAT reads windows with get_window_state",
    ),
    (
        "get_agent_cursor_state",
        "not sent: the host owns the cursor settings it sets",
    ),
    ("get_browser_state", "browser tools need per-origin grants"),
    (
        "get_config",
        "not sent: driver configuration belongs to GOAT",
    ),
    (
        "get_cursor_position",
        "not sent: GOAT places input from get_window_state",
    ),
    (
        "get_desktop_state",
        "screenshots the whole display, with every other app and GOAT's own windows on it (#1321); get_window_state captures one window",
    ),
    (
        "get_guide",
        "not sent: agents learn the screen API from GOAT, not the driver",
    ),
    ("get_recording_state", "recording is not offered"),
    (
        "get_screen_size",
        "not sent: GOAT places input from get_window_state",
    ),
    (
        "get_session",
        "not sent: the host tracks its own cursor session",
    ),
    (
        "health_report",
        "not sent: GOAT checks readiness with check_permissions",
    ),
    ("hotkey", "not sent: GOAT sends key chords with press_key"),
    ("install_extension", "installs software on the host"),
    ("install_ffmpeg", "installs software on the host"),
    ("kill_app", "not sent: GOAT never quits apps for an agent"),
    (
        "list_sessions",
        "not sent: the host tracks its own cursor session",
    ),
    (
        "move_window_to_current_space",
        "not sent: GOAT never moves or resizes windows",
    ),
    ("page", "deprecated browser compatibility tool"),
    (
        "parse_visual_regions",
        "needs the optional perception extension GOAT does not ship",
    ),
    (
        "replay_trajectory",
        "re-runs recorded actions read from disk",
    ),
    (
        "run_script",
        "not sent: GOAT batches input with run_steps; scripts are never exposed",
    ),
    ("set_config", "driver configuration belongs to GOAT"),
    (
        "set_window_frame",
        "not sent: GOAT never moves or resizes windows",
    ),
    (
        "start_recording",
        "writes recordings to disk; the manifest grants no file paths",
    ),
    (
        "stop_recording",
        "writes recordings to disk; the manifest grants no file paths",
    ),
];

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ListedApp {
    pub bundle_id: Option<String>,
    pub name: Option<String>,
    pub executable: Option<String>,
    pub launch_path: Option<String>,
    pub bundle_executable: Option<String>,
    pub pid: Option<i64>,
    pub windows: Option<Vec<serde_json::Value>>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmittedApp {
    BundleId(String),
    Executable {
        executable: String,
        names: Vec<String>,
    },
}

/// Returns true when `id` is an absolute executable path on Unix (`/…`) or Windows
/// (`C:\…`, `D:/…`, `\\server\share\…`, `\\?\…`), rather than a bundle identifier.
pub fn is_executable_path(id: &str) -> bool {
    let trimmed = id.trim();
    let bytes = trimmed.as_bytes();
    let is_unix_path = trimmed.starts_with('/');
    let is_windows_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    let is_windows_unc = trimmed.starts_with("\\\\");
    is_unix_path || is_windows_drive || is_windows_unc
}

/// Classifies an approved application identifier as either an executable path (Unix absolute path
/// or Windows drive/UNC path) or a bundle identifier.
pub fn admitted_app_from_id(id: String) -> AdmittedApp {
    let trimmed = id.trim();
    if is_executable_path(trimmed) {
        AdmittedApp::Executable {
            executable: trimmed.to_owned(),
            names: Vec::new(),
        }
    } else {
        AdmittedApp::BundleId(trimmed.to_owned())
    }
}
#[derive(Debug)]
pub struct ManifestError;
impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Invalid capability manifest")
    }
}
impl std::error::Error for ManifestError {}

pub fn app_key(id: &str) -> String {
    let s = id.trim();
    if s.starts_with('/') && !s.starts_with("//") {
        return s.to_owned();
    }
    let mut p = s.replace('/', "\\");
    let bytes = p.as_bytes();
    let drive_path =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    if !drive_path && !p.starts_with("\\\\") {
        return s.to_lowercase();
    }
    if p.to_lowercase().starts_with("\\\\?\\unc\\") {
        p = format!("\\\\{}", &p[8..]);
    } else if p.starts_with("\\\\?\\") {
        p = p[4..].to_owned();
    }
    let unc = p.starts_with("\\\\");
    format!(
        "{}{}",
        if unc { "\\\\" } else { "" },
        p.split('\\')
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
            .join("\\")
    )
    .to_lowercase()
}
/// GOAT's own and driver bundle identifiers — excluded even when `include_protected` is true.
pub const GOAT_EXCLUDED_BUNDLE_IDS: &[&str] = &[
    "com.trycua.driver",
    "si.goat.desktop",
    "si.goat.desktop.computer-use",
    "si.goat.desktop.dev",
    "si.goat.desktop.dev.computer-use",
    "si.goat.desktop.nightly",
    "si.goat.desktop.nightly.computer-use",
    "si.goat.goat2",
    "si.goat.goat2.computer-use",
    "si.goat.goat2.dev",
    "si.goat.goat2.dev.computer-use",
    "si.goat.goat2.nightly",
    "si.goat.goat2.nightly.computer-use",
];

/// Protected OS security/authentication prompts, credential vaults, and password managers.
/// Synchronized with `private_mode::DEFAULT_EXCLUDED_MASK_BUNDLES` and Swift `HelperSafety.swift`.
pub const PROTECTED_BUNDLE_IDS: &[&str] = &[
    "com.1password.1password",
    "com.1password.safari",
    "com.agilebits.onepassword7",
    "com.apple.authkitui",
    "com.apple.authorizationhost",
    "com.apple.coreauthd",
    "com.apple.coreauthentication",
    "com.apple.ctkahp",
    "com.apple.keychainaccess",
    "com.apple.localauthentication.uiagent",
    "com.apple.loginwindow",
    "com.apple.passbook",
    "com.apple.passwords",
    "com.apple.screensaver.engine",
    "com.apple.screentimeagent",
    "com.apple.screentimesettingsagent",
    "com.apple.screentimeviewservice",
    "com.apple.screentimewidgetapplication",
    "com.apple.security.authorizationhost",
    "com.apple.securityagent",
    "com.apple.systempreferences",
    "com.apple.tccd",
    "com.apple.usernotificationcenter",
    "com.apple.wallet",
    "com.bitwarden.desktop",
    "com.dashlane.dashlanephonefinal",
    "com.lastpass.lastpass",
    "com.nordsec.nordpass",
    "me.proton.pass.catalyst",
    "me.proton.pass.electron",
    "microsoft.sechealthui",
    "org.keepassxc.keepassxc",
];

/// Canonical single source of truth for all excluded bundle/app identifiers (GOAT + protected OS
/// security/auth/password-manager apps). Consumed by `private_mode.rs` and mirrored in
/// `HelperSafety.swift`.
pub const EXCLUDED_BUNDLE_IDS: &[&str] = &[
    "com.1password.1password",
    "com.1password.safari",
    "com.agilebits.onepassword7",
    "com.apple.authkitui",
    "com.apple.authorizationhost",
    "com.apple.coreauthd",
    "com.apple.coreauthentication",
    "com.apple.ctkahp",
    "com.apple.keychainaccess",
    "com.apple.localauthentication.uiagent",
    "com.apple.loginwindow",
    "com.apple.passbook",
    "com.apple.passwords",
    "com.apple.screensaver.engine",
    "com.apple.screentimeagent",
    "com.apple.screentimesettingsagent",
    "com.apple.screentimeviewservice",
    "com.apple.screentimewidgetapplication",
    "com.apple.security.authorizationhost",
    "com.apple.securityagent",
    "com.apple.systempreferences",
    "com.apple.tccd",
    "com.apple.usernotificationcenter",
    "com.apple.wallet",
    "com.bitwarden.desktop",
    "com.dashlane.dashlanephonefinal",
    "com.lastpass.lastpass",
    "com.nordsec.nordpass",
    "com.trycua.driver",
    "me.proton.pass.catalyst",
    "me.proton.pass.electron",
    "microsoft.sechealthui",
    "org.keepassxc.keepassxc",
    "si.goat.desktop",
    "si.goat.desktop.computer-use",
    "si.goat.desktop.dev",
    "si.goat.desktop.dev.computer-use",
    "si.goat.desktop.nightly",
    "si.goat.desktop.nightly.computer-use",
    "si.goat.goat2",
    "si.goat.goat2.computer-use",
    "si.goat.goat2.dev",
    "si.goat.goat2.dev.computer-use",
    "si.goat.goat2.nightly",
    "si.goat.goat2.nightly.computer-use",
];

/// Returns the canonical slice of excluded bundle/app identifiers for SSOT consumers.
pub fn excluded_bundle_ids() -> &'static [&'static str] {
    EXCLUDED_BUNDLE_IDS
}

/// Sensitive Unix, Windows, and Linux executable basenames (lowercase) excluded by default.
const PROTECTED_EXECUTABLES: &[&str] = &[
    // Unix privilege escalation
    "sudo",
    "su",
    "doas",
    "pkexec",
    // Windows security, UAC, credential UI, lock screen & elevated system tools
    "sechealthui",
    "sechealthui.exe",
    "securityhealthsystray",
    "securityhealthsystray.exe",
    "consent.exe",
    "credentialuibroker",
    "credentialuibroker.exe",
    "credwiz",
    "credwiz.exe",
    "vaultcmd",
    "vaultcmd.exe",
    "regedit",
    "regedit.exe",
    "mmc.exe",
    "taskmgr",
    "taskmgr.exe",
    "logonui",
    "logonui.exe",
    "winlogon",
    "winlogon.exe",
    "runas.exe",
    "netplwiz",
    "netplwiz.exe",
    "gpedit.msc",
    "secpol.msc",
    "lusrmgr.msc",
    "certmgr.msc",
    "1password.exe",
    "bitwarden.exe",
    "keepass.exe",
    "keepassxc.exe",
    // Windows and Linux settings apps, kept out of reach like macOS System Settings
    // (com.apple.systempreferences above)
    "systemsettings.exe",
    "control.exe",
    "gnome-control-center",
    "systemsettings",
    "systemsettings5",
    "systemsettings6",
    // Linux polkit, keyring, kwallet & credential prompters
    "polkit",
    "polkitd",
    "polkit-gnome-authentication-agent-1",
    "polkit-kde-authentication-agent-1",
    "polkit-mate-authentication-agent-1",
    "lxpolkit",
    "xfce-polkit",
    "gnome-keyring",
    "gnome-keyring-daemon",
    "seahorse",
    "kwallet",
    "kwalletd",
    "kwalletd5",
    "kwalletd6",
    "kwalletmanager",
    "kwalletmanager5",
    "gcr-prompter",
    "gcr-ssh-askpass",
    "ssh-askpass",
    "ksshaskpass",
    "pinentry",
    "pinentry-gtk-2",
    "pinentry-gnome3",
    "pinentry-qt",
    "pinentry-curses",
    "pinentry-tty",
];

fn excluded(app: &ListedApp, id: &str, host: &HashSet<String>, protected: bool) -> bool {
    let lower = id.trim().to_lowercase();
    let basename = lower.rsplit(['/', '\\']).next().unwrap_or("");
    if host.contains(&app_key(id))
        || GOAT_EXCLUDED_BUNDLE_IDS.contains(&lower.as_str())
        || ["cua-driver", "cua-driver.exe", "goat computer use.exe"].contains(&basename)
    {
        return true;
    }
    if protected {
        return false;
    }
    if PROTECTED_EXECUTABLES.contains(&basename) {
        return true;
    }
    if PROTECTED_BUNDLE_IDS.contains(&lower.as_str()) {
        return true;
    }
    // v1 EXCLUDED_NAME + Windows/Linux security & credential tools: any non-letter/digit character
    // bounds a word (regex has no lookbehind).
    static EXCLUDED_NAME: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)(1password|bitwarden|keepass(?:xc)?|lastpass|dashlane|nordpass|proton[ ._-]?pass|keychain access|passwords|system settings|system preferences|loginwindow|securityagent|coreauthd|screen time|windows security|windows defender|credential manager|registry editor|task manager|user account control|sechealthui|polkit|gnome[ ._-]?keyring|kwallet|gcr[ ._-]?prompter|seahorse|pinentry|org\.gnome\.settings|gnome[ ._-]?control[ ._-]?center)").expect("valid regex")
    });
    [id, app.name.as_deref().unwrap_or("")].iter().any(|s| {
        EXCLUDED_NAME.find_iter(s).any(|m| {
            !s[..m.start()]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
                && !s[m.end()..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphanumeric)
        })
    })
}
pub fn is_excluded_application(app: &str) -> bool {
    excluded(&ListedApp::default(), app, &HashSet::new(), false)
}
fn trimmed(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or("").trim()
}
pub fn admitted_applications(
    apps: &[ListedApp],
    host_bundle_ids: &[&str],
    include_protected: bool,
) -> Vec<AdmittedApp> {
    let host = host_bundle_ids.iter().map(|s| app_key(s)).collect();
    let mut ids = BTreeSet::new();
    let mut bins: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for app in apps {
        let bundle = trimmed(&app.bundle_id);
        let id = if bundle.is_empty() {
            trimmed(&app.executable)
        } else {
            bundle
        };
        if id.is_empty() || excluded(app, id, &host, include_protected) {
            continue;
        }
        let binary = trimmed(&app.bundle_executable);
        if !bundle.is_empty()
            && is_executable_path(binary)
            && !excluded(app, binary, &host, include_protected)
        {
            bins.entry(binary.to_owned()).or_default();
        }
        if bundle.is_empty() && is_executable_path(id) {
            let names = bins.entry(id.to_owned()).or_default();
            let name = trimmed(&app.name);
            if !name.is_empty() {
                names.insert(name.to_owned());
            }
        } else {
            ids.insert(id.to_owned());
        }
    }
    let mut result: Vec<_> = ids
        .into_iter()
        .map(AdmittedApp::BundleId)
        .chain(
            bins.into_iter()
                .map(|(executable, names)| AdmittedApp::Executable {
                    executable,
                    names: names.into_iter().collect(),
                }),
        )
        .collect();
    fn key(x: &AdmittedApp) -> &str {
        match x {
            AdmittedApp::BundleId(s) => s.as_str(),
            AdmittedApp::Executable { executable, .. } => executable.as_str(),
        }
    }
    result.sort_by(|a, b| key(a).cmp(key(b)));
    result
}
pub fn requestable_apps(
    apps: &[ListedApp],
    host_bundle_ids: &[&str],
    include_protected: bool,
) -> Vec<String> {
    let host = host_bundle_ids.iter().map(|s| app_key(s)).collect();
    let mut result = BTreeSet::new();
    for app in apps {
        let bundle = trimmed(&app.bundle_id);
        let first = if bundle.is_empty() {
            trimmed(&app.name)
        } else {
            bundle
        };
        let ids = [first, trimmed(&app.executable)];
        if ids
            .iter()
            .filter(|s| !s.is_empty())
            .any(|id| excluded(app, id, &host, include_protected))
        {
            continue;
        }
        result.extend(ids.into_iter().filter(|s| !s.is_empty()).map(str::to_owned));
    }
    result.into_iter().collect()
}
fn q(s: &str) -> String {
    serde_json::to_string(s).expect("string serialization")
}
pub fn capability_manifest(applications: &[AdmittedApp], tools: Option<&[&str]>) -> String {
    let production: Vec<&str>;
    let tools = match tools {
        Some(tools) => tools,
        None => {
            production = ALLOWED_TOOLS
                .iter()
                .chain(HOST_ONLY_TOOLS)
                .copied()
                .collect();
            &production
        }
    };
    let mut lines = vec![
        "# Written by GOAT at each driver start. See ADR-0022.".to_owned(),
        "version: 3".into(),
        "resources:".into(),
        "  desktop:".into(),
        "    display: true".into(),
    ];
    if applications.is_empty() {
        lines.push("  apps: []".into());
    } else {
        lines.push("  apps:".into());
        for app in applications {
            lines.push(match app {
                AdmittedApp::BundleId(id) => format!("    - bundle_id: {}", q(id)),
                AdmittedApp::Executable { executable, names } => format!(
                    "    - executable: {} # names: {}",
                    q(executable),
                    serde_json::to_string(names).expect("names serialization")
                ),
            });
            if tools.contains(&"launch_app") {
                lines.push("      launch: true".into());
            }
            if tools.contains(&"kill_app") {
                lines.push("      terminate: \"driver_launched\"".into());
            }
        }
    }
    lines.extend(["allow:".into(), "  tools:".into()]);
    lines.extend(tools.iter().map(|s| format!("    - {}", q(s))));
    lines.push(String::new());
    lines.join("\n")
}
fn identities(line: &str) -> Result<Option<Vec<String>>, ManifestError> {
    if let Some(s) = line.strip_prefix("    - bundle_id: ") {
        return serde_json::from_str::<String>(s)
            .map(|s| Some(vec![s]))
            .map_err(|_| ManifestError);
    }
    if let Some(s) = line.strip_prefix("    - executable: ") {
        let mut de = serde_json::Deserializer::from_str(s).into_iter::<String>();
        let path = de.next().ok_or(ManifestError)?.map_err(|_| ManifestError)?;
        let rest = &s[de.byte_offset()..];
        let names: Vec<String> = if rest.is_empty() {
            vec![]
        } else {
            serde_json::from_str(rest.strip_prefix(" # names: ").ok_or(ManifestError)?)
                .map_err(|_| ManifestError)?
        };
        let mut ids = vec![path];
        ids.extend(names);
        return Ok(Some(ids));
    }
    Ok(None)
}
pub fn manifest_applications(text: &str) -> Result<Vec<String>, ManifestError> {
    let mut out = vec![];
    for line in text.split('\n') {
        if let Some(ids) = identities(line)? {
            out.extend(ids);
        }
    }
    Ok(out)
}
pub fn manifest_launch_grants(text: &str) -> Result<Vec<String>, ManifestError> {
    let mut entries: Vec<(Vec<String>, Option<bool>)> = vec![];
    let mut current = None;
    for line in text.split('\n') {
        if let Some(ids) = identities(line)? {
            entries.push((ids, None));
            current = Some(entries.len() - 1);
        } else if let Some(v) = line.strip_prefix("      launch: ") {
            let i = current.ok_or(ManifestError)?;
            if entries[i].1.is_some() {
                return Err(ManifestError);
            }
            entries[i].1 = Some(match v {
                "true" => true,
                "false" => false,
                _ => return Err(ManifestError),
            });
        } else if !line.starts_with("      ") {
            current = None;
        }
    }
    let mut seen = HashMap::new();
    let mut out = vec![];
    for (ids, launch) in entries {
        let grant = launch == Some(true);
        for id in ids {
            if seen.insert(app_key(&id), grant).is_some_and(|v| v != grant) {
                return Err(ManifestError);
            }
            if grant {
                out.push(id);
            }
        }
    }
    Ok(out)
}
pub fn manifest_allows_tool(text: &str, tool: &str) -> bool {
    let line = format!("    - {}", q(tool));
    text.split('\n').any(|s| s == line)
}
pub fn missing_applications(approved: &[String], admitted: &[String]) -> Vec<String> {
    let present: HashSet<_> = admitted.iter().map(|s| app_key(s)).collect();
    approved
        .iter()
        .filter(|s| !present.contains(&app_key(s)))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_tools_are_partitioned() {
        let pinned: BTreeSet<String> = serde_json::from_str(include_str!(
            "../../tests/fixtures/cua/pinned-tool-names.json"
        ))
        .unwrap();
        let allowed: BTreeSet<String> = ALLOWED_TOOLS.iter().map(|s| (*s).into()).collect();
        let host_only: BTreeSet<String> = HOST_ONLY_TOOLS.iter().map(|s| (*s).into()).collect();
        let excluded: BTreeSet<String> = EXCLUDED_TOOLS.iter().map(|(s, _)| (*s).into()).collect();
        assert!(allowed.is_disjoint(&excluded));
        assert!(host_only.is_disjoint(&allowed));
        assert!(host_only.is_disjoint(&excluded));
        assert_eq!(
            allowed
                .union(&excluded)
                .chain(&host_only)
                .cloned()
                .collect::<BTreeSet<_>>(),
            pinned
        );
    }
    #[test]
    fn production_manifest_grants_only_tools_goat_sends() {
        let text = capability_manifest(&[AdmittedApp::BundleId("org.example".into())], None);
        // No host path sends these (the host is the driver's only client), so the driver refuses them.
        for tool in [
            "health_report",
            "get_guide",
            "get_screen_size",
            "get_cursor_position",
            "get_accessibility_tree",
            "double_click",
            "hotkey",
            "kill_app",
            "set_window_frame",
            "move_window_to_current_space",
            "run_script",
            "end_session",
            "get_session",
            "list_sessions",
            "get_agent_cursor_state",
            "get_config",
        ] {
            assert!(!manifest_allows_tool(&text, tool), "{tool}");
        }
        assert!(!text.contains("terminate:"), "{text}");
        for tool in [
            "check_permissions",
            "get_window_state",
            "move_cursor",
            "press_key",
            "run_steps",
            "zoom",
            "verify_state",
            "start_session",
            "set_agent_cursor_badge",
            // Host-only: allowed so the driver admits the host's own secret fill.
            "type_secret",
        ] {
            assert!(manifest_allows_tool(&text, tool), "{tool}");
        }
    }
    #[test]
    fn golden_and_readers() {
        let apps = [
            AdmittedApp::BundleId("org.example".into()),
            AdmittedApp::Executable {
                executable: "/bin/editor".into(),
                names: vec!["Editor".into()],
            },
        ];
        let text = capability_manifest(&apps, Some(&["launch_app", "kill_app"]));
        assert_eq!(
            text,
            "# Written by GOAT at each driver start. See ADR-0022.\nversion: 3\nresources:\n  desktop:\n    display: true\n  apps:\n    - bundle_id: \"org.example\"\n      launch: true\n      terminate: \"driver_launched\"\n    - executable: \"/bin/editor\" # names: [\"Editor\"]\n      launch: true\n      terminate: \"driver_launched\"\nallow:\n  tools:\n    - \"launch_app\"\n    - \"kill_app\"\n"
        );
        assert_eq!(
            manifest_applications(&text).unwrap(),
            ["org.example", "/bin/editor", "Editor"]
        );
        assert_eq!(manifest_launch_grants(&text).unwrap().len(), 3);
        assert!(manifest_allows_tool(&text, "kill_app"));
        assert!(!manifest_allows_tool(&text, "click"));
        assert!(manifest_launch_grants("      launch: true").is_err());
        assert!(manifest_launch_grants("    - bundle_id: \"a\"\n      launch: true\n    - bundle_id: \"A\"\n      launch: false").is_err());
    }
    #[test]
    fn protected_and_boundaries() {
        for s in [
            "Bitwarden",
            "org.foo_1password_app",
            "si.goat.goat2.dev",
            "si.goat.goat2.nightly",
            "si.goat.goat2.nightly.computer-use",
            "/usr/bin/cua-driver",
            "/usr/bin/sudo",
            "com.apple.screentimeagent",
            "com.apple.authorizationhost",
            "com.apple.security.authorizationhost",
            "com.apple.tccd",
            "com.apple.usernotificationcenter",
        ] {
            assert!(is_excluded_application(s), "{s}");
        }
        for s in ["mybitwardenapp", "猫passwords猫", "TextEdit"] {
            assert!(!is_excluded_application(s), "{s}");
        }
    }
    #[test]
    fn admission_and_paths() {
        let apps: Vec<ListedApp> = serde_json::from_str(r#"[{"name":"Editor","executable":"/bin/editor","pid":1,"unknown":true},{"name":"Passwords","bundle_id":"com.apple.passwords"},{"name":"Text","bundle_id":"org.text","bundle_executable":"/bin/text"}]"#).unwrap();
        let admitted = admitted_applications(&apps, &[], false);
        assert_eq!(admitted.len(), 3);
        assert_eq!(
            requestable_apps(&apps, &[], false),
            vec!["/bin/editor", "Editor", "org.text"]
        );
        assert_eq!(app_key(r"\\?\C:\FOO\bar"), r"c:\foo\bar");
        assert_eq!(app_key("/Foo"), "/Foo");
        assert_eq!(
            missing_applications(&["ORG.TEXT".into(), "missing".into()], &["org.text".into()]),
            ["missing"]
        );
    }

    /// Answers of v1's own TypeScript (packages/shared/src/cuaDriverManifest.ts at 25cd07b7ba5,
    /// run with node --experimental-strip-types) on a real list_apps of the pinned driver
    /// (0.69.0-goat.1, pen-macmini): the port must give byte-identical manifests and the same
    /// admissions, exclusions and app keys.
    #[test]
    fn matches_v1_typescript_on_a_real_listing() {
        let v1: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/cua/v1-manifest-golden.json"
        ))
        .unwrap();
        #[derive(Deserialize)]
        struct Listing {
            apps: Vec<ListedApp>,
        }
        let listing: Listing =
            serde_json::from_str(include_str!("../../tests/fixtures/cua/list-apps-0.69.json"))
                .unwrap();

        let golden = capability_manifest(
            &[
                AdmittedApp::BundleId("org.example".into()),
                AdmittedApp::Executable {
                    executable: "/bin/editor".into(),
                    names: vec!["Editor".into()],
                },
            ],
            Some(&["launch_app", "kill_app"]),
        );
        assert_eq!(golden, v1["golden"].as_str().unwrap());

        let admitted = admitted_applications(&listing.apps, &["com.opencodex.desktop"], false);
        let v1_admitted: Vec<String> = serde_json::from_value(v1["admitted"].clone()).unwrap();
        let ours: Vec<String> = admitted
            .iter()
            .map(|a| match a {
                AdmittedApp::BundleId(id) => id.clone(),
                AdmittedApp::Executable { executable, .. } => executable.clone(),
            })
            .collect();
        assert_eq!(ours, v1_admitted);

        // v1's default tool list, read from its manifest: the port writes it byte for byte.
        let full = v1["fullManifest"].as_str().unwrap();
        let v1_tools: Vec<&str> = full
            .split_once("allow:\n  tools:\n")
            .unwrap()
            .1
            .lines()
            .map(|l| {
                l.strip_prefix("    - \"")
                    .and_then(|l| l.strip_suffix('"'))
                    .unwrap()
            })
            .collect();
        assert_eq!(capability_manifest(&admitted, Some(&v1_tools)), full);
        // Ours adds what driver 0.69 brought and drops, as excluded, what GOAT 2 never sends.
        let allowed: BTreeSet<&str> = ALLOWED_TOOLS.iter().copied().collect();
        let v1_set: BTreeSet<&str> = v1_tools.iter().copied().collect();
        assert_eq!(
            allowed.difference(&v1_set).copied().collect::<Vec<_>>(),
            ["menu_bar_extras", "set_agent_cursor_badge"]
        );
        for dropped in v1_set.difference(&allowed) {
            assert!(
                EXCLUDED_TOOLS.iter().any(|(name, _)| name == dropped),
                "{dropped}"
            );
        }

        for (name, excluded) in v1["excluded"].as_object().unwrap() {
            assert_eq!(
                is_excluded_application(name),
                excluded.as_bool().unwrap(),
                "{name}"
            );
        }
        for (id, key) in v1["appKeys"].as_object().unwrap() {
            assert_eq!(app_key(id), key.as_str().unwrap(), "{id}");
        }
    }

    #[test]
    fn admitted_app_from_id_classifies_unix_windows_and_bundle_ids() {
        assert_eq!(
            admitted_app_from_id("/usr/local/bin/my-app".into()),
            AdmittedApp::Executable {
                executable: "/usr/local/bin/my-app".into(),
                names: Vec::new(),
            }
        );
        assert_eq!(
            admitted_app_from_id(r"C:\Program Files\App\app.exe".into()),
            AdmittedApp::Executable {
                executable: r"C:\Program Files\App\app.exe".into(),
                names: Vec::new(),
            }
        );
        assert_eq!(
            admitted_app_from_id("C:/Apps/app.exe".into()),
            AdmittedApp::Executable {
                executable: "C:/Apps/app.exe".into(),
                names: Vec::new(),
            }
        );
        assert_eq!(
            admitted_app_from_id(r"\\server\share\app.exe".into()),
            AdmittedApp::Executable {
                executable: r"\\server\share\app.exe".into(),
                names: Vec::new(),
            }
        );
        assert_eq!(
            admitted_app_from_id("com.apple.TextEdit".into()),
            AdmittedApp::BundleId("com.apple.TextEdit".into())
        );
    }

    #[test]
    fn windows_and_linux_sensitive_apps_are_excluded() {
        for s in [
            // macOS security/auth prompts synced with private_mode.rs & HelperSafety.swift
            "com.apple.coreauthentication",
            "com.apple.authkitui",
            "com.apple.screensaver.engine",
            // Windows security, UAC, credential & elevated admin tools
            "Windows Security",
            "Windows Defender",
            r"C:\Windows\SystemApps\Microsoft.Windows.SecHealthUI_cw5n1h2txyewy\SecHealthUI.exe",
            "Microsoft.SecHealthUI",
            "Credential Manager",
            r"C:\Windows\System32\CredentialUIBroker.exe",
            r"C:\Windows\System32\credwiz.exe",
            r"C:\Windows\System32\vaultcmd.exe",
            r"C:\Windows\System32\consent.exe",
            r"C:\Windows\regedit.exe",
            r"C:\Windows\System32\mmc.exe",
            r"C:\Windows\System32\taskmgr.exe",
            r"C:\Windows\System32\LogonUI.exe",
            r"C:\Windows\System32\winlogon.exe",
            r"C:\Windows\System32\runas.exe",
            "Registry Editor",
            "Task Manager",
            // Linux polkit, keyring, kwallet & prompters
            "polkit",
            "/usr/lib/policykit-1-gnome/polkit-gnome-authentication-agent-1",
            "/usr/libexec/polkit-kde-authentication-agent-1",
            "/usr/bin/pkexec",
            "/usr/bin/gnome-keyring-daemon",
            "GNOME Keyring",
            "/usr/bin/seahorse",
            "/usr/bin/kwalletd6",
            "/usr/bin/kwalletmanager5",
            "KWallet",
            "/usr/libexec/gcr-prompter",
            "/usr/bin/pinentry-gnome3",
        ] {
            assert!(is_excluded_application(s), "expected excluded: {s}");
        }
        for s in [
            r"C:\Program Files\Notepad++\notepad++.exe",
            "D:/Apps/Code/Code.exe",
            "/usr/bin/gedit",
            "Firefox",
        ] {
            assert!(!is_excluded_application(s), "expected allowed: {s}");
        }
    }

    #[test]
    fn admitted_applications_classifies_windows_paths_as_executable_not_bundle_id() {
        let apps: Vec<ListedApp> = serde_json::from_str(
            r#"[
                {"name":"Notepad","executable":"C:\\Windows\\System32\\notepad.exe","pid":10},
                {"name":"Tool","executable":"D:/Apps/Tool/tool.exe","pid":11},
                {"name":"ShareApp","executable":"\\\\server\\share\\app.exe","pid":12},
                {"name":"Regedit","executable":"C:\\Windows\\regedit.exe","pid":13},
                {"name":"Windows Security","executable":"C:\\Windows\\SystemApps\\SecHealthUI.exe","pid":14},
                {"name":"Wrapped","bundle_id":"com.example.win","bundle_executable":"C:\\Program Files\\Example\\example.exe","pid":15},
                {"name":"Spoofed","bundle_id":"com.example.benign","bundle_executable":"C:\\Windows\\regedit.exe","pid":16}
            ]"#,
        )
        .unwrap();
        let admitted = admitted_applications(&apps, &[], false);
        assert!(
            admitted.contains(&AdmittedApp::Executable {
                executable: r"C:\Windows\System32\notepad.exe".into(),
                names: vec!["Notepad".into()],
            }),
            "C:\\ path must be Executable: {admitted:?}"
        );
        assert!(
            admitted.contains(&AdmittedApp::Executable {
                executable: "D:/Apps/Tool/tool.exe".into(),
                names: vec!["Tool".into()],
            }),
            "D:/ path must be Executable: {admitted:?}"
        );
        assert!(
            admitted.contains(&AdmittedApp::Executable {
                executable: r"\\server\share\app.exe".into(),
                names: vec!["ShareApp".into()],
            }),
            "UNC path must be Executable: {admitted:?}"
        );
        assert!(
            admitted.contains(&AdmittedApp::Executable {
                executable: r"C:\Program Files\Example\example.exe".into(),
                names: vec![],
            }),
            "Windows bundle_executable must be Executable: {admitted:?}"
        );
        assert!(
            admitted.contains(&AdmittedApp::BundleId("com.example.win".into())),
            "bundle_id stays BundleId: {admitted:?}"
        );
        assert!(
            !admitted.iter().any(|a| match a {
                AdmittedApp::BundleId(id) =>
                    id.contains(":\\") || id.contains(":/") || id.starts_with(r"\\"),
                AdmittedApp::Executable { executable, .. } => {
                    executable.to_lowercase().contains("regedit")
                        || executable.to_lowercase().contains("sechealthui")
                }
            }),
            "no Windows path as BundleId and no excluded Windows tools admitted: {admitted:?}"
        );
    }

    /// The OS settings apps stay out of reach on Windows and Linux as System Settings does on
    /// macOS, in every form the @ picker and the driver name them.
    #[test]
    fn windows_and_linux_settings_apps_are_excluded_like_macos_system_settings() {
        for app in [
            "com.apple.systempreferences",
            "org.gnome.Settings",
            "gnome-control-center",
            "/usr/bin/gnome-control-center",
            "systemsettings",
            "systemsettings5",
            r"C:\Windows\ImmersiveControlPanel\SystemSettings.exe",
            "control.exe",
        ] {
            assert!(is_excluded_application(app), "{app} must be excluded");
        }
        for app in [
            "org.gnome.TextEditor",
            "org.gnome.SettingsDaemon.Extra",
            r"C:\Windows\System32\notepad.exe",
            "Settings Sync Helper",
        ] {
            assert!(
                !is_excluded_application(app),
                "{app} must stay controllable"
            );
        }
    }

    #[test]
    fn excluded_bundle_ids_ssot_is_sorted_unique_and_complete() {
        let all = excluded_bundle_ids();
        assert!(!all.is_empty());
        let expected: BTreeSet<&str> = GOAT_EXCLUDED_BUNDLE_IDS
            .iter()
            .chain(PROTECTED_BUNDLE_IDS.iter())
            .copied()
            .collect();
        let actual: BTreeSet<&str> = all.iter().copied().collect();
        assert_eq!(
            actual.len(),
            all.len(),
            "EXCLUDED_BUNDLE_IDS has duplicates"
        );
        assert_eq!(
            actual, expected,
            "EXCLUDED_BUNDLE_IDS must equal GOAT + PROTECTED union"
        );
        assert!(
            all.windows(2).all(|w| w[0] < w[1]),
            "EXCLUDED_BUNDLE_IDS must be strictly sorted"
        );
        for id in all {
            assert_eq!(
                *id,
                id.to_ascii_lowercase(),
                "bundle id must be lowercase: {id}"
            );
            assert!(
                is_excluded_application(id),
                "bundle id must be excluded: {id}"
            );
        }
        assert!(
            all.contains(&"com.apple.passbook") && all.contains(&"com.apple.wallet"),
            "Tier A SSOT must include com.apple.passbook and com.apple.wallet"
        );
    }
}
