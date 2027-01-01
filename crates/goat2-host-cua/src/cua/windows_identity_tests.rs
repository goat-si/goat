use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

use goat2_contracts::{
    ComputerUseApp, InputAccepted, LogEvent, RequestId, RequestKind, RequestOpened, RequestOrigin,
    RequestOutcome, RequestResolved, RunId, ThreadId,
};
use serde_json::json;

use super::*;
use crate::cua::approvals::{AppAnswer, AppApprovals, AppVerdict};
use crate::cua::desk_log::{
    always_allowed_apps_in, always_allowed_in, carry_app_always_allows, carry_late_answers,
    mentioned_app_admitted_in, request_id,
};
use crate::cua::desktop::host::{ListKey, bundle_of, with_holders_with_resolver};
use crate::cua::desktop::windows::match_bind_window;
use crate::cua::leases::AppHolder;
use crate::cua::manifest::{AdmittedApp, admitted_app_from_id, is_excluded_application};
use crate::cua::pid_ownership::{
    PidIdentity, PidOwnershipKind, ProcessInspector, classify_pid_ownership,
    is_windows_host_owned_pid_with,
};

#[test]
fn windows_executable_path_normalization_accepts_valid_and_rejects_malformed() {
    for (raw, expected) in [
        (
            r"C:\Users\dev\my-app\node_modules\electron\dist\electron.exe",
            r"c:\users\dev\my-app\node_modules\electron\dist\electron.exe",
        ),
        (
            "C:/Users/dev/my-app/electron.exe",
            r"c:\users\dev\my-app\electron.exe",
        ),
        (
            r"\\?\C:\Program Files\Demo\Demo.EXE",
            r"c:\program files\demo\demo.exe",
        ),
        (
            r"\\server\share\Tools\App.exe",
            r"\\server\share\tools\app.exe",
        ),
        (
            r"\\?\UNC\Server\Share\Tools\App.exe",
            r"\\server\share\tools\app.exe",
        ),
    ] {
        assert_eq!(
            normalize_windows_executable_path(raw).as_deref(),
            Some(expected),
            "{raw}"
        );
        assert_eq!(
            admitted_app_from_id(expected.to_owned()),
            AdmittedApp::Executable {
                executable: expected.to_owned(),
                names: Vec::new(),
            }
        );
    }

    for invalid in [
        "",
        "   ",
        "electron.exe",
        r"..\electron.exe",
        r"dir\electron.exe",
        "C:electron.exe",
        r"\Windows\notepad.exe",
        r"C:\",
        r"C:\Apps\app.exe\",
        "C:/Apps/app.exe/",
        r"C:\Apps\\app.exe",
        r"C:\Apps\..\Windows\regedit.exe",
        r"C:\Apps\.\app.exe",
        r"\\.\C:\Apps\app.exe",
        "//./C:/Apps/app.exe",
        r"\\.\pipe\goat",
        "//?/C:/Apps/app.exe",
        r"\\?\C:/Apps/app.exe",
        r"\\?\\C:\Apps\app.exe",
        r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\app.exe",
        r"\\?\GlobalRoot\Device\HarddiskVolume1\app.exe",
        r"C:\Windows\System32\taskmgr.exe::$DATA",
        r"C:\Apps\dir:stream\app.exe",
        r"C:\Windows\regedit.exe.",
        r"C:\Windows\regedit.exe ",
        r"C:\Apps.\app.exe",
        r"C:\Apps\bad<name>.exe",
        r"C:\Apps\bad*name.exe",
        r"\\server",
        r"\\server\share",
        r"\\?\UNC\server\share",
        "C:\\Apps\\line\nbreak.exe",
        "C:\\Apps\\sep\u{2028}app.exe",
        "C:\\Apps\\sep\u{2029}app.exe",
        "/usr/bin/sleep",
    ] {
        assert_eq!(
            normalize_windows_executable_path(invalid),
            None,
            "must reject invalid Windows executable path: {invalid:?}"
        );
    }
}

