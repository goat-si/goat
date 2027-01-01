use super::*;
use crate::cua::windows_identity::LiveProcessProbe;
use serde_json::json;

const FRAME: u32 = 7000;
const CALCULATOR: &str = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";
const SETTINGS: &str =
    "windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel";

fn process(pid: u32, aumid: Option<&str>, image: &str) -> HostedProcess {
    HostedProcess {
        pid,
        aumid: aumid.map(str::to_owned),
        probe: LiveProbeOutcome::Alive(LiveProcessProbe {
            image_path: image.to_owned(),
            same_or_lower_privilege: true,
            start_time_us: 1,
        }),
    }
}

/// The app in window 10 is Calculator, in 20 Settings, and Windows names none in 30.
fn hosted(window_id: u64) -> Vec<HostedProcess> {
    match window_id {
        10 => vec![process(11, Some(CALCULATOR), r"C:\Apps\CalculatorApp.exe")],
        20 => vec![process(
            21,
            Some(SETTINGS),
            r"C:\Windows\ImmersiveControlPanel\SystemSettings.exe",
        )],
        _ => Vec::new(),
    }
}

fn resolve(window_id: u64, hosted: &dyn Fn(u64) -> Vec<HostedProcess>) -> WindowsRowIdentity {
    resolve_hosted_window_with(FRAME, window_id, &|_| Some(FRAME), hosted, &|pid| pid == 99)
}

fn window(app: Option<&str>, window_id: u64) -> WindowsRowIdentity {
    WindowsRowIdentity::HostedWindow {
        app: app.map(str::to_owned),
        window: window_grant_key(FRAME, window_id),
    }
}

#[test]
fn each_frame_window_is_the_app_inside_it() {
    assert_eq!(resolve(10, &hosted), window(Some(CALCULATOR), 10));
    // Settings is one of the apps the owner allows on Windows only.
    let settings = resolve(20, &hosted);
    if cfg!(windows) {
        assert_eq!(settings, window(Some(SETTINGS), 20));
    } else {
        assert_eq!(settings, WindowsRowIdentity::Excluded);
    }
    assert_eq!(resolve(30, &hosted), window(None, 30));
    // Two apps in one frame name neither.
    let two = |_| {
        [
            hosted(10),
            vec![process(
                12,
                Some("Other.App_8wekyb3d8bbwe!App"),
                r"C:\o.exe",
            )],
        ]
        .concat()
    };
    assert_eq!(resolve(10, &two), window(None, 10));
}

#[test]
fn a_window_without_an_app_id_cannot_carry_goat_or_an_unreadable_process() {
    let goat = |_| vec![process(5, None, r"C:\Program Files\GOAT 2\GOAT 2.exe")];
    assert_eq!(resolve(30, &goat), WindowsRowIdentity::Excluded);
    let host_owned = |_| vec![process(99, None, r"C:\node\electron.exe")];
    assert_eq!(resolve(30, &host_owned), WindowsRowIdentity::Excluded);
    let locked = |_| vec![process(5, None, r"C:\Windows\System32\LogonUI.exe")];
    assert_eq!(resolve(30, &locked), WindowsRowIdentity::Excluded);
    for probe in [
        LiveProbeOutcome::AccessDenied,
        LiveProbeOutcome::Unavailable,
    ] {
        let denied = move |_| {
            vec![HostedProcess {
                pid: 5,
                aumid: None,
                probe: probe.clone(),
            }]
        };
        assert_eq!(resolve(30, &denied), WindowsRowIdentity::Unresolved);
    }
    let elevated = |_| {
        vec![HostedProcess {
            pid: 5,
            aumid: Some(CALCULATOR.into()),
            probe: LiveProbeOutcome::Alive(LiveProcessProbe {
                image_path: r"C:\Apps\admin.exe".into(),
                same_or_lower_privilege: false,
                start_time_us: 1,
            }),
        }]
    };
    assert_eq!(resolve(30, &elevated), WindowsRowIdentity::Unresolved);
}

#[test]
fn a_binding_never_reaches_another_window_or_app() {
    let holds = |app: &str, now: WindowsRowIdentity| binding_holds(app, Some(&now));
    assert!(holds(CALCULATOR, resolve(10, &hosted)));
    // Windows gave the handle to another app of the same frame host.
    assert!(!holds(CALCULATOR, window(Some(SETTINGS), 10)));
    assert!(!holds(CALCULATOR, window(None, 10)));
    let scoped = window_grant_key(FRAME, 30);
    assert!(holds(&scoped, window(None, 30)));
    assert!(!holds(&scoped, window(None, 31)));
    assert!(!holds(&scoped, window(Some(SETTINGS), 30)));
    assert!(!holds(&scoped, WindowsRowIdentity::Excluded));
    assert!(!holds(&scoped, WindowsRowIdentity::StaleWindowOwner));
    // The frame host is gone. Any other program's window never had a frame.
    assert!(!binding_holds(&scoped, None));
    assert!(!binding_holds(CALCULATOR, None));
    assert!(binding_holds(r"c:\windows\system32\notepad.exe", None));
    // The window closed, or its handle moved to another process.
    for owner in [None, Some(8000)] {
        assert_eq!(
            resolve_hosted_window_with(FRAME, 10, &|_| owner, &hosted, &|_| false),
            WindowsRowIdentity::StaleWindowOwner
        );
    }
}

