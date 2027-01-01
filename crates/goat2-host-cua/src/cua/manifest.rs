//! The driver enforces the launch manifest's tool and app limits on every call, including nested
//! `run_steps`. Approvals and leases govern intent. GOAT uses its own browser, omitting v1 browser
//! claims. Port of v1 packages/shared/src/cuaDriverManifest.ts @ 25cd07b7ba5 (ADR-0022,
//! session_manifest.rs v3).

/// The tools the host sends, by the names of the pinned driver: observation, input, batching and the host cursor
/// session. The host is the driver's only client, so a tool no host path sends is excluded below.
pub const ALLOWED_TOOLS: &[&str] = &[
    "check_permissions",
    "list_apps",
    "list_windows",
    "get_window_state",
    // The host permits only read-only system/list operations; it never exposes nested scripts or mutating status-item operations.
    "menu_bar_extras",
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

/// Which tools a driver has for what GOAT sends. A driver refuses to start with a manifest that names a tool it does
/// not have, so this has to be known before the start. The host runs one exact version, so its version says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolSet {
    /// Up to 0.86: one tool per kind of click and cursor setting ([ALLOWED_TOOLS]).
    Split,
    /// From 0.87.0: those are folded into click, hover and set_agent_cursor ([MERGED_TOOLS]).
    Merged,
}

/// Upstream 0.87.0 replaced split tools with [ToolSet::Merged]. Live drivers advertise their own
/// tool list; before startup, the pinned driver's tool set comes from its vendored contract.
const MERGED_TOOLS_MIN_DRIVER_VERSION: &str = "0.87.0-0";

/// Wire split tools present on split and dual-surface drivers, absent on upstream merged-only 0.87+.
const SPLIT_TOOL_MARKERS: &[&str] = &[
    "move_cursor",
    "set_agent_cursor_enabled",
    "set_agent_cursor_badge",
];

/// Merged-only tools introduced when upstream 0.87.0 folded split tools together.
const MERGED_TOOL_MARKERS: &[&str] = &["hover", "set_agent_cursor"];

fn version_default_tool_set(version: &str) -> ToolSet {
    if super::desktop::input_plan::driver_version_at_least(version, MERGED_TOOLS_MIN_DRIVER_VERSION)
    {
        ToolSet::Merged
    } else {
        ToolSet::Split
    }
}

impl ToolSet {
    fn from_advertised_tools_with_fallback<'a>(
        advertised_tools: impl IntoIterator<Item = &'a str>,
        fallback: Self,
    ) -> Self {
        let mut seen_split = [false; 3];
        let mut has_merged_only = false;
        for tool in advertised_tools {
            for (idx, marker) in SPLIT_TOOL_MARKERS.iter().enumerate() {
                if tool == *marker {
                    seen_split[idx] = true;
                }
            }
            if MERGED_TOOL_MARKERS.contains(&tool) {
                has_merged_only = true;
            }
        }
        if seen_split.into_iter().all(|seen| seen) {
            Self::Split
        } else if has_merged_only {
            Self::Merged
        } else {
            fallback
        }
    }

    /// Negotiates the wire tool set from advertised `tools/list` names, preserving [Self::Split]
    /// whenever a driver advertises the split wire tools regardless of version. Falls back to
    /// [Self::of_version] when the listing contains neither split nor merged-only markers.
    pub fn from_advertised_tools<'a>(
        version: &str,
        advertised_tools: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        Self::from_advertised_tools_with_fallback(advertised_tools, Self::of_version(version))
    }

    pub fn of_version(version: &str) -> Self {
        let default = version_default_tool_set(version);
        if version.trim() == super::pin::DRIVER_VERSION {
            let contract = cua_driver_contract::manifest();
            return Self::from_advertised_tools_with_fallback(
                contract.tools.iter().map(|tool| tool.name.as_str()),
                default,
            );
        }
        default
    }

    /// The tools of the manifest a driver starts with.
    pub fn startup_tools(self, read_only: bool) -> Vec<&'static str> {
        match (self, read_only) {
            (Self::Split, true) => READ_ONLY_TOOLS.to_vec(),
            (Self::Split, false) => [ALLOWED_TOOLS, HOST_ONLY_TOOLS].concat(),
            (Self::Merged, true) => only_in(READ_ONLY_TOOLS, MERGED_TOOLS),
            (Self::Merged, false) => MERGED_TOOLS.to_vec(),
        }
    }

    /// The tools a running driver may get on top, once it has listed them: GOAT's own additions to the driver. Only a
    /// GOAT build has them, and naming one at the start would keep any other build from starting.
    pub fn extra_tools(self, read_only: bool) -> Vec<&'static str> {
        match (self, read_only) {
            (Self::Split, _) => Vec::new(),
            (Self::Merged, true) => only_in(READ_ONLY_TOOLS, GOAT_TOOLS),
            (Self::Merged, false) => GOAT_TOOLS.to_vec(),
        }
    }
}