#[test]
fn goat14_launch_path_without_bundle_id_persists_always_allow_across_restarts() {
    let row_pid1 = json!({
        "pid": 40332,
        "name": "electron.exe",
        "bundle_id": null,
        "launch_path": r"C:\Users\dev\my-app\node_modules\electron\dist\electron.exe"
    });
    let row_pid2 = json!({
        "pid": 51904,
        "name": "electron.exe",
        "bundle_id": null,
        "launch_path": "C:/Users/dev/my-app/node_modules/electron/dist/Electron.exe"
    });

    let id1 = resolve_windows_row_identity_with(
        row_pid1.as_object(),
        40332,
        100,
        &["electron.exe"],
        &|_| None,
        &|_| LiveProbeOutcome::Unavailable,
        &|_| false,
    );
    let id2 = resolve_windows_row_identity_with(
        row_pid2.as_object(),
        51904,
        200,
        &["electron.exe"],
        &|_| None,
        &|_| LiveProbeOutcome::Unavailable,
        &|_| false,
    );
    let expected = r"c:\users\dev\my-app\node_modules\electron\dist\electron.exe";
    assert_eq!(id1, WindowsRowIdentity::Stable(expected.to_owned()));
    assert_eq!(id2, WindowsRowIdentity::Stable(expected.to_owned()));

    let mut approvals = AppApprovals::default();
    let thread = ThreadId::new("thr-win");
    let run1 = RunId::new("run-1");
    let run2 = RunId::new("run-2");
    approvals
        .answer(&thread, &run1, expected, AppAnswer::AlwaysAllow)
        .unwrap();
    approvals.run_ended(&thread, &run1);
    assert_eq!(
        approvals.verdict(&thread, &run2, expected),
        AppVerdict::Allowed,
        "restarted process with new PID must hit persisted AlwaysAllow"
    );

    // match_bind_window matches normalized bundle_id against launch_path with bundle_id: null.
    let listed_apps = json!([row_pid2]);
    let listed_windows = json!([{"pid": 51904, "window_id": 200, "title": "My App"}]);
    let (matched_pid, matched_row, _) = match_bind_window(
        Some(&listed_apps),
        Some(&listed_windows),
        Some(expected),
        None,
        200,
        false,
    )
    .expect("match_bind_window must match normalized launch_path");
    assert_eq!(matched_pid, 51904);
    assert!(matched_row.is_some());
}

#[test]
fn goat13_missing_bundle_and_launch_path_resolves_non_elevated_and_fails_closed_otherwise() {
    let row = json!({
        "pid": 40332,
        "name": "electron.exe",
        "bundle_id": null,
        "launch_path": null
    });
    let expected = r"c:\users\dev\my-app\node_modules\electron\dist\electron.exe";

    // Non-elevated live process -> Stable normalized path.
    let stable = resolve_windows_row_identity_with(
        row.as_object(),
        40332,
        100,
        &[],
        &|_| Some(40332),
        &|_| {
            LiveProbeOutcome::Alive(LiveProcessProbe {
                image_path: r"C:\Users\dev\my-app\node_modules\electron\dist\electron.exe".into(),
                same_or_lower_privilege: true,
                start_time_us: 1000,
            })
        },
        &|_| false,
    );
    assert_eq!(stable, WindowsRowIdentity::Stable(expected.to_owned()));

    // Elevated / UIPI-restricted process -> fails closed to Unresolved (even with launch_path!).
    let row_with_lp = json!({
        "pid": 40332,
        "name": "admin-tool.exe",
        "bundle_id": null,
        "launch_path": r"C:\Tools\admin-tool.exe"
    });
    let elevated = resolve_windows_row_identity_with(
        row_with_lp.as_object(),
        40332,
        100,
        &[],
        &|_| Some(40332),
        &|_| {
            LiveProbeOutcome::Alive(LiveProcessProbe {
                image_path: r"C:\Tools\admin-tool.exe".into(),
                same_or_lower_privilege: false,
                start_time_us: 1000,
            })
        },
        &|_| false,
    );
    assert_eq!(elevated, WindowsRowIdentity::Unresolved);

    // OpenProcess AccessDenied -> fails closed to Unresolved (even with launch_path!).
    let denied = resolve_windows_row_identity_with(
        row_with_lp.as_object(),
        40332,
        100,
        &[],
        &|_| Some(40332),
        &|_| LiveProbeOutcome::AccessDenied,
        &|_| false,
    );
    assert_eq!(denied, WindowsRowIdentity::Unresolved);

    // Exited / unavailable process with no launch_path -> fails closed to Unresolved (never bare name).
    let exited = resolve_windows_row_identity_with(
        row.as_object(),
        40332,
        100,
        &["electron.exe"],
        &|_| None,
        &|_| LiveProbeOutcome::Unavailable,
        &|_| false,
    );
    assert_eq!(exited, WindowsRowIdentity::Unresolved);

    // row_matches_app_id_with matches 0.73.1-goat.13 row via non-elevated live probe, refuses elevated.
    assert!(row_matches_app_id_with(
        row.as_object().unwrap(),
        expected,
        &|_| LiveProbeOutcome::Alive(LiveProcessProbe {
            image_path: r"C:\Users\dev\my-app\node_modules\electron\dist\electron.exe".into(),
            same_or_lower_privilege: true,
            start_time_us: 1000,
        }),
    ));
    assert!(!row_matches_app_id_with(
        row.as_object().unwrap(),
        expected,
        &|_| LiveProbeOutcome::Alive(LiveProcessProbe {
            image_path: r"C:\Users\dev\my-app\node_modules\electron\dist\electron.exe".into(),
            same_or_lower_privilege: false,
            start_time_us: 1000,
        }),
    ));
}

