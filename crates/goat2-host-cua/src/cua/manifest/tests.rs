// discipline-allow: test-bloat-ratio These tests cover manifest.rs and HelperSafety.swift sync under sibling paths.
use super::*;
/// Tools the pinned driver still offers and later drivers dropped. GOAT sends none, so it names none, and the driver
/// refuses what its manifest does not name.
const RETIRED: &[&str] = &[
    "verify_state",
    "run_script",
    "get_guide",
    "page",
    "browser_click",
    "browser_dialog",
    "browser_download",
    "browser_fill_secret",
    "browser_key",
    "browser_motion_policy",
    "browser_navigate",
    "browser_pointer",
    "browser_select",
    "browser_set_input_files",
    "browser_type",
];

#[test]
fn a_manifest_names_only_tools_of_the_drivers_generation() {
    let released: BTreeMap<String, Vec<String>> = serde_json::from_str(include_str!(
        "../../../tests/fixtures/cua/upstream-0.87.0-linux-tools.json"
    ))
    .unwrap();
    for version in ["0.87.0", "0.88.1-goat.3", "1.0.0"] {
        let tools = ToolSet::of_version(version);
        assert_eq!(tools, ToolSet::Merged, "{version}");
        for read_only in [false, true] {
            for tool in tools.startup_tools(read_only) {
                assert!(released.contains_key(tool), "{tool} is not in 0.87.0");
            }
            for tool in tools.extra_tools(read_only) {
                assert!(!released.contains_key(tool), "{tool} needs no listing");
            }
        }
    }
    for version in [
        "0.79.2-goat.7",
        "0.79.2-goat.8",
        "0.86.0",
        "0.87.0-goat.1",
        " 0.87.0-goat.1 ",
        "0.87.0-goat.2",
        " 0.87.0-goat.2 ",
        "",
        "new",
    ] {
        let tools = ToolSet::of_version(version);
        assert_eq!(tools, ToolSet::Split, "{version}");
        assert!(tools.extra_tools(false).is_empty());
        assert_eq!(
            tools.startup_tools(false),
            [ALLOWED_TOOLS, HOST_ONLY_TOOLS].concat()
        );
    }
    let read_only = ToolSet::Merged.startup_tools(true);
    assert_eq!(
        read_only,
        [
            "check_permissions",
            "list_apps",
            "list_windows",
            "get_window_state"
        ]
    );
}

#[test]
fn pinned_tools_are_partitioned() {
    let pinned: BTreeSet<String> = serde_json::from_str(include_str!(
        "../../../tests/fixtures/cua/pinned-tool-names.json"
    ))
    .unwrap();
    let allowed: BTreeSet<String> = ALLOWED_TOOLS.iter().map(|s| (*s).into()).collect();
    let host_only: BTreeSet<String> = HOST_ONLY_TOOLS.iter().map(|s| (*s).into()).collect();
    let excluded: BTreeSet<String> = EXCLUDED_TOOLS.iter().map(|(s, _)| (*s).into()).collect();
    assert!(allowed.is_disjoint(&excluded));
    assert!(host_only.is_disjoint(&allowed));
    assert!(host_only.is_disjoint(&excluded));
    let named: BTreeSet<String> = allowed
        .union(&excluded)
        .chain(&host_only)
        .cloned()
        .collect();
    assert_eq!(named.difference(&pinned).count(), 0);
    let left: BTreeSet<&str> = pinned.difference(&named).map(String::as_str).collect();
    assert_eq!(left, RETIRED.iter().copied().collect());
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
        "verify_state",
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
        assert!(is_excluded_application_on(s, false), "{s}");
    }
    for s in ["mybitwardenapp", "猫passwords猫", "TextEdit"] {
        assert!(!is_excluded_application_on(s, false), "{s}");
    }
}
/// Owner decision 2027-01-01: these are controllable on Windows, and nowhere else.
#[test]
fn windows_allows_the_owners_protected_apps_and_still_blocks_the_rest() {
    for app in [
        r"C:\Windows\regedit.exe",
        "Registry Editor",
        r"C:\Windows\System32\Taskmgr.exe",
        "Task Manager",
        r"C:\Program Files\WindowsApps\Microsoft.SecHealthUI_1_x64__8wekyb3d8bbwe\SecHealthUI.exe",
        "Microsoft.SecHealthUI_8wekyb3d8bbwe!SecHealthUI",
        "Windows Security",
        r"C:\Windows\System32\CredentialUIBroker.exe",
        r"C:\Windows\ImmersiveControlPanel\SystemSettings.exe",
        "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel",
        r"C:\Program Files\1Password\1Password.exe",
        r"C:\Program Files\Bitwarden\Bitwarden.exe",
        r"C:\Program Files\KeePassXC\KeePassXC.exe",
        "Proton Pass",
        "Enpass",
        r"C:\Windows\System32\consent.exe",
        r"C:\Windows\System32\credwiz.exe",
        r"C:\Windows\System32\runas.exe",
    ] {
        assert!(!is_excluded_application_on(app, true), "{app}");
        assert!(is_excluded_application_on(app, false), "{app}");
        assert!(
            is_sensitive_application(app),
            "{app} keeps its privacy protection"
        );
    }
    for app in [
        // GOAT itself, however it is named.
        r"C:\Program Files\GOAT 2\GOAT 2.exe",
        r"C:\Program Files\GOAT 2\GOAT 2 (Dev).exe",
        r"C:\Program Files\GOAT 2\GOAT 2 (Nightly).exe",
        r"C:\Program Files\GOAT 2\resources\bin\goat2-host.exe",
        r"C:\Program Files\GOAT 2\resources\bin\goat2-pen.exe",
        r"C:\Program Files\GOAT 2\resources\bin\cua-driver-uia.exe",
        "si.goat.goat2",
        // The lock screen, and admin tools the owner did not name.
        r"C:\Windows\System32\LogonUI.exe",
        r"C:\Windows\System32\winlogon.exe",
        r"C:\Windows\System32\mmc.exe",
        // An allowed name does not open a blocked program.
        r"C:\Registry Editor\mmc.exe",
        "com.apple.keychainaccess",
        "polkit",
    ] {
        assert!(is_excluded_application_on(app, true), "{app}");
    }
}