fn only_in(tools: &[&'static str], other: &[&str]) -> Vec<&'static str> {
    tools
        .iter()
        .copied()
        .filter(|tool| other.contains(tool))
        .collect()
}

/// What the host sends to a [ToolSet::Merged] driver. The released upstream 0.87.0 has every one of them.
const MERGED_TOOLS: &[&str] = &[
    "check_permissions",
    "list_apps",
    "list_windows",
    "get_window_state",
    "click",
    "hover",
    "drag",
    "scroll",
    "type_text",
    "press_key",
    "set_value",
    "invoke_menu",
    "bring_to_front",
    "launch_app",
    "run_steps",
    "start_session",
    "set_agent_cursor",
];

/// Tools GOAT added to (or preserved in) its builds of the driver.
const GOAT_TOOLS: &[&str] = &["menu_bar_extras", "select_text", "type_secret", "zoom"];

/// Strict read-only tool subset allowed under `--read-only` MCP mode: excludes every mutating
/// input tool, `launch_app`, `run_steps`, and host-only `type_secret`.
pub const READ_ONLY_TOOLS: &[&str] = &[
    "check_permissions",
    "list_apps",
    "list_windows",
    "get_window_state",
    "menu_bar_extras",
    "zoom",
];

/// Builds a defense-in-depth read-only capability manifest omitting every mutating tool,
/// `run_steps`, `type_secret`, and `launch: true`.
pub fn read_only_capability_manifest(applications: &[AdmittedApp]) -> String {
    let tools = ToolSet::of_version(super::pin::DRIVER_VERSION).startup_tools(true);
    capability_manifest(applications, Some(&tools))
}

/// Manifest grants are for host use only. Reject on `call_raw` and `call_envelope`. The driver
/// also requires a per-start key for `type_secret` and forbids it inside `run_steps`.
pub const HOST_ONLY_TOOLS: &[&str] = &["type_secret"];

/// True for a tool in [HOST_ONLY_TOOLS].
pub fn is_host_only_tool(tool: &str) -> bool {
    HOST_ONLY_TOOLS.contains(&tool)
}

/// Other tools the pinned driver offers, with why GOAT never allows them. The driver refuses undeclared tools too. A
/// test keeps the two lists disjoint, and has the pinned driver's remaining tools by name: those that later drivers
/// dropped (verify_state, run_script, get_guide, page and its browser tools), which GOAT names nowhere.
pub const EXCLUDED_TOOLS: &[(&str, &str)] = &[
    (
        "browser_prepare",
        "browser tools need per-origin grants a launch-time manifest cannot know, and logged-in profiles are never granted; agents drive browsers as ordinary apps or use GOAT's browser",
    ),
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
    (
        "parse_visual_regions",
        "needs the optional perception extension GOAT does not ship",
    ),
    (
        "replay_trajectory",
        "re-runs recorded actions read from disk",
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
    /// One window of a shared host process. Never covers the host's other windows.
    Window {
        pid: u32,
        window_id: u64,
    },
}

/// The admission key of one window of a shared host process (`ApplicationFrameHost.exe`).
pub fn window_grant_key(pid: u32, window_id: u64) -> String {
    format!("pid {pid} window {window_id}")
}

/// Reads a [window_grant_key] back, and nothing else.
pub fn parse_window_grant_key(key: &str) -> Option<(u32, u64)> {
    let (pid, window_id) = key.strip_prefix("pid ")?.split_once(" window ")?;
    let (pid, window_id) = (pid.parse().ok()?, window_id.parse().ok()?);
    (pid > 0 && window_id > 0 && window_grant_key(pid, window_id) == key)
        .then_some((pid, window_id))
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
    if let Some((pid, window_id)) = parse_window_grant_key(trimmed) {
        AdmittedApp::Window { pid, window_id }
    } else if is_executable_path(trimmed) {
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

/// Exclude GOAT and driver names even with `include_protected`. Keep Linux names aligned with
/// `linuxDesktopExeName` in scripts/release/package-platform-release.ts for executable binds.
pub const GOAT_EXCLUDED_EXECUTABLES: &[&str] = &[
    "cua-cursor-theme",
    "cua-cursor-theme.exe",
    "cua-driver",
    "cua-driver-uia.exe",
    "cua-driver.exe",
    "goat 2 (dev).exe",
    "goat 2 (nightly).exe",
    "goat 2.exe",
    "goat computer use.exe",
    "goat2-desktop",
    "goat2-desktop-nightly",
    "goat2-host",
    "goat2-host.exe",
    "goat2-pen",
    "goat2-pen.exe",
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
    "com.dashlane.dashlane",
    "com.dashlane.dashlanephonefinal",
    "com.hicknhacksoftware.macpass",
    "com.keepersecurity.passwordmanager",
    "com.lastpass.lastpass",
    "com.lastpass.lastpassmacdesktop",
    "com.nordsec.nordpass",
    "com.sibersystems.roboform",
    "com.sibersystems.roboformmac",
    "com.yubico.authenticator",
    "com.yubico.yubioath",
    "in.sinew.enpass-desktop",
    "me.proton.pass.catalyst",
    "me.proton.pass.electron",
    "microsoft.sechealthui",
    "org.keepassx.keepassxc",
    "org.keepassxc.keepassxc",
];

/// Vault and one-time-code vendors whose every bundle is protected: helpers, browser bridges and
/// new major versions get new ids (`com.1password.1password8`, `com.bitwarden.desktop.helper`).
/// Synchronized with Swift `HelperSafety.protectedBundlePrefixes`.
pub const PROTECTED_BUNDLE_PREFIXES: &[&str] = &[
    "com.1password.",
    "com.agilebits.onepassword",
    "com.bitwarden.",
    "com.dashlane.",
    "com.keepersecurity.",
    "com.lastpass.",
    "com.nordsec.nordpass",
    "com.sibersystems.roboform",
    "com.yubico.",
    "in.sinew.enpass",
    "me.proton.pass.",
    "org.keepassx.",
    "org.keepassxc.",
    "windows.immersivecontrolpanel",
];

/// Whether `id` (any case, surrounding space ignored) is an exact protected bundle id or starts
/// with a protected vendor prefix.
pub fn is_protected_bundle(id: &str) -> bool {
    let lower = id.trim().to_ascii_lowercase();
    PROTECTED_BUNDLE_IDS.contains(&lower.as_str())
        || PROTECTED_BUNDLE_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
}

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
    "com.dashlane.dashlane",
    "com.dashlane.dashlanephonefinal",
    "com.hicknhacksoftware.macpass",
    "com.keepersecurity.passwordmanager",
    "com.lastpass.lastpass",
    "com.lastpass.lastpassmacdesktop",
    "com.nordsec.nordpass",
    "com.sibersystems.roboform",
    "com.sibersystems.roboformmac",
    "com.trycua.driver",
    "com.yubico.authenticator",
    "com.yubico.yubioath",
    "in.sinew.enpass-desktop",
    "me.proton.pass.catalyst",
    "me.proton.pass.electron",
    "microsoft.sechealthui",
    "org.keepassx.keepassxc",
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

/// [EXCLUDED_BUNDLE_IDS] as this platform enforces them: Windows leaves out what the owner allows.
pub fn excluded_bundle_ids() -> &'static [&'static str] {
    static ENFORCED: std::sync::LazyLock<Vec<&'static str>> = std::sync::LazyLock::new(|| {
        EXCLUDED_BUNDLE_IDS
            .iter()
            .copied()
            .filter(|id| is_excluded_application(id))
            .collect()
    });
    &ENFORCED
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
    "credentialuibroker",
    "credentialuibroker.exe",
    "credwiz",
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

/// Windows consent and credential prompts: protected like [PROTECTED_EXECUTABLES], and allowed on Windows
/// (owner 2027-01-01). The driver takes them since 0.87.0-goat.2, for a session only.
const WINDOWS_PROMPT_EXECUTABLES: &[&str] = &["consent.exe", "credwiz.exe", "runas.exe"];

/// The file name of a lowercase executable path.
fn executable_basename(lower: &str) -> &str {
    let raw_basename = lower
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("");
    // Defense-in-depth on Windows: strip NTFS alternate data stream (`:stream`) and trailing
    // dots/spaces that Win32 resolves to the same executable (`taskmgr.exe::$DATA`, `regedit.exe.`).
    raw_basename
        .split(':')
        .next()
        .unwrap_or(raw_basename)
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace())
}

fn excluded(app: &ListedApp, id: &str, host: &HashSet<String>, protected: bool) -> bool {
    let lower = id.trim().to_lowercase();
    let basename = executable_basename(&lower);
    if host.contains(&app_key(id))
        || GOAT_EXCLUDED_BUNDLE_IDS.contains(&lower.as_str())
        || GOAT_EXCLUDED_EXECUTABLES.contains(&basename)
    {
        return true;
    }
    if protected {
        return false;
    }
    if PROTECTED_EXECUTABLES.contains(&basename) || WINDOWS_PROMPT_EXECUTABLES.contains(&basename) {
        return true;
    }
    if is_protected_bundle(&lower) {
        return true;
    }
    // Vault and one-time-code app names matched as whole words, like the pattern above.
    const VAULT_NAME_WORDS: &[&str] = &[
        "keeper",
        "keepersecurity",
        "enpass",
        "yubico",
        "yubioath",
        "roboform",
        "macpass",
    ];
    if [id, app.name.as_deref().unwrap_or("")].iter().any(|s| {
        s.split(|c: char| !c.is_alphanumeric())
            .any(|word| VAULT_NAME_WORDS.contains(&word.to_lowercase().as_str()))
    }) {
        return true;
    }
    [id, app.name.as_deref().unwrap_or("")]
        .iter()
        .any(|s| excluded_names(s).next().is_some())
}

/// The protected app names in `text`, each bounded by a non-letter/digit character (regex has no
/// lookbehind): v1 EXCLUDED_NAME + Windows/Linux security & credential tools.
fn excluded_names(text: &str) -> impl Iterator<Item = &str> {
    #[allow(
        clippy::expect_used,
        reason = "literal pattern; manifest::tests forces it to compile"
    )]
    static EXCLUDED_NAME: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)(1password|bitwarden|keepass(?:xc)?|lastpass|dashlane|nordpass|proton[ ._-]?pass|keychain access|passwords|system settings|system preferences|loginwindow|securityagent|coreauthd|screen time|windows security|windows defender|credential manager|registry editor|task manager|user account control|sechealthui|polkit|gnome[ ._-]?keyring|kwallet|gcr[ ._-]?prompter|seahorse|pinentry|org\.gnome\.settings|gnome[ ._-]?control[ ._-]?center)").expect("valid regex")
    });
    EXCLUDED_NAME
        .find_iter(text)
        .filter(|m| {
            !text[..m.start()]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
                && !text[m.end()..]
                    .chars()
                    .next()
                    .is_some_and(char::is_alphanumeric)
        })
        .map(|m| m.as_str())
}
/// Whether app is a GOAT desktop app, the kind with windows a person works in. The driver, the helper,
/// the host and Pen are excluded as well but have no such window.
pub fn is_goat_window_app(app: &str) -> bool {
    let lower = app.trim().to_lowercase();
    let basename = executable_basename(&lower);
    (GOAT_EXCLUDED_BUNDLE_IDS.contains(&lower.as_str())
        && lower.starts_with("si.goat.")
        && !lower.ends_with(".computer-use"))
        || (GOAT_EXCLUDED_EXECUTABLES.contains(&basename)
            && (basename.starts_with("goat 2") || basename.starts_with("goat2-desktop")))
}
pub fn is_excluded_application(app: &str) -> bool {
    is_excluded_application_on(app, cfg!(windows))
}