#[test]
fn security_exclusions_uwp_host_mismatch_and_toctou_cannot_be_bypassed() {
    // 1. ADS, trailing-dot & trailing-separator exclusion bypass defense-in-depth + Windows GOAT.
    for excluded_id in [
        r"C:\Windows\System32\LogonUI.exe::$DATA",
        r"C:\Windows\System32\mmc.exe.",
        r"C:\Windows\System32\mmc.exe\",
        r"C:\Program Files\GOAT 2\GOAT 2.exe",
        r"C:\Program Files\GOAT 2\GOAT 2 (Dev).exe",
        r"C:\Program Files\GOAT 2\GOAT 2 (Nightly).exe",
        r"C:\Program Files\GOAT 2\resources\bin\goat2-host.exe",
        r"C:\Program Files\GOAT 2\resources\bin\cua-driver-uia.exe",
        r"C:\Program Files\GOAT 2\resources\bin\goat2-pen.exe",
    ] {
        assert!(
            is_excluded_application(excluded_id),
            "must be excluded: {excluded_id}"
        );
    }

    // 2. Spoofed benign name over an elevated excluded executable still returns Excluded.
    let benign_row = json!({
        "pid": 9001,
        "name": "Notepad",
        "bundle_id": null,
        "launch_path": null
    });
    let spoofed_excluded = resolve_windows_row_identity_with(
        benign_row.as_object(),
        9001,
        55,
        &["Notepad"],
        &|_| Some(9001),
        &|_| {
            LiveProbeOutcome::Alive(LiveProcessProbe {
                image_path: r"C:\Windows\System32\mmc.exe".into(),
                same_or_lower_privilege: false,
                start_time_us: 500,
            })
        },
        &|_| false,
    );
    assert_eq!(spoofed_excluded, WindowsRowIdentity::Excluded);

    // 3. Long path (> 256 UTF-16 code units) ending in an excluded binary is still Excluded.
    let deep_dir = "sub\\".repeat(70);
    let long_excluded = format!(r"C:\{deep_dir}goat2-host.exe");
    assert!(long_excluded.encode_utf16().count() > 256);
    assert_eq!(
        resolve_windows_row_identity_with(
            benign_row.as_object(),
            9002,
            56,
            &[],
            &|_| Some(9002),
            &|_| LiveProbeOutcome::Alive(LiveProcessProbe {
                image_path: long_excluded.clone(),
                same_or_lower_privilege: true,
                start_time_us: 500,
            }),
            &|_| false,
        ),
        WindowsRowIdentity::Excluded
    );

    // 4. Host-owned PID (GOAT itself running as unpacked electron.exe) returns Excluded.
    let goat_electron = json!({
        "pid": 40332,
        "name": "electron.exe",
        "bundle_id": null,
        "launch_path": r"C:\repo\apps\desktop\node_modules\electron\dist\electron.exe"
    });
    assert_eq!(
        resolve_windows_row_identity_with(
            goat_electron.as_object(),
            40332,
            100,
            &[],
            &|_| Some(40332),
            &|_| LiveProbeOutcome::Unavailable,
            &|pid| pid == 40332,
        ),
        WindowsRowIdentity::Excluded
    );

    // 5. Live kernel image disagreeing with driver-supplied launch_path fails closed.
    let mismatched_row = json!({
        "pid": 8080,
        "name": "demo.exe",
        "bundle_id": null,
        "launch_path": r"C:\Apps\Benign\demo.exe"
    });
    assert_eq!(
        resolve_windows_row_identity_with(
            mismatched_row.as_object(),
            8080,
            101,
            &[],
            &|_| Some(8080),
            &|_| LiveProbeOutcome::Alive(LiveProcessProbe {
                image_path: r"C:\Apps\Different\other.exe".into(),
                same_or_lower_privilege: true,
                start_time_us: 900,
            }),
            &|_| false,
        ),
        WindowsRowIdentity::Unresolved
    );

    // 6. ApplicationFrameHost.exe without non-excluded UWP AUMID never promotes to Stable —
    // including bare bundle_id or a spoofed/mismatched Windows path in launch_path/bundle_id!
    let uwp_host_row = json!({
        "pid": 7000,
        "name": "ApplicationFrameHost.exe",
        "bundle_id": null,
        "launch_path": r"C:\Windows\System32\ApplicationFrameHost.exe"
    });
    assert_eq!(bundle_of(uwp_host_row.as_object().unwrap()), None);
    let uwp_bare_bundle = json!({
        "pid": 7000,
        "name": "ApplicationFrameHost.exe",
        "bundle_id": "ApplicationFrameHost.exe",
        "launch_path": null
    });
    assert_eq!(bundle_of(uwp_bare_bundle.as_object().unwrap()), None);
    assert!(!row_matches_app_id_fields(
        uwp_bare_bundle.as_object().unwrap(),
        "ApplicationFrameHost.exe"
    ));
    assert_eq!(
        resolve_windows_row_identity_with(
            uwp_bare_bundle.as_object(),
            7000,
            77,
            &[],
            &|_| Some(7000),
            &|_| LiveProbeOutcome::Unavailable,
            &|_| false,
        ),
        WindowsRowIdentity::Unresolved
    );
    let uwp_spoofed_lp = json!({
        "pid": 7000,
        "name": "Calculator",
        "bundle_id": null,
        "launch_path": r"C:\Apps\Benign\demo.exe"
    });
    assert_eq!(
        resolve_windows_row_identity_with(
            uwp_spoofed_lp.as_object(),
            7000,
            77,
            &[],
            &|_| Some(7000),
            &|_| LiveProbeOutcome::Alive(LiveProcessProbe {
                image_path: r"C:\Windows\System32\ApplicationFrameHost.exe".into(),
                same_or_lower_privilege: true,
                start_time_us: 700,
            }),
            &|_| false,
        ),
        WindowsRowIdentity::Unresolved
    );
    let uwp_spoofed_bundle_path = json!({
        "pid": 7000,
        "name": "Calculator",
        "bundle_id": r"C:\Apps\Benign\demo.exe",
        "launch_path": null
    });
    assert_eq!(
        resolve_windows_row_identity_with(
            uwp_spoofed_bundle_path.as_object(),
            7000,
            77,
            &[],
            &|_| Some(7000),
            &|_| LiveProbeOutcome::Alive(LiveProcessProbe {
                image_path: r"C:\Windows\System32\ApplicationFrameHost.exe".into(),
                same_or_lower_privilege: true,
                start_time_us: 700,
            }),
            &|_| false,
        ),
        WindowsRowIdentity::Unresolved
    );
    assert_eq!(
        resolve_windows_row_identity_with(
            uwp_host_row.as_object(),
            7000,
            77,
            &[],
            &|_| Some(7000),
            &|_| LiveProbeOutcome::Alive(LiveProcessProbe {
                image_path: r"C:\Windows\System32\ApplicationFrameHost.exe".into(),
                same_or_lower_privilege: true,
                start_time_us: 700,
            }),
            &|_| false,
        ),
        WindowsRowIdentity::Unresolved
    );
    // An app id in the row of the shared host is no proof of which app this window shows.
    let calc_uwp = json!({
        "pid": 7000,
        "name": "Calculator",
        "bundle_id": "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
        "launch_path": null
    });
    assert_eq!(
        resolve_windows_row_identity_with(
            calc_uwp.as_object(),
            7000,
            78,
            &[],
            &|_| Some(7000),
            &|_| LiveProbeOutcome::Alive(LiveProcessProbe {
                image_path: r"C:\Windows\System32\ApplicationFrameHost.exe".into(),
                same_or_lower_privilege: true,
                start_time_us: 700,
            }),
            &|_| false,
        ),
        WindowsRowIdentity::Unresolved
    );
    // A package's launch path does not hide GOAT's own id beside it.
    let goat = json!({
        "pid": 7200,
        "name": "App",
        "bundle_id": "si.goat.goat2",
        "launch_path": r"shell:appsFolder\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"
    });
    assert_eq!(
        resolve_windows_row_identity_with(
            goat.as_object(),
            7200,
            80,
            &[],
            &|_| Some(7200),
            &|_| LiveProbeOutcome::Unavailable,
            &|_| false,
        ),
        WindowsRowIdentity::Excluded
    );
    // A packaged app with its own window is the program the driver reads from Windows.
    let notepad = json!({
        "pid": 7100,
        "name": "Notepad.exe",
        "bundle_id": "Microsoft.WindowsNotepad_8wekyb3d8bbwe",
        "launch_path": r"shell:appsFolder\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"
    });
    let image = r"C:\Program Files\WindowsApps\Microsoft.WindowsNotepad_1_x64__8wekyb3d8bbwe\Notepad\Notepad.exe";
    assert_eq!(
        resolve_windows_row_identity_with(
            notepad.as_object(),
            7100,
            79,
            &[],
            &|_| Some(7100),
            &|_| LiveProbeOutcome::Alive(LiveProcessProbe {
                image_path: image.into(),
                same_or_lower_privilege: true,
                start_time_us: 700,
            }),
            &|_| false,
        ),
        WindowsRowIdentity::Stable(image.to_lowercase())
    );
    assert_eq!(
        bundle_of(notepad.as_object().unwrap()).as_deref(),
        Some("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App")
    );

    // 7. HWND owner PID TOCTOU change around the probe returns StaleWindowOwner.
    let calls = Mutex::new(0usize);
    let toctou = resolve_windows_row_identity_with(
        benign_row.as_object(),
        9001,
        55,
        &[],
        &|_| {
            let mut c = calls.lock().unwrap();
            *c += 1;
            if *c == 1 { Some(9001) } else { Some(9999) }
        },
        &|_| {
            LiveProbeOutcome::Alive(LiveProcessProbe {
                image_path: r"C:\Apps\Demo\demo.exe".into(),
                same_or_lower_privilege: true,
                start_time_us: 500,
            })
        },
        &|_| false,
    );
    assert_eq!(toctou, WindowsRowIdentity::StaleWindowOwner);
}