/// The check every driver call passes, whichever caller made it.
#[test]
fn a_driver_call_reaches_only_frame_windows_still_showing_what_was_approved() {
    let calculator = window(Some(CALCULATOR), 10);
    assert!(frame_call_allowed(Some(CALCULATOR), Some(&calculator)));
    for taken_over in [
        window(Some(SETTINGS), 10),
        window(None, 10),
        WindowsRowIdentity::Excluded,
        WindowsRowIdentity::Unresolved,
    ] {
        assert!(!frame_call_allowed(Some(CALCULATOR), Some(&taken_over)));
    }
    // A minimized app comes back to its frame, so its grant waits. Another app ends it, and a
    // preview opened for Calculator never shows that app.
    let preview = [CALCULATOR.to_lowercase()];
    assert!(frame_grant_holds(CALCULATOR, Some(&window(None, 10))));
    assert!(shows_one_of(Some(&calculator), &preview));
    assert!(!frame_grant_holds(
        CALCULATOR,
        Some(&window(Some(SETTINGS), 10))
    ));
    assert!(!shows_one_of(Some(&window(Some(SETTINGS), 10)), &preview));
    // The frame host ended, or nobody bound this frame window.
    assert!(!frame_call_allowed(Some(CALCULATOR), None));
    assert!(!frame_call_allowed(None, Some(&calculator)));
    // An ordinary window has no frame.
    assert!(frame_call_allowed(None, None));

    let batch = json!({"pid": 7000, "window_id": 10, "steps": [
        {"tool": "click", "args": {"pid": 7000, "window_id": "20"}},
        {"tool": "press_key", "args": {"key": "a"}}
    ]});
    assert_eq!(
        windows_of_call(&batch),
        [(Some(7000), 10), (Some(7000), 20)]
    );
    // Clicks and keys name the window in their target.
    let click = json!({"target": {"kind": "window", "pid": 7000, "window_id": 10}, "x": 1});
    assert_eq!(windows_of_call(&click), [(Some(7000), 10)]);
    assert_eq!(
        windows_of_call(&json!({"steps": [{"args": click}]})),
        [(Some(7000), 10)]
    );
    assert!(windows_of_call(&json!({"pid": 7000})).is_empty());
}

#[test]
fn packaged_ids_are_read_with_or_without_the_shell_prefix_and_app() {
    let family = "Microsoft.WindowsNotepad_8wekyb3d8bbwe";
    assert_eq!(packaged_app_id(family), Some(family));
    for raw in [
        CALCULATOR.to_owned(),
        format!(r"shell:appsFolder\{CALCULATOR}"),
        format!(r"shell:AppsFolder\{CALCULATOR}"),
    ] {
        assert_eq!(packaged_app_id(&raw), Some(CALCULATOR), "{raw}");
    }
    for raw in [
        "",
        "com.apple.TextEdit",
        "notepad.exe",
        r"C:\Windows\notepad.exe",
        r"shell:appsFolder\..\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App",
        r"shell:appsFolder\C:\Windows\regedit.exe",
        "Microsoft.WindowsNotepad_8wekyb3d8bbwe!",
        "shell:appsFolder",
    ] {
        assert_eq!(packaged_app_id(raw), None, "{raw}");
    }
    assert!(names_packaged_app(
        "microsoft.windowscalculator_8WEKYB3D8BBWE",
        CALCULATOR
    ));
    assert!(!names_packaged_app(family, CALCULATOR));
}

#[test]
fn a_package_id_finds_its_installed_apps() {
    let rows = json!([
        {"bundle_id": "Microsoft.WindowsNotepad_8wekyb3d8bbwe", "launch_path": r"shell:appsFolder\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"},
        {"bundle_id": "Two.Apps_8wekyb3d8bbwe", "launch_path": r"shell:appsFolder\Two.Apps_8wekyb3d8bbwe!A"},
        {"bundle_id": "Two.Apps_8wekyb3d8bbwe", "launch_path": r"shell:appsFolder\Two.Apps_8wekyb3d8bbwe!B"},
        {"bundle_id": null, "launch_path": r"C:\Windows\explorer.exe"}
    ]);
    let of = |package: &str| apps_of_package(rows.as_array().unwrap(), package);
    assert_eq!(
        of("Microsoft.WindowsNotepad_8wekyb3d8bbwe"),
        ["Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"]
    );
    assert_eq!(of("Two.Apps_8wekyb3d8bbwe").len(), 2);
    assert!(of("Missing.App_8wekyb3d8bbwe").is_empty());
}