/// Whether `app` can show secrets or system authority, on every platform. Input may be allowed
/// ([is_excluded_application]), but its notifications, recordings and window metadata stay hidden.
pub fn is_sensitive_application(app: &str) -> bool {
    is_excluded_application_on(app, false) || is_excluded_application_on(&app_key(app), false)
}

/// [is_excluded_application] for a named platform, so both policies are testable anywhere.
pub fn is_excluded_application_on(app: &str, windows: bool) -> bool {
    let listed = ListedApp::default();
    let protected_allowed = windows && windows_allows(app);
    excluded(&listed, app, &HashSet::new(), protected_allowed)
}

/// Protected Windows apps the owner allows computer use to control (owner 2027-01-01): password
/// managers, Windows Security, credential dialogs, Registry Editor, Task Manager and Settings.
/// [WINDOWS_PROMPT_EXECUTABLES] are allowed as well.
const WINDOWS_ALLOWED_EXECUTABLES: &[&str] = &[
    "sechealthui",
    "sechealthui.exe",
    "securityhealthsystray",
    "securityhealthsystray.exe",
    "credentialuibroker",
    "credentialuibroker.exe",
    "regedit",
    "regedit.exe",
    "taskmgr",
    "taskmgr.exe",
    "1password.exe",
    "bitwarden.exe",
    "keepass.exe",
    "keepassxc.exe",
    "systemsettings",
    "systemsettings.exe",
];