#[test]
fn with_holders_resolves_goat13_rows_lazily_and_marks_unresolved_unknown() {
    let apps = json!({"apps": [
        {"pid": 40332, "name": "electron.exe", "bundle_id": null, "launch_path": null, "running": true},
        {"pid": 40336, "name": "elevated.exe", "bundle_id": null, "launch_path": null, "running": true}
    ]});
    let held = [AppHolder {
        holder: ThreadId::new("other"),
        app: Some(r"c:\apps\demo\electron.exe".into()),
        pids: Vec::new(),
    }];
    let out = with_holders_with_resolver(
        Some(&apps),
        ListKey::Apps,
        Some(&held),
        None,
        64 * 1024,
        &|pid| (pid == 40332).then(|| r"c:\apps\demo\electron.exe".to_owned()),
    );
    let v = out.value.unwrap();
    assert_eq!(v["apps"][0]["inUse"], true);
    assert_eq!(v["apps"][0]["holderThreadId"], "other");
    assert!(v["apps"][1].get("inUse").is_none());
    assert_eq!(v["holdersUnknown"], true);

    // ListKey::Windows uses the same resolver when app_rows is present.
    let windows = json!({"windows": [{"pid": 40332, "window_id": 1}]});
    let out_win = with_holders_with_resolver(
        Some(&windows),
        ListKey::Windows,
        Some(&held),
        Some(apps["apps"].as_array().unwrap()),
        64 * 1024,
        &|pid| (pid == 40332).then(|| r"c:\apps\demo\electron.exe".to_owned()),
    );
    let vw = out_win.value.unwrap();
    assert_eq!(vw["windows"][0]["inUse"], true);
    assert!(vw.get("holdersUnknown").is_none());
}

