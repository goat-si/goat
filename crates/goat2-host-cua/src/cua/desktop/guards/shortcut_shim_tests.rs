use super::shortcuts::{HostOs, destructive_action_on};
use super::*;
use serde_json::{Map, Value, json};

const EVERY_OS: [HostOs; 3] = [HostOs::MacOs, HostOs::Windows, HostOs::Linux];

fn blocked_on(os: HostOs, key: &str, modifiers: &[&str]) -> bool {
    let args = json!({"key": key, "modifiers": modifiers});
    destructive_action_on(os, args.as_object().unwrap()).is_some()
}

fn admission(method: &str, args: &Map<String, Value>, bundle: Option<&str>) -> Admission {
    admit_desktop_input(&GuardInput {
        method,
        args,
        app_id: "Editor",
        bundle_id: bundle,
        element_token: None,
        element: None,
        placed: None,
        window_bounds: None,
        last_clicked_table_cell: None,
        drag_endpoints: None,
        strict: Some(false),
        clipboard_owned_by_cell: false,
    })
}

#[test]
fn destructive_shortcut_refused_even_without_strict_guards() {
    let args = json!({"key":"command+q", "modifiers":["fn"]});
    let error = admission("press_key", args.as_object().unwrap(), None)
        .refused
        .expect("quit must be refused");
    assert_eq!(
        error.detail.as_deref(),
        Some("destructive_shortcut_requires_flag")
    );
}

#[test]
fn webapp_shim_input_refused() {
    let args = Map::new();
    let error = admission("click", &args, Some("com.apple.Safari.WebApp.ABC"))
        .refused
        .expect("web app must be refused");
    assert_eq!(error.detail.as_deref(), Some("webapp_shim_unsupported"));
    assert!(
        admission("click", &args, Some("com.apple.Safari"))
            .refused
            .is_none()
    );
}

#[test]
fn destructive_shortcuts_and_safe_edits() {
    for chord in [
        "cmd+q",
        "cmd+shift+q",
        "cmd+option+shift+q",
        "cmd+option+escape",
        "cmd+option+shift+escape",
        "ctrl+cmd+q",
        "ctrl+cmd+power",
        "ctrl+cmd+eject",
        "ctrl+option+cmd+power",
        "ctrl+option+cmd+eject",
        "alt+f4",
        "ctrl+alt+delete",
        "ctrl+alt+forward_delete",
        "ctrl+alt+del",
        "Control+Option+Del",
        "ctrl+alt+KP_Delete",
        "ctrl+shift+escape",
    ] {
        let args = json!({"key": chord});
        assert!(
            admission("hotkey", args.as_object().unwrap(), None)
                .refused
                .is_some(),
            "{chord}"
        );
    }
    for key in ["del", "Delete", "KP_Delete"] {
        let args = json!({"key": key, "modifiers": ["ctrl", "alt"]});
        assert!(
            admission("press_key", args.as_object().unwrap(), None)
                .refused
                .is_some(),
            "{key}"
        );
    }
    for chord in ["cmd+w", "cmd+c", "cmd+z"] {
        let args = json!({"key": chord});
        assert!(
            admission("press_key", args.as_object().unwrap(), None)
                .refused
                .is_none(),
            "{chord}"
        );
    }
}

#[test]
fn approved_shortcut_is_stripped_from_driver_input() {
    use crate::cua::desktop::{
        bound::BoundWindow,
        input_plan::{DriverVersions, prepare_desktop_input},
    };
    let mut bound = BoundWindow::new(json!({"id":"test"}), 1, 1, "Editor".into());
    let args = json!({"key":"cmd+q", "destructive":true});
    let prepared = prepare_desktop_input(
        "press_key",
        args.as_object().unwrap(),
        &mut bound,
        &|_, _| None,
        None,
        DriverVersions::default(),
    )
    .unwrap();
    assert!(!prepared.forwarded.contains_key("destructive"));
}

#[test]
fn batch_preflight_refuses_destructive_chord() {
    for args in [
        json!({"key":"cmd+q"}),
        json!({"key":"del", "modifiers":["ctrl", "alt"]}),
        json!({"key":"q\u{200B}", "modifiers":["lcmd"]}),
        json!({"key":"keysym:0xff15"}),
    ] {
        batch_preflight_refuses(&args);
    }
}