#[test]
fn a_frame_window_is_granted_alone_and_never_as_its_host_process() {
    let key = window_grant_key(7000, 77);
    assert_eq!(parse_window_grant_key(&key), Some((7000, 77)));
    for other in [
        "pid 7000",
        "pid 7000 window 0",
        "pid 7000 window 077",
        "pid 7000 window 77 ",
    ] {
        assert_eq!(parse_window_grant_key(other), None, "{other:?}");
    }
    assert!(crate::cua::approvals::is_ephemeral_pid_key(&key));
    let window = admitted_app_from_id(key);
    assert_eq!(
        window,
        AdmittedApp::Window {
            pid: 7000,
            window_id: 77
        }
    );
    let text = capability_manifest(
        &[window, AdmittedApp::BundleId("org.example".into())],
        Some(&["click"]),
    );
    assert!(text.contains(
        "  desktop:\n    display: true\n    windows:\n      - pid: 7000\n        window_id: 77\n  apps:\n    - bundle_id: \"org.example\"\n"
    ), "{text}");
    assert!(!text.to_lowercase().contains("applicationframehost"));
    assert_eq!(manifest_applications(&text).unwrap(), ["org.example"]);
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
        "../../../tests/fixtures/cua/v1-manifest-golden.json"
    ))
    .unwrap();
    #[derive(Deserialize)]
    struct Listing {
        apps: Vec<ListedApp>,
    }
    let listing: Listing = serde_json::from_str(include_str!(
        "../../../tests/fixtures/cua/list-apps-0.69.json"
    ))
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
            AdmittedApp::Window { .. } => panic!("a listing admits apps only"),
        })
        .collect();
    let expected_admitted: Vec<String> = v1_admitted
        .iter()
        .filter(|id| !is_script_runner_bundle(id))
        .cloned()
        .collect();
    assert_eq!(ours, expected_admitted);
    let newly_excluded: Vec<&str> = v1_admitted
        .iter()
        .map(String::as_str)
        .filter(|id| !ours.iter().any(|o| o == id))
        .collect();
    assert_eq!(
        newly_excluded,
        [
            "com.apple.Automator",
            "com.apple.ScriptEditor2",
            "com.apple.shortcuts"
        ]
    );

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
    let v1_apps: Vec<AdmittedApp> = v1_admitted
        .iter()
        .cloned()
        .map(admitted_app_from_id)
        .collect();
    assert_eq!(capability_manifest(&v1_apps, Some(&v1_tools)), full);
    // Ours adds what driver 0.69 brought and drops, as excluded, what GOAT 2 never sends.
    let allowed: BTreeSet<&str> = ALLOWED_TOOLS.iter().copied().collect();
    let v1_set: BTreeSet<&str> = v1_tools.iter().copied().collect();
    assert_eq!(
        allowed.difference(&v1_set).copied().collect::<Vec<_>>(),
        ["menu_bar_extras", "set_agent_cursor_badge"]
    );
    for dropped in v1_set.difference(&allowed) {
        assert!(
            RETIRED.contains(dropped) || EXCLUDED_TOOLS.iter().any(|(name, _)| name == dropped),
            "{dropped}"
        );
    }

    for (name, excluded) in v1["excluded"].as_object().unwrap() {
        assert_eq!(
            is_excluded_application_on(name, false),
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
        r"C:\Windows\System32\vaultcmd.exe",
        r"C:\Windows\regedit.exe",
        r"C:\Windows\System32\mmc.exe",
        r"C:\Windows\System32\taskmgr.exe",
        r"C:\Windows\System32\LogonUI.exe",
        r"C:\Windows\System32\winlogon.exe",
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
        assert!(
            is_excluded_application_on(s, false),
            "expected excluded: {s}"
        );
    }
    for s in [
        r"C:\Program Files\Notepad++\notepad++.exe",
        "D:/Apps/Code/Code.exe",
        "/usr/bin/gedit",
        "Firefox",
    ] {
        assert!(
            !is_excluded_application_on(s, false),
            "expected allowed: {s}"
        );
    }
    // consent.exe, credwiz.exe and runas.exe are unblocked on Windows (matching cua-driver
    // 0.87.0-goat.2 session-only grants) while staying excluded off Windows.
    for s in [
        r"C:\Windows\System32\consent.exe",
        r"C:\Windows\System32\credwiz.exe",
        r"C:\Windows\System32\runas.exe",
    ] {
        assert!(
            !is_excluded_application_on(s, true),
            "expected allowed on Windows: {s}"
        );
        assert!(
            is_excluded_application_on(s, false),
            "expected excluded off Windows: {s}"
        );
    }
    assert!(
        is_excluded_application_on(r"C:\Windows\System32\LogonUI.exe", true),
        "LogonUI.exe stays excluded on Windows"
    );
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
            AdmittedApp::Window { .. } => true,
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
        assert!(
            is_excluded_application_on(app, false),
            "{app} must be excluded"
        );
    }
    for app in [
        "org.gnome.TextEditor",
        "org.gnome.SettingsDaemon.Extra",
        r"C:\Windows\System32\notepad.exe",
        "Settings Sync Helper",
    ] {
        assert!(
            !is_excluded_application_on(app, false),
            "{app} must stay controllable"
        );
    }
}