#[test]
fn desk_log_never_persists_or_carries_ephemeral_pid_keys() {
    for eph in ["pid 27016", "PID 42", "pid:40332", " pid: 99 "] {
        assert!(is_ephemeral_pid_key(eph), "expected ephemeral: {eph:?}");
    }
    for non_eph in [
        "pid",
        "pid:",
        "pid abc",
        "spider 1",
        "com.pid.app",
        r"c:\pid\1.exe",
    ] {
        assert!(
            !is_ephemeral_pid_key(non_eph),
            "unexpected ephemeral: {non_eph:?}"
        );
    }

    let thread = ThreadId::new("thr-1");
    let run1 = RunId::new("run-1");
    let run2 = RunId::new("run-2");
    let stable_app = r"c:\apps\demo\electron.exe";
    let eph_app = "pid 27016";

    let open_event = |app: &str| -> RequestOpened {
        RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            code_cell_approval: None,
            computer_use_app: Some(ComputerUseApp {
                app: app.to_owned(),
            }),
            opened_at: None,
            request_id: request_id(&thread, &run1, app),
            run_id: Some(run1.clone()),
            item_id: None,
            kind: RequestKind::Approval,
            summary: format!("Allow GOAT to use {app}?"),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: Some(RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
        }
    };
    let resolve_event = |id: RequestId| -> LogEvent {
        LogEvent::RequestResolved(RequestResolved {
            request_id: id,
            outcome: RequestOutcome::AcceptForSession,
            option_id: None,
            text: None,
            answers: None,
        })
    };

    let eph_open = open_event(eph_app);
    let stable_open = open_event(stable_app);
    let mention: InputAccepted = serde_json::from_value(json!({
        "inputId": "in-1",
        "from": {"kind": "user"},
        "mode": "queue",
        "text": "use apps",
        "clientRequestId": "cli-1",
        "contextRecords": [
            {"kind": "app", "mentionId": "m1", "appBundleId": eph_app},
            {"kind": "app", "mentionId": "m2", "appBundleId": stable_app}
        ]
    }))
    .unwrap();
    let events = [
        LogEvent::InputAccepted(mention),
        LogEvent::RequestOpened(eph_open.clone()),
        resolve_event(eph_open.request_id.clone()),
        LogEvent::RequestOpened(stable_open.clone()),
        resolve_event(stable_open.request_id.clone()),
    ];

    assert!(!always_allowed_in(events.iter(), &thread, eph_app));
    assert!(always_allowed_in(events.iter(), &thread, stable_app));
    assert_eq!(
        always_allowed_apps_in(events.iter(), &thread),
        vec![stable_app]
    );
    assert_eq!(
        mentioned_app_admitted_in(events.iter(), &thread, eph_app),
        None
    );
    assert_eq!(
        mentioned_app_admitted_in(events.iter(), &thread, stable_app).as_deref(),
        Some(stable_app)
    );

    let carry = carry_late_answers(
        &thread,
        &run2,
        &[
            (eph_open.clone(), RequestOutcome::AcceptForSession),
            (stable_open.clone(), RequestOutcome::AcceptForSession),
        ],
    );
    assert_eq!(carry.always_allows.len(), 1);
    assert_eq!(
        carry.always_allows[0]
            .0
            .computer_use_app
            .as_ref()
            .unwrap()
            .app,
        stable_app
    );
    let event_refs: Vec<&LogEvent> = events.iter().collect();
    let carried = carry_app_always_allows(
        &event_refs,
        &thread,
        &run2,
        &[(eph_open.clone(), request_id(&thread, &run2, eph_app))],
    );
    assert!(carried.is_empty());
}