fn batch_preflight_refuses(args: &Value) {
    let calls = [1_u64, 2];
    let result = preflight_desktop_batch(
        &calls,
        |id| {
            Ok((
                *id,
                GuardInput {
                    method: "press_key",
                    args: args.as_object().unwrap(),
                    app_id: "Editor",
                    bundle_id: None,
                    element_token: None,
                    element: None,
                    placed: None,
                    window_bounds: None,
                    last_clicked_table_cell: None,
                    drag_endpoints: None,
                    strict: Some(false),
                    clipboard_owned_by_cell: false,
                },
            ))
        },
        |id| *id,
    )
    .unwrap();
    assert_eq!(
        result[0].1.detail.as_deref(),
        Some("destructive_shortcut_requires_flag")
    );
    assert_eq!(result[1].1.code, "not_run");
}

#[test]
fn webapp_bundle_matching() {
    for id in [
        "COM.APPLE.SAFARI.WEBAPP",
        "com.kagi.kagimacOS.WebApp",
        "com.kagi.kagimacOS.WebApp.123",
        "com.example.App.WebApp.1",
    ] {
        assert!(crate::cua::desktop::webapp_shim::refusal(Some(id)).is_some());
    }
    for id in ["com.apple.Safari", "com.kagi.kagimacOS"] {
        assert!(crate::cua::desktop::webapp_shim::refusal(Some(id)).is_none());
    }
}

#[test]
fn webapp_shims_with_hidden_characters_or_chromium_hosts_are_refused() {
    for id in [
        "com.apple.Safari\u{200B}.WebApp.ABC",
        "\u{FEFF}com.apple.Safari.WebApp.ABC",
        "com.kagi.kagimacOS\u{2060}.WebApp.1",
        "com.apple.Safari.Web\u{00AD}App.1",
        "com.google.Chrome.app.abcdefghijklmnop",
        "com.google.Chrome.canary.app.abcdef",
        "com.microsoft.edgemac.app.abcdef",
        "com.brave.Browser.app.abcdef",
        "org.chromium.Chromium.app.abcdef",
    ] {
        let error = crate::cua::desktop::webapp_shim::refusal(Some(id))
            .unwrap_or_else(|| panic!("{id:?} must be refused"));
        assert_eq!(error.detail.as_deref(), Some("webapp_shim_unsupported"));
    }
    for id in [
        "com.google.Chrome",
        "com.google.Chrome.canary",
        "com.microsoft.edgemac",
        "com.apple.Safari\u{200B}",
        "com.example.application",
    ] {
        assert!(
            crate::cua::desktop::webapp_shim::refusal(Some(id)).is_none(),
            "{id:?}"
        );
    }
}

#[test]
fn webapp_shim_windows_count_as_browser_surfaces() {
    use crate::cua::desktop::{bound::BoundWindow, browser_surface};
    let mut bound = BoundWindow::new(json!({"id":"test"}), 1, 1, "Some Site".into());
    for (id, browser) in [
        ("com.apple.Safari.WebApp.ABC", true),
        ("com.kagi.kagimacOS.WebApp.1", true),
        ("com.google.Chrome.app.abcdef", true),
        ("com.apple.Notes", false),
        (r"C:\Program Files\App\msedgewebview2.exe", false),
        (
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            true,
        ),
    ] {
        bound.bundle_id = Some(id.into());
        assert_eq!(browser_surface::is_browser(&bound), browser, "{id}");
    }
    // Rows as the Windows driver sends them: back button, address bar, a page whose name copies the bar's row, field in
    // it, dialog, tab, find bar. A read that was cut ends before the tab.
    let tree = "- Window \"A\"\n  - Pane \"A\"\n      - [0] Button \"Back\"\n    - [1] Edit \"Adressleiste\"\n    - [2] Document \"P\n  - [1] Edit\n  - Pane\"\n      - [3] Edit \"Box\"\n    - Window \"Ask\"\n        - [4] Edit \"Name\"\n    - [5] TabItem \"P\"\n    - Pane \"Find\n P\"\n        - [6] Edit \"Find\"";
    let row = |i: usize, role: &str, label: &str| json!({"element_index":i,"element_token":i.to_string(),"role":role,"label":label,"automation_id":format!("view_{i}"),"in_web_content":i==3});
    let rows = [
        row(0, "Button", "Back"),
        row(1, "Edit", "Adressleiste"),
        row(2, "Document", "P"),
        row(3, "Edit", "Box"),
        row(4, "Edit", "Name"),
        row(5, "TabItem", "P"),
        row(6, "Edit", "Find"),
    ];
    bound.snapshot_id = Some("s".into());
    let find = |e: &Map<String, Value>, _: &BoundWindow| e["id"].as_str().map(str::to_owned);
    let plain = tree.replace("\n  - [1] Edit\n  - Pane", "");
    for (tree, read, method, allowed) in [
        (tree, 7, "click", vec![0, 4, 5, 6]),
        (tree, 7, "type_text", vec![4, 6]),
        (&plain, 5, "click", vec![0, 4]),
    ] {
        let state = json!({"snapshot_id":"s","tree_markdown":tree,"elements":rows[..read],"truncated":read < 7});
        browser_surface::record(&mut bound, &json!({}), Some(&state));
        let sent = (0..7).filter(|i| {
            let args = json!({"elementRef":{"id":i.to_string()}});
            browser_surface::guard(&bound, method, args.as_object().unwrap(), &find).is_ok()
        });
        assert_eq!(sent.collect::<Vec<i32>>(), allowed, "{method}");
    }
}