#[test]
fn excluded_bundle_ids_ssot_is_sorted_unique_and_complete() {
    let all = EXCLUDED_BUNDLE_IDS;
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
            is_excluded_application_on(id, false),
            "bundle id must be excluded: {id}"
        );
    }
    assert!(
        all.contains(&"com.apple.passbook") && all.contains(&"com.apple.wallet"),
        "Tier A SSOT must include com.apple.passbook and com.apple.wallet"
    );
}

#[test]
fn excluded_name_literal_regex_compiles() {
    assert!(is_excluded_application_on("Bitwarden", false));
}

#[test]
fn every_vault_and_one_time_code_app_is_excluded() {
    for id in [
        "com.keepersecurity.passwordmanager",
        "com.keepersecurity.keeper",
        "Keeper Password Manager",
        "in.sinew.Enpass-Desktop",
        "in.sinew.enpass6",
        "Enpass",
        "com.yubico.authenticator",
        "com.yubico.yubioath",
        "Yubico Authenticator",
        "com.1password.1password8",
        "com.agilebits.onepassword-osx",
        "com.bitwarden.desktop.helper",
        "org.keepassxc.keepassxc.proxy",
    ] {
        assert!(is_excluded_application_on(id, false), "{id}");
    }
    for id in [
        "com.apple.Notes",
        "Timekeeper",
        "com.example.bookkeeper",
        "com.example.yubicolor",
    ] {
        assert!(!is_excluded_application_on(id, false), "{id}");
    }
    for id in [
        "com.keepersecurity.passwordmanager",
        "com.yubico.authenticator",
        "com.yubico.yubioath",
        "in.sinew.enpass-desktop",
    ] {
        assert!(EXCLUDED_BUNDLE_IDS.contains(&id), "{id}");
        assert!(PROTECTED_BUNDLE_IDS.contains(&id), "{id}");
    }
    for prefix in [
        "com.1password.",
        "com.agilebits.onepassword",
        "com.bitwarden.",
        "org.keepassxc.",
        "com.keepersecurity.",
        "in.sinew.enpass",
        "com.yubico.",
    ] {
        assert!(PROTECTED_BUNDLE_PREFIXES.contains(&prefix), "{prefix}");
        assert!(is_protected_bundle(&format!("{prefix}x")), "{prefix}");
    }
}