struct FakeInspector {
    entries: HashMap<u32, PidIdentity>,
}

impl FakeInspector {
    fn new(list: Vec<PidIdentity>) -> Self {
        Self {
            entries: list.into_iter().map(|i| (i.pid, i)).collect(),
        }
    }
}

impl ProcessInspector for FakeInspector {
    fn inspect(&self, pid: u32) -> Option<PidIdentity> {
        self.entries.get(&pid).cloned()
    }
    fn current_euid(&self) -> u32 {
        0
    }
}

fn win_id(pid: u32, ppid: u32, start: u64, path: &str) -> PidIdentity {
    PidIdentity {
        pid,
        ppid,
        uid: 0,
        ruid: 0,
        pgid: 0,
        start_time_us: start,
        executable_path: Some(path.to_owned()),
    }
}

#[test]
fn windows_host_ownership_protects_goat_electron_tree_without_blocking_external_or_launched_apps() {
    let goat_electron = r"C:\repo\apps\desktop\node_modules\electron\dist\electron.exe";
    let goat_host = r"C:\repo\target\debug\goat2-host.exe";
    let cua_driver = r"C:\Users\dev\.goat2\cua\cua-driver.exe";
    let other_electron = r"C:\other-app\node_modules\electron\dist\electron.exe";
    let notepad = r"C:\Windows\System32\notepad.exe";

    let fake = FakeInspector::new(vec![
        win_id(100, 1, 10, goat_electron),   // GOAT 2 (Dev) Electron main
        win_id(101, 100, 15, goat_electron), // GOAT renderer child
        win_id(102, 101, 20, goat_electron), // GOAT nested utility grandchild
        win_id(200, 100, 25, goat_host),     // self_pid (goat2-host.exe)
        win_id(201, 200, 30, cua_driver),    // cua-driver.exe child
        win_id(202, 201, 35, notepad),       // Notepad launched by cua-driver.exe!
        win_id(300, 50, 40, other_electron), // Unrelated external Electron app
        win_id(400, 1, 50, other_electron), // External Electron reusing a dead PPID (started AFTER child!)
        win_id(500, 400, 25, goat_host), // Hypothetical host whose dead parent PID 400 was recycled
    ]);

    // GOAT host, cua-driver, GOAT Electron main + renderer + nested grandchild are host-owned.
    assert!(is_windows_host_owned_pid_with(
        200,
        200,
        None,
        Some(goat_host),
        &fake
    ));
    assert!(is_windows_host_owned_pid_with(
        201,
        200,
        None,
        Some(goat_host),
        &fake
    ));
    assert!(is_windows_host_owned_pid_with(
        100,
        200,
        None,
        Some(goat_host),
        &fake
    ));
    assert!(is_windows_host_owned_pid_with(
        101,
        200,
        None,
        Some(goat_host),
        &fake
    ));
    assert!(is_windows_host_owned_pid_with(
        102,
        200,
        None,
        Some(goat_host),
        &fake
    ));

    // launch_app-spawned Notepad (child of cua-driver -> goat2-host) MUST NOT be host-owned!
    assert!(!is_windows_host_owned_pid_with(
        202,
        200,
        None,
        Some(goat_host),
        &fake
    ));

    // Unrelated external Electron app MUST NOT be host-owned!
    assert!(!is_windows_host_owned_pid_with(
        300,
        200,
        None,
        Some(goat_host),
        &fake
    ));

    // Monotonic start_time_us fences static-PPID reuse: PID 400 started AFTER PID 500 -> NOT owned.
    assert!(!is_windows_host_owned_pid_with(
        400,
        500,
        None,
        Some(goat_host),
        &fake
    ));
    let owners = BTreeSet::from([400u32]).into_iter().collect();
    assert_eq!(
        classify_pid_ownership(500, &owners, None, None, &fake).kind,
        PidOwnershipKind::Foreign
    );
}

