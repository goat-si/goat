//! The capability manifest the host writes at each cua-driver start: port of v1
//! packages/shared/src/cuaDriverManifest.ts at 25cd07b7ba5 (ADR-0022, v3 schema of the pinned
//! driver's session_manifest.rs). It is a launch-time ceiling the driver enforces on every call,
//! nested run_steps / run_script included: which tools exist for GOAT and which apps they may
//! reach. It narrows what an agent can do; it cannot judge intent (approvals and leases do).
//! v1's browser claims are not ported: GOAT 2 agents use GOAT's browser.

/// Observation, input, batching and session tools agents need for ordinary desktop work.
pub const ALLOWED_TOOLS: &[&str] = &[
    "check_permissions",
    "health_report",
    "get_guide",
    "list_apps",
    "list_windows",
    "get_accessibility_tree",
    "get_window_state",
    "get_screen_size",
    "get_cursor_position",
    "verify_state",
    "zoom",
    "click",
    "double_click",
    "right_click",
    "drag",
    "scroll",
    "move_cursor",
    "type_text",
    "press_key",
    "hotkey",
    "set_value",
    "select_text",
    "invoke_menu",
    "bring_to_front",
    "launch_app",
    "kill_app",
    "set_window_frame",
    "run_steps",
    "run_script",
    "start_session",
    "end_session",
    "get_session",
    "list_sessions",
    "get_agent_cursor_state",
    "get_config",
    "set_agent_cursor_enabled",
    "set_agent_cursor_motion",
    "set_agent_cursor_theme",
    // New in 0.69.0-goat.1 (upstream trycua/cua v0.69); allowed with its set_agent_cursor_* siblings.
    "set_agent_cursor_badge",
];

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
    ("get_browser_state", "browser tools need per-origin grants"),
    (
        "get_desktop_state",
        "screenshots the whole display, with every other app and GOAT's own windows on it (#1321); get_window_state captures one window",
    ),
    ("get_recording_state", "recording is not offered"),
    ("install_extension", "installs software on the host"),
    ("install_ffmpeg", "installs software on the host"),
    (
        "menu_bar_extras",
        "one tool both lists and presses status items and the manifest cannot allow only the list; a press reaches items other apps own under SystemUIServer, runs nested in run_script where GOAT cannot read the operation, and leaves a menu open on the shared screen outside GOAT's reservations",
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
    ("set_config", "driver configuration belongs to GOAT"),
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

/// Classifies an approved application identifier as either an executable path (Unix absolute path
/// or Windows drive/UNC path) or a bundle identifier.
pub fn admitted_app_from_id(id: String) -> AdmittedApp {
    let trimmed = id.trim();
    let bytes = trimmed.as_bytes();
    let is_unix_path = trimmed.starts_with('/');
    let is_windows_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    let is_windows_unc = trimmed.starts_with("\\\\");
    if is_unix_path || is_windows_drive || is_windows_unc {
        AdmittedApp::Executable {
            executable: trimmed.to_owned(),
            names: Vec::new(),
        }
    } else {
        AdmittedApp::BundleId(id)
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
fn excluded(app: &ListedApp, id: &str, host: &HashSet<String>, protected: bool) -> bool {
    let lower = id.to_lowercase();
    let goat = [
        "com.trycua.driver",
        "si.goat.desktop",
        "si.goat.desktop.nightly",
        "si.goat.desktop.dev",
        "si.goat.goat2",
        "si.goat.goat2.nightly",
        "si.goat.goat2.dev",
    ];
    let basename = lower.rsplit(['/', '\\']).next().unwrap_or("");
    if host.contains(&app_key(id))
        || goat
            .iter()
            .any(|g| lower == *g || lower == format!("{g}.computer-use"))
        || ["cua-driver", "cua-driver.exe", "goat computer use.exe"].contains(&basename)
    {
        return true;
    }
    if protected {
        return false;
    }
    if basename == "sudo" {
        return true;
    }
    let ids = [
        "com.apple.keychainaccess",
        "com.apple.systempreferences",
        "com.apple.loginwindow",
        "com.apple.securityagent",
        "com.apple.coreauthd",
        "com.apple.localauthentication.uiagent",
        "com.apple.authorizationhost",
        "com.apple.security.authorizationhost",
        "com.apple.tccd",
        "com.apple.ctkahp",
        "com.apple.usernotificationcenter",
        "com.apple.screentimeagent",
        "com.apple.screentimesettingsagent",
        "com.apple.screentimewidgetapplication",
        "com.apple.screentimeviewservice",
        "com.apple.passwords",
        "com.1password.1password",
        "com.agilebits.onepassword7",
        "com.1password.safari",
        "com.bitwarden.desktop",
        "org.keepassxc.keepassxc",
        "com.lastpass.lastpass",
        "com.dashlane.dashlanephonefinal",
        "com.nordsec.nordpass",
        "me.proton.pass.electron",
        "me.proton.pass.catalyst",
    ];
    if ids.contains(&lower.as_str()) {
        return true;
    }
    // v1 EXCLUDED_NAME: any non-letter/digit character bounds a word (regex has no lookbehind).
    static EXCLUDED_NAME: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)(1password|bitwarden|keepass(?:xc)?|lastpass|dashlane|nordpass|proton[ ._-]?pass|keychain access|passwords|system settings|system preferences|loginwindow|securityagent|coreauthd|screen time)").expect("valid regex")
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
        if !bundle.is_empty() && binary.starts_with('/') {
            bins.entry(binary.to_owned()).or_default();
        }
        if bundle.is_empty() && id.starts_with('/') {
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
    let tools = tools.unwrap_or(ALLOWED_TOOLS);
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
        let excluded: BTreeSet<String> = EXCLUDED_TOOLS.iter().map(|(s, _)| (*s).into()).collect();
        assert!(allowed.is_disjoint(&excluded));
        assert_eq!(
            allowed.union(&excluded).cloned().collect::<BTreeSet<_>>(),
            pinned
        );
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

        // v1's default tool list is ours without the tool 0.69 added.
        let v1_tools: Vec<&str> = ALLOWED_TOOLS
            .iter()
            .copied()
            .filter(|t| *t != "set_agent_cursor_badge")
            .collect();
        assert_eq!(
            capability_manifest(&admitted, Some(&v1_tools)),
            v1["fullManifest"].as_str().unwrap()
        );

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
}