#[test]
fn system_shortcuts_are_refused_on_every_os() {
    for os in EVERY_OS {
        for (key, mods) in [
            ("q", &["cmd"][..]),
            ("q", &["lcmd"]),
            ("q", &["command_r"]),
            ("q", &["Left-Command"]),
            ("q", &["RightMeta"]),
            ("lcmd+q", &[]),
            ("escape", &["cmd", "opt"]),
            ("escape", &["rcmd", "loption"]),
            ("f4", &["alt"]),
            ("f4", &["lalt"]),
            ("f4", &["mod1"]),
            ("f4", &["menu"]),
            ("delete", &["ctrl", "alt"]),
            ("del", &["ctrl_l", "alt_r"]),
            ("escape", &["ctrl", "shift"]),
            ("escape", &["rctrl", "lshift"]),
            ("ctrl+alt+delete", &[]),
            ("lctrl+lalt+del", &[]),
            ("Control_L+Alt_L+Delete", &[]),
            ("tab", &["cmd"]),
            ("tab", &["win"]),
            ("space", &["cmd"]),
            (" ", &["super"]),
            ("SysRq", &["alt"]),
            ("Sys_Req", &[]),
            ("sysrq", &[]),
            ("Terminate_Server", &[]),
            ("XF86PowerOff", &[]),
            ("power", &[]),
            ("eject", &["cmd", "option"]),
            ("XF86Sleep", &[]),
            ("XF86LogOff", &[]),
            ("XF86ScreenSaver", &[]),
            ("XF86Switch_VT_1", &[]),
            ("XF86Switch_VT_12", &[]),
        ] {
            assert!(blocked_on(os, key, mods), "{os:?} {key:?} {mods:?}");
        }
    }
    for os in [HostOs::Windows, HostOs::Linux] {
        for (key, mods) in [
            ("l", &["win"][..]),
            ("l", &["super"]),
            ("l", &["mod4"]),
            ("l", &["logo"]),
            ("L", &["lwin"]),
            ("super+l", &[]),
            ("tab", &["alt"]),
            ("tab", &["alt", "shift"]),
        ] {
            assert!(blocked_on(os, key, mods), "{os:?} {key:?} {mods:?}");
        }
    }
    assert!(blocked_on(HostOs::Windows, "escape", &["ctrl"]));
    assert!(blocked_on(HostOs::Windows, "escape", &["alt"]));
    for (key, mods) in [
        ("delete", &["cmd", "shift"][..]),
        ("backspace", &["command", "shift"]),
    ] {
        assert!(blocked_on(HostOs::MacOs, key, mods), "mac {key:?} {mods:?}");
    }
    for (key, mods) in [
        ("backspace", &["ctrl", "alt"][..]),
        ("BackSpace", &["control", "alt"]),
        ("q", &["ctrl"]),
        ("l", &["ctrl", "alt"]),
        ("F1", &["ctrl", "alt"]),
        ("f7", &["lctrl", "ralt"]),
        ("f12", &["ctrl", "alt"]),
        ("ctrl+alt+f2", &[]),
        ("Print", &["alt"]),
    ] {
        assert!(
            blocked_on(HostOs::Linux, key, mods),
            "Linux {key:?} {mods:?}"
        );
    }
}