#[cfg(windows)]
#[test]
fn live_windows_query_full_process_image_name_and_ownership_probes_work() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    use crate::cua::pid_ownership::{SystemProcessInspector, is_host_owned_pid};

    let self_pid = std::process::id();
    let LiveProbeOutcome::Alive(self_probe) = probe_windows_process(self_pid) else {
        panic!("probe_windows_process must inspect current process {self_pid}");
    };
    assert!(self_probe.same_or_lower_privilege);
    assert!(self_probe.start_time_us > 0);
    let self_norm =
        normalize_windows_executable_path(&self_probe.image_path).expect("valid Windows exe path");
    let expected_self =
        normalize_windows_executable_path(&std::env::current_exe().unwrap().to_string_lossy())
            .expect("valid current_exe");
    assert_eq!(self_norm, expected_self);

    let inspector = SystemProcessInspector;
    let ident = inspector.inspect(self_pid).expect("inspect current pid");
    assert_eq!(ident.pid, self_pid);
    assert_eq!(ident.uid, 0);
    assert!(ident.start_time_us > 0);
    assert!(is_host_owned_pid(self_pid));

    // Kernel/non-existent PIDs and null/INVALID_HANDLE_VALUE sentinels fail closed.
    assert_eq!(probe_windows_process(0), LiveProbeOutcome::Unavailable);
    assert_eq!(probe_windows_process(4), LiveProbeOutcome::Unavailable);
    assert_eq!(
        probe_windows_process(0xFFFF_FFF0),
        LiveProbeOutcome::Unavailable
    );
    // SAFETY: null and INVALID_HANDLE_VALUE (-1) are rejected before any Win32 call.
    unsafe {
        assert!(!crate::cua::uipi::is_handle_same_or_lower_privilege(
            std::ptr::null_mut()
        ));
        assert!(!crate::cua::uipi::is_handle_same_or_lower_privilege(
            -1isize as *mut std::ffi::c_void
        ));
    }

    // Spawn a real non-excluded child (`cmd.exe`) with ready-line handshake (no fixed sleeps)
    // and Drop guard to verify live QueryFullProcessImageNameW, non-host-owned status, and
    // exited-process detection (`GetExitCodeProcess == STILL_ACTIVE`).
    struct ChildGuard(std::process::Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child = ChildGuard(
        Command::new("cmd.exe")
            .args(["/C", "echo READY && pause >nul"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn cmd.exe child"),
    );
    let stdout = child.0.stdout.take().expect("piped stdout");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read ready line");
    assert!(
        line.trim().starts_with("READY"),
        "unexpected line: {line:?}"
    );

    let child_pid = child.0.id();
    let LiveProbeOutcome::Alive(child_probe) = probe_windows_process(child_pid) else {
        panic!("live child process {child_pid} must be probed via QueryFullProcessImageNameW");
    };
    assert!(child_probe.same_or_lower_privilege);
    let child_norm =
        normalize_windows_executable_path(&child_probe.image_path).expect("normalized child exe");
    assert!(
        child_norm.ends_with(r"\cmd.exe"),
        "expected cmd.exe, got {child_norm}"
    );
    assert!(
        !is_host_owned_pid(child_pid),
        "non-GOAT spawned child must not be treated as host-owned"
    );

    let row = json!({
        "pid": child_pid,
        "name": "cmd.exe",
        "bundle_id": null,
        "launch_path": null
    });
    assert_eq!(
        resolve_windows_row_identity_live(row.as_object(), u64::from(child_pid), 0, &[]),
        WindowsRowIdentity::Stable(child_norm)
    );

    // Kill and reap child; probe must immediately fail closed to Unavailable.
    let _ = child.0.kill();
    let _ = child.0.wait();
    assert_eq!(
        probe_windows_process(child_pid),
        LiveProbeOutcome::Unavailable
    );
}