/// [EXCLUDED_NAME] matches, letters and digits only, that name an app allowed on Windows.
const WINDOWS_ALLOWED_NAMES: &[&str] = &[
    "1password",
    "bitwarden",
    "keepass",
    "keepassxc",
    "lastpass",
    "dashlane",
    "nordpass",
    "protonpass",
    "passwords",
    "windowssecurity",
    "windowsdefender",
    "credentialmanager",
    "registryeditor",
    "taskmanager",
    "sechealthui",
];

/// Whether `id` itself, or the program its path ends in, is an app the owner allows on Windows. Folder
/// names never count.
pub fn is_windows_allowed_program(id: &str) -> bool {
    let lower = id.trim().to_lowercase();
    let basename = executable_basename(&lower);
    let name: String = basename.chars().filter(|c| c.is_alphanumeric()).collect();
    WINDOWS_ALLOWED_EXECUTABLES.contains(&basename)
        || WINDOWS_PROMPT_EXECUTABLES.contains(&basename)
        || WINDOWS_ALLOWED_NAMES.contains(&name.as_str())
}

/// Whether nothing but an owner-allowed Windows app makes `id` protected.
fn windows_allows(id: &str) -> bool {
    let lower = id.trim().to_lowercase();
    let basename = executable_basename(&lower);
    if PROTECTED_EXECUTABLES.contains(&basename) && !WINDOWS_ALLOWED_EXECUTABLES.contains(&basename)
    {
        return false;
    }
    if is_protected_bundle(&lower) && lower.starts_with("com.apple.") {
        return false;
    }
    excluded_names(id).all(|name| {
        let name: String = name
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
            .to_lowercase();
        WINDOWS_ALLOWED_NAMES.contains(&name.as_str())
    })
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
            AdmittedApp::Window { .. } => "",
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
    serde_json::Value::from(s).to_string()
}
pub fn capability_manifest(applications: &[AdmittedApp], tools: Option<&[&str]>) -> String {
    let production: Vec<&str>;
    let tools = match tools {
        Some(tools) => tools,
        None => {
            production = ToolSet::of_version(super::pin::DRIVER_VERSION).startup_tools(false);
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
    let (windows, applications): (Vec<_>, Vec<_>) = applications
        .iter()
        .partition(|app| matches!(app, AdmittedApp::Window { .. }));
    if !windows.is_empty() {
        lines.push("    windows:".into());
    }
    for window in windows {
        if let AdmittedApp::Window { pid, window_id } = window {
            lines.push(format!("      - pid: {pid}"));
            lines.push(format!("        window_id: {window_id}"));
        }
    }
    if applications.is_empty() {
        lines.push("  apps: []".into());
    } else {
        lines.push("  apps:".into());
        for app in applications {
            lines.push(match app {
                AdmittedApp::Window { .. } => continue,
                AdmittedApp::BundleId(id) => format!("    - bundle_id: {}", q(id)),
                AdmittedApp::Executable { executable, names } => format!(
                    "    - executable: {} # names: {}",
                    q(executable),
                    serde_json::Value::from(names.clone())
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
mod tests;