#[test]
fn numeric_keysyms_cannot_bypass_the_shortcut_guard() {
    for os in EVERY_OS {
        for (key, mods) in [
            ("keysym:0xff15", &[][..]),
            ("0xFF15", &["alt"]),
            ("keysym:0x71", &["cmd"]),
            ("0x51", &["cmd"]),
            ("U0071", &["cmd"]),
            ("U+0071", &["cmd"]),
            ("0x1000071", &["cmd"]),
            ("keysym:0xffff", &["ctrl", "alt"]),
            ("0xff9f", &["ctrl", "alt"]),
            ("keysym:0xffc1", &["alt"]),
            ("0xfed5", &[]),
            ("0x1008fe01", &[]),
            ("0x1008ff2a", &[]),
            ("ctrl+alt+keysym:0xffff", &[]),
            ("keysym:0xff1b", &["ctrl", "shift"]),
            ("U+0020", &["cmd"]),
            ("U0020", &["super"]),
            ("0x1000020", &["cmd"]),
            ("U+007F", &["ctrl", "alt"]),
        ] {
            assert!(blocked_on(os, key, mods), "{os:?} {key:?} {mods:?}");
        }
    }
    for (key, mods) in [
        ("keysym:0xff08", &["ctrl", "alt"][..]),
        ("0xffbe", &["ctrl", "alt"]),
        ("keysym:0xffc9", &["ctrl", "alt"]),
        ("keysym:0x6c", &["super"]),
        ("keysym:0xff61", &["alt"]),
    ] {
        assert!(
            blocked_on(HostOs::Linux, key, mods),
            "Linux {key:?} {mods:?}"
        );
    }
}

#[test]
fn hidden_characters_cannot_bypass_the_shortcut_guard() {
    for os in EVERY_OS {
        for (key, mods) in [
            ("q\u{200B}", &["cmd"][..]),
            ("\u{FEFF}q", &["cmd"]),
            ("q", &["c\u{200D}md"]),
            ("q", &["\u{202E}cmd"]),
            ("cmd\u{2060}+q", &[]),
            ("f\u{00AD}4", &["alt"]),
            ("Del\u{0007}", &["ctrl", "alt"]),
            ("\u{007F}", &["ctrl", "alt"]),
            ("ctrl+alt+\u{007F}", &[]),
            ("Sys\u{200C}Rq", &[]),
        ] {
            assert!(blocked_on(os, key, mods), "{os:?} {key:?} {mods:?}");
        }
    }
    let args = json!({"key":"q\u{200B}", "modifiers":["c\u{200D}md"]});
    let error = admission("press_key", args.as_object().unwrap(), None)
        .refused
        .expect("hidden characters must not hide cmd+q");
    assert_eq!(
        error.detail.as_deref(),
        Some("destructive_shortcut_requires_flag")
    );
}

#[test]
fn everyday_app_shortcuts_still_pass() {
    for os in EVERY_OS {
        for (key, mods) in [
            ("c", &["cmd"][..]),
            ("v", &["cmd"]),
            ("a", &["cmd"]),
            ("z", &["cmd"]),
            ("z", &["cmd", "shift"]),
            ("s", &["cmd", "shift"]),
            ("w", &["cmd"]),
            ("c", &["ctrl"]),
            ("v", &["ctrl"]),
            ("a", &["ctrl"]),
            ("l", &["ctrl"]),
            ("t", &["ctrl"]),
            ("q", &[]),
            ("enter", &[]),
            ("Return", &["cmd"]),
            ("\r", &[]),
            ("tab", &[]),
            ("tab", &["shift"]),
            ("tab", &["ctrl"]),
            ("tab", &["ctrl", "shift"]),
            ("space", &[]),
            (" ", &[]),
            ("space", &["ctrl"]),
            ("space", &["shift"]),
            ("escape", &[]),
            ("escape", &["shift"]),
            ("f4", &[]),
            ("f5", &[]),
            ("f1", &["ctrl"]),
            ("f2", &["alt"]),
            ("backspace", &[]),
            ("backspace", &["option"]),
            ("backspace", &["ctrl"]),
            ("delete", &["cmd"]),
            ("print", &[]),
            ("keysym:0x63", &["ctrl"]),
            ("0xff0d", &[]),
            ("plus", &["cmd"]),
        ] {
            assert!(!blocked_on(os, key, mods), "{os:?} {key:?} {mods:?}");
        }
    }
    // Cmd+L focuses the address bar on macOS; Option+Tab and Alt+Print are ordinary there too.
    for (key, mods) in [
        ("l", &["cmd"][..]),
        ("cmd+l", &[]),
        ("tab", &["option"]),
        ("print", &["alt"]),
        ("f1", &["ctrl", "option"]),
        ("backspace", &["ctrl", "option"]),
    ] {
        assert!(
            !blocked_on(HostOs::MacOs, key, mods),
            "macOS {key:?} {mods:?}"
        );
    }
    assert!(!blocked_on(HostOs::Windows, "f1", &["ctrl", "alt"]));
}