#[test]
fn minimized_frame_unblocks_only_bring_to_front_for_bound_window() {
    let detached = window(None, 10);
    let calculator = window(Some(CALCULATOR), 10);
    let settings = window(Some(SETTINGS), 10);

    // Minimized bound frame with detached CoreWindow permits bring_to_front only.
    assert!(frame_call_allowed_for_tool(
        "bring_to_front",
        Some(CALCULATOR),
        Some(&detached),
        true
    ));
    // Non-minimized app: None frame remains strictly fail-closed even for bring_to_front.
    assert!(!frame_call_allowed_for_tool(
        "bring_to_front",
        Some(CALCULATOR),
        Some(&detached),
        false
    ));
    // Non-bring_to_front tools stay fail-closed even when minimized.
    for tool in [
        "click",
        "type_text",
        "press_key",
        "get_window_state",
        "run_steps",
    ] {
        assert!(
            !frame_call_allowed_for_tool(tool, Some(CALCULATOR), Some(&detached), true),
            "{tool} must stay fail-closed on minimized app: None frame"
        );
    }
    // Unbound frames and frames occupied by another app / excluded / unresolved stay fail-closed.
    assert!(!frame_call_allowed_for_tool(
        "bring_to_front",
        None,
        Some(&detached),
        true
    ));
    for bad in [
        Some(settings),
        Some(WindowsRowIdentity::Excluded),
        Some(WindowsRowIdentity::Unresolved),
        Some(WindowsRowIdentity::StaleWindowOwner),
        None,
    ] {
        assert!(
            !frame_call_allowed_for_tool("bring_to_front", Some(CALCULATOR), bad.as_ref(), true),
            "{bad:?} must stay fail-closed"
        );
    }
    // Already attached matching frame and non-frame windows remain allowed.
    assert!(frame_call_allowed_for_tool(
        "bring_to_front",
        Some(CALCULATOR),
        Some(&calculator),
        false
    ));
    assert!(frame_call_allowed_for_tool(
        "bring_to_front",
        None,
        None,
        true
    ));
}

#[tokio::test]
async fn restored_frame_reverification_accepts_reattached_app_and_revokes_takeover_or_timeout() {
    let detached = window(None, 10);
    let calculator = window(Some(CALCULATOR), 10);
    let settings = window(Some(SETTINGS), 10);

    // CoreWindow reattaches as Calculator on the third poll: accepted without revoking.
    let mut seq = [detached.clone(), detached.clone(), calculator.clone()].into_iter();
    let mut revoked = false;
    let mut waits = 0usize;
    let ok = verify_restored_frame_with(
        CALCULATOR,
        5,
        || seq.next(),
        || {
            waits += 1;
            async {}
        },
        || revoked = true,
    )
    .await;
    assert!(ok);
    assert!(!revoked);
    assert_eq!(waits, 2);

    // A different app occupies the frame after restore: revokes immediately without extra waits.
    let mut seq = [detached.clone(), settings].into_iter();
    let mut revoked = false;
    let mut waits = 0usize;
    let ok = verify_restored_frame_with(
        CALCULATOR,
        5,
        || seq.next(),
        || {
            waits += 1;
            async {}
        },
        || revoked = true,
    )
    .await;
    assert!(!ok);
    assert!(revoked);
    assert_eq!(waits, 1);

    // Identity never reattaches before budget expires: revokes and returns false.
    let mut revoked = false;
    let mut waits = 0usize;
    let ok = verify_restored_frame_with(
        CALCULATOR,
        3,
        || Some(detached.clone()),
        || {
            waits += 1;
            async {}
        },
        || revoked = true,
    )
    .await;
    assert!(!ok);
    assert!(revoked);
    assert_eq!(waits, 2);

    // Grant revocation immediately clears FRAME_WINDOWS.
    let test_pid = 9_999_001;
    let test_hwnd = 9_999_002;
    insert_frame_window_for_test(test_pid, test_hwnd, CALCULATOR);
    assert!(bound_frame_window_key(test_pid, test_hwnd).is_some());
    revoke_frame_window(test_pid, test_hwnd);
    assert!(bound_frame_window_key(test_pid, test_hwnd).is_none());
}