/// #5789: a Linux bind names an app by its executable, so GOAT's own Linux desktop is excluded by file name, as
/// the driver is, even with protected apps allowed.
#[test]
fn goat_linux_desktop_executables_are_never_admitted() {
    for exe in [
        "/opt/GOAT 2/goat2-desktop",
        "/home/me/Applications/goat2-desktop-nightly",
        "/usr/lib/goat2/cua-driver",
    ] {
        assert!(
            is_excluded_application_on(exe, false) && is_excluded_application_on(exe, true),
            "{exe}"
        );
        assert!(
            admitted_applications(
                &[ListedApp {
                    executable: Some(exe.into()),
                    ..ListedApp::default()
                }],
                &[],
                true
            )
            .is_empty(),
            "{exe}"
        );
    }
    assert!(!is_excluded_application_on(
        "/usr/bin/gnome-text-editor",
        false
    ));
}

/// The quoted strings of the Swift array literal that starts after the first marker.
fn swift_strings(source: &str, marker: &str) -> Vec<String> {
    let start = source
        .find(marker)
        .unwrap_or_else(|| panic!("{marker} not found"))
        + marker.len();
    let body = &source[start..];
    let end = body.find(']').expect("the Swift array closes");
    body[..end]
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_swift_helper_blocks_the_same_bundles() {
    let helper = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/desktop/native/computer-use-helper");
    let read = |name: &str| std::fs::read_to_string(helper.join(name)).expect(name);
    let source = read("HelperSafety.swift");
    let mut swift = swift_strings(&source, "alwaysBlockedBundleIds: Set<String> = [");
    swift.extend(swift_strings(&source, "alwaysBlockedBundleIds.union(["));
    swift.sort();
    assert_eq!(swift, EXCLUDED_BUNDLE_IDS);
    assert_eq!(
        swift_strings(&source, "protectedBundlePrefixes: [String] = ["),
        PROTECTED_BUNDLE_PREFIXES
    );
    // The Swift test's own list runs on macOS only, so its drift is caught here.
    let test = read("tests/HelperSafetyTests.swift");
    assert_eq!(
        swift_strings(&test, "expectedSyncedExcluded: [String] = ["),
        EXCLUDED_BUNDLE_IDS
    );
}

#[test]
fn password_manager_aliases_are_excluded() {
    for id in [
        "com.dashlane.Dashlane",
        "com.dashlane.dashlanephonefinal.helper",
        "com.lastpass.LastPass",
        "com.lastpass.lastpassmacdesktop",
        "com.lastpass.lastpassmacdesktop.safariext",
        "com.nordsec.nordpass.safari.extension",
        "com.SiberSystems.RoboForm",
        "com.sibersystems.RoboFormMac",
        "com.hicknhacksoftware.MacPass",
        "me.proton.pass.electron.xpcservice",
        "org.keepassx.keepassxc",
    ] {
        assert!(is_protected_bundle(id), "{id}");
        assert!(is_excluded_application_on(id, false), "{id}");
    }
    assert!(
        is_excluded_application_on("RoboForm", false)
            && is_excluded_application_on("MacPass", false)
    );
    for id in [
        "com.nordsec.nordvpn",
        "me.proton.mail",
        "com.example.dashlane2",
    ] {
        assert!(!is_protected_bundle(id), "{id}");
    }
}

#[test]
fn macos_script_runner_apps_are_excluded_without_narrower_rules() {
    for id in [
        "com.apple.scripteditor2",
        "com.apple.ScriptEditor2",
        "com.apple.automator",
        "com.apple.Automator",
        "com.apple.shortcuts",
        "com.apple.Shortcuts",
    ] {
        assert!(
            is_script_runner_bundle(id) && is_protected_bundle(id),
            "{id}"
        );
        assert!(
            is_excluded_application_on(id, false)
                && is_excluded_application_on(id, true)
                && is_sensitive_application(id),
            "{id}"
        );
        assert!(
            EXCLUDED_BUNDLE_IDS.contains(&id.to_ascii_lowercase().as_str())
                && PROTECTED_BUNDLE_IDS.contains(&id.to_ascii_lowercase().as_str()),
            "{id}"
        );
    }
    let app = |b: &str| ListedApp {
        bundle_id: Some(b.into()),
        ..ListedApp::default()
    };
    let apps = [
        app("com.apple.ScriptEditor2"),
        app("com.apple.Automator"),
        app("com.apple.shortcuts"),
        app("com.apple.TextEdit"),
    ];
    assert_eq!(
        admitted_applications(&apps, &[], false),
        vec![AdmittedApp::BundleId("com.apple.TextEdit".into())]
    );
    assert_eq!(
        requestable_apps(&apps, &[], false),
        vec!["com.apple.TextEdit"]
    );
    for safe in ["shortcuts", "Keyboard Shortcuts", "com.apple.TextEdit"] {
        assert!(
            !is_script_runner_bundle(safe) && !is_excluded_application_on(safe, false),
            "{safe}"
        );
    }
}
