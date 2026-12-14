use super::*;

#[test]
fn parses_lsappinfo_list_foreground_and_frontmost_only() {
    let sample = r#"
 1) "Control Center" ASN:0x0-0x39039:
    bundleID="com.apple.controlcenter"
    bundle path="/System/Library/CoreServices/ControlCenter.app"
    pid = 1038 type="UIElement" flavor=3
 2) "Safari" ASN:0x0-0x44044: (in front)
    bundleID="com.apple.Safari"
    bundle path="/Applications/Safari.app"
    pid = 2048 type="Foreground" flavor=3
 3) "Notes" ASN:0x0-0x55055:
    bundleID="com.apple.Notes"
    bundle path="/System/Applications/Notes.app"
    pid = 3099 type="Foreground" flavor=3
 4) "backgroundd" ASN:0x0-0x66066:
    bundleID=[ NULL ]
    bundle path="/usr/libexec/backgroundd"
    pid = 4000 type="BackgroundOnly" flavor=3
"#;
    let parsed = parse_lsappinfo_list(sample);
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].name, "Safari");
    assert_eq!(parsed[0].bundle_id.as_deref(), Some("com.apple.Safari"));
    assert_eq!(parsed[0].pid, Some(2048));
    assert!(parsed[0].frontmost);
    assert_eq!(parsed[1].name, "Notes");
    assert!(!parsed[1].frontmost);
}

#[test]
fn parses_mdls_plist_with_localized_aliases_and_spotlight_ranking() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<array>
	<dict>
		<key>kMDItemCFBundleIdentifier</key>
		<string>com.apple.Notes</string>
		<key>kMDItemDisplayName</key>
		<string>메모</string>
		<key>kMDItemFSName</key>
		<string>Notes.app</string>
		<key>kMDItemLastUsedDate_Ranking</key>
		<date>2026-12-01T14:00:00Z</date>
		<key>kMDItemUseCount</key>
		<integer>25</integer>
	</dict>
	<dict>
		<key>kMDItemCFBundleIdentifier</key>
		<string>com.example.Amp</string>
		<key>kMDItemDisplayName</key>
		<string>Q&amp;A Studio</string>
		<key>kMDItemFSName</key>
		<string>QAStudio.app</string>
	</dict>
</array>
</plist>"#;
    let paths = vec![
        PathBuf::from("/System/Applications/Notes.app"),
        PathBuf::from("/Applications/QAStudio.app"),
    ];
    let parsed = parse_mdls_plist(xml, &paths);
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].name, "메모");
    assert_eq!(parsed[0].bundle_id.as_deref(), Some("com.apple.Notes"));
    assert_eq!(parsed[0].aliases, vec!["메모", "Notes", "com.apple.Notes"]);
    assert_eq!(
        parsed[0].last_used_at.as_deref(),
        Some("2026-12-01T14:00:00Z")
    );
    assert_eq!(parsed[0].use_count, Some(25));
    assert_eq!(parsed[1].name, "Q&A Studio");
    assert_eq!(
        parsed[1].aliases,
        vec!["Q&A Studio", "QAStudio", "com.example.Amp"]
    );
}

#[test]
fn scans_application_bundles_fallback_and_skips_ui_elements() {
    let tmp = tempfile::tempdir().unwrap();
    let apps_dir = tmp.path().join("Applications");
    let notes_plist = apps_dir.join("Notes.app/Contents");
    fs::create_dir_all(&notes_plist).unwrap();
    fs::write(
        notes_plist.join("Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.apple.Notes</string>
  <key>CFBundleDisplayName</key><string>메모</string>
  <key>CFBundleName</key><string>Notes</string>
</dict></plist>"#,
    )
    .unwrap();

    let helper_plist = apps_dir.join("MenuHelper.app/Contents");
    fs::create_dir_all(&helper_plist).unwrap();
    fs::write(
        helper_plist.join("Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.example.helper</string>
  <key>LSUIElement</key><true/>
</dict></plist>"#,
    )
    .unwrap();

    #[cfg(unix)]
    {
        let external = tmp.path().join("Outside.app/Contents");
        fs::create_dir_all(&external).unwrap();
        fs::write(
            external.join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>com.example.outside</string>
  <key>CFBundleDisplayName</key><string>Outside</string>
</dict></plist>"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(tmp.path().join("Outside.app"), apps_dir.join("Linked.app"))
            .unwrap();
    }

    let scanned = scan_applications_dirs(&[apps_dir]);
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].name, "메모");
    assert_eq!(scanned[0].bundle_id.as_deref(), Some("com.apple.Notes"));
    assert!(scanned[0].aliases.contains(&"Notes".to_owned()));
    assert!(scanned[0].aliases.contains(&"com.apple.Notes".to_owned()));
}

#[test]
fn merge_excludes_goat_cuaservice_and_secrets_gates_windows_and_ranks_correctly() {
    let running = vec![
        RunningAppInfo {
            name: "GOAT 2 (Dev)".into(),
            bundle_id: Some("si.goat.goat2.dev".into()),
            path: Some("/Applications/GOAT 2 (Dev).app".into()),
            pid: Some(10),
            frontmost: false,
        },
        RunningAppInfo {
            name: "CUAService".into(),
            bundle_id: Some("si.goat.goat2.dev.computer-use".into()),
            path: Some("/Applications/GOAT Computer Use.app".into()),
            pid: Some(11),
            frontmost: false,
        },
        RunningAppInfo {
            name: "1Password".into(),
            bundle_id: Some("com.1password.1password".into()),
            path: Some("/Applications/1Password.app".into()),
            pid: Some(12),
            frontmost: false,
        },
        RunningAppInfo {
            name: "Notes".into(),
            bundle_id: Some("com.apple.Notes".into()),
            path: Some("/System/Applications/Notes.app".into()),
            pid: Some(20),
            frontmost: false,
        },
        RunningAppInfo {
            name: "Safari".into(),
            bundle_id: Some("com.apple.Safari".into()),
            path: Some("/Applications/Safari.app".into()),
            pid: Some(30),
            frontmost: true,
        },
    ];
    let installed = vec![
        InstalledAppInfo {
            name: "메모".into(),
            bundle_id: Some("com.apple.Notes".into()),
            path: "/System/Applications/Notes.app".into(),
            aliases: vec!["메모".into(), "Notes".into(), "com.apple.Notes".into()],
            last_used_at: Some("2026-12-01T10:00:00Z".into()),
            use_count: Some(12),
        },
        InstalledAppInfo {
            name: "Slack".into(),
            bundle_id: Some("com.tinyspeck.slackmacgap".into()),
            path: "/Applications/Slack.app".into(),
            aliases: vec!["Slack".into()],
            last_used_at: Some("2026-12-01T12:00:00Z".into()),
            use_count: Some(50),
        },
        InstalledAppInfo {
            name: "Calculator".into(),
            bundle_id: Some("com.apple.calculator".into()),
            path: "/System/Applications/Calculator.app".into(),
            aliases: vec!["Calculator".into()],
            last_used_at: Some("2026-11-01T08:00:00Z".into()),
            use_count: Some(2),
        },
    ];
    let mut windows = HashMap::new();
    windows.insert(
        30,
        vec![DesktopAppWindow {
            window_id: 1001,
            title: "GOAT Docs".into(),
        }],
    );

    // When window_titles_available is false (no Screen Recording grant), windows MUST be empty.
    let without_titles = merge_desktop_apps(
        &running,
        &installed,
        &windows,
        false,
        &["COM.APPLE.NOTES".into()],
    );
    assert_eq!(
        without_titles
            .iter()
            .map(|a| a.id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "com.apple.Safari",
            "com.apple.Notes",
            "com.tinyspeck.slackmacgap",
            "com.apple.calculator",
        ]
    );
    assert!(without_titles[0].frontmost);
    assert!(without_titles[0].windows.is_empty());
    assert!(without_titles[1].running && without_titles[1].installed);
    assert!(without_titles[1].always_allowed);
    assert_eq!(without_titles[1].name, "메모");
    assert!(without_titles[1].aliases.contains(&"Notes".to_owned()));

    // When window_titles_available is true, Safari includes its visible window title.
    let with_titles = merge_desktop_apps(&running, &installed, &windows, true, &[]);
    assert_eq!(with_titles[0].windows.len(), 1);
    assert_eq!(with_titles[0].windows[0].title, "GOAT Docs");
}

#[test]
fn unavailable_reason_covers_all_degraded_states() {
    assert_eq!(
        resolve_unavailable_reason(&ComputerUsePlatform::Macos, true, true, true, true),
        Some(DesktopAppsUnavailableReason::ComputerUseDisabled)
    );
    assert_eq!(
        resolve_unavailable_reason(&ComputerUsePlatform::Linux, false, false, false, false),
        Some(DesktopAppsUnavailableReason::HelperUnavailable)
    );
    // Windows and Linux have no grant the listing could read without prompting: with the
    // engine present the listing is available whatever the macOS-only grant flags say.
    assert_eq!(
        resolve_unavailable_reason(&ComputerUsePlatform::Linux, false, true, true, true),
        None
    );
    assert_eq!(
        resolve_unavailable_reason(&ComputerUsePlatform::Linux, false, true, false, false),
        None
    );
    assert_eq!(
        resolve_unavailable_reason(&ComputerUsePlatform::Windows, false, false, false, false),
        Some(DesktopAppsUnavailableReason::HelperUnavailable)
    );
    assert_eq!(
        resolve_unavailable_reason(&ComputerUsePlatform::Windows, false, true, true, true),
        None
    );
    assert_eq!(
        resolve_unavailable_reason(&ComputerUsePlatform::Windows, false, true, false, false),
        None
    );
    assert_eq!(
        resolve_unavailable_reason(&ComputerUsePlatform::Windows, true, true, true, true),
        Some(DesktopAppsUnavailableReason::ComputerUseDisabled)
    );
    assert_eq!(
        resolve_unavailable_reason(&ComputerUsePlatform::Macos, false, false, true, true),
        Some(DesktopAppsUnavailableReason::HelperUnavailable)
    );
    assert_eq!(
        resolve_unavailable_reason(&ComputerUsePlatform::Macos, false, true, false, true),
        Some(DesktopAppsUnavailableReason::PermissionsNeeded)
    );
    assert_eq!(
        resolve_unavailable_reason(&ComputerUsePlatform::Macos, false, true, true, false),
        Some(DesktopAppsUnavailableReason::PermissionsNeeded)
    );
    assert_eq!(
        resolve_unavailable_reason(&ComputerUsePlatform::Macos, false, true, true, true),
        None
    );
}

struct FakeProvider(DesktopAppsSnapshot);
impl DesktopAppsProvider for FakeProvider {
    fn snapshot(&self, _home_dir: Option<&Path>) -> DesktopAppsSnapshot {
        self.0.clone()
    }
}

/// Reads this machine's live desktop (run on purpose on a Windows or Linux desktop:
/// `cargo test -p goat2-host-cua --lib live_desktop_apps -- --ignored --nocapture`).
#[cfg(any(windows, target_os = "linux"))]
#[test]
#[ignore = "reads the live desktop"]
fn live_desktop_apps_listing_on_windows_and_linux() {
    assert!(serves());
    let ctx = ListDesktopAppsContext {
        thread_id: None,
        always_allowed_apps: &[],
        computer_use_enabled: true,
        computer_use_disabled_by_setting: false,
        has_app_engine: true,
        home_dir: None,
    };
    let started = Instant::now();
    let listing = list_desktop_apps(&ctx, None);
    let elapsed = started.elapsed();
    assert_eq!(listing.unavailable_reason, None);
    let running = listing.apps.iter().filter(|a| a.running).count();
    let windows: usize = listing.apps.iter().map(|a| a.windows.len()).sum();
    println!(
        "platform={:?} apps={} running={} windows={} titles={} elapsed={elapsed:?}",
        listing.platform,
        listing.apps.len(),
        running,
        windows,
        listing.window_titles_available
    );
    for app in listing.apps.iter().take(8) {
        println!(
            "  {} | id={} running={} frontmost={} installed={} windows={}",
            app.name,
            app.id,
            app.running,
            app.frontmost,
            app.installed,
            app.windows.len()
        );
    }
    assert!(!listing.apps.is_empty(), "no apps found on this desktop");
}

#[test]
fn find_app_bundle_path_and_enrich_desktop_app_icons_work_zero_tcc() {
    let dir = tempfile::tempdir().unwrap();
    let apps_root = dir.path().join("Applications");
    let cache_dir = dir.path().join("cache").join("native-app-icons");
    let notes_app = apps_root.join("Notes.app");
    let res = notes_app.join("Contents").join("Resources");
    fs::create_dir_all(&res).unwrap();
    fs::write(
        notes_app.join("Contents").join("Info.plist"),
        br#"<plist><dict><key>CFBundleIconFile</key><string>AppIcon</string></dict></plist>"#,
    )
    .unwrap();
    let png64 = crate::assets::app_icons::tests::make_test_png(64, 64);
    let icns = crate::assets::app_icons::tests::make_test_icns(&[(b"icp6", &png64)]);
    fs::write(res.join("AppIcon.icns"), &icns).unwrap();
    let notes_path = notes_app.to_string_lossy().into_owned();

    let provider = FakeProvider(DesktopAppsSnapshot {
        accessibility_granted: false,
        screen_recording_granted: false,
        running: Vec::new(),
        installed: vec![InstalledAppInfo {
            name: "메모".to_string(),
            bundle_id: Some("com.apple.Notes".to_string()),
            path: notes_path.clone(),
            aliases: vec!["메모".to_string(), "Notes".to_string()],
            last_used_at: None,
            use_count: None,
        }],
        windows_by_pid: HashMap::new(),
    });

    assert_eq!(
        find_app_bundle_path(
            &NativeAppIconRef::BundleId {
                bundle_id: "com.apple.notes".to_string(),
            },
            None,
            Some(&provider),
        ),
        Some(notes_path.clone())
    );
    assert_eq!(
        find_app_bundle_path(
            &NativeAppIconRef::AppId {
                app_id: "com.apple.Notes".to_string(),
            },
            None,
            Some(&provider),
        ),
        Some(notes_path.clone())
    );
    assert_eq!(
        find_app_bundle_path(
            &NativeAppIconRef::DisplayName {
                display_name: "Notes".to_string(),
            },
            None,
            Some(&provider),
        ),
        Some(notes_path.clone())
    );

    let ctx = ListDesktopAppsContext {
        thread_id: None,
        always_allowed_apps: &[],
        computer_use_enabled: true,
        computer_use_disabled_by_setting: false,
        has_app_engine: true,
        home_dir: None,
    };
    let mut listing = list_desktop_apps(&ctx, Some(&provider));
    assert_eq!(listing.apps.len(), 1);
    assert!(listing.apps[0].icon_url.is_none());

    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let store = std::sync::Arc::new(store);
    let resolver = crate::assets::app_icons::NativeAppIconResolver::with_config(
        cache_dir,
        vec![apps_root],
        64,
        1024 * 1024,
    );
    let assets = crate::assets::AssetService::new(
        dir.path().join("threads"),
        store,
        Some(dir.path().to_path_buf()),
    )
    .with_app_icons(resolver);

    enrich_desktop_app_icons(&mut listing.apps, &assets);
    let icon_url = listing.apps[0]
        .icon_url
        .as_deref()
        .expect("icon_url attached");
    assert!(icon_url.starts_with("/api/assets/"));
    assert!(icon_url.ends_with("/native-app-icon.png"));
}

#[cfg(target_os = "macos")]
#[test]
fn packaged_nightly_picker_uses_helper_grants_and_its_actual_windows() {
    let ctx = ListDesktopAppsContext {
        thread_id: None,
        always_allowed_apps: &[],
        computer_use_enabled: true,
        computer_use_disabled_by_setting: false,
        has_app_engine: true,
        home_dir: None,
    };
    for (screen, ax) in [(true, true), (false, true), (true, false)] {
        let mut snapshot = DesktopAppsSnapshot {
            running: vec![RunningAppInfo {
                name: "Notes".into(),
                bundle_id: Some("com.apple.Notes".into()),
                path: None,
                pid: Some(42),
                frontmost: true,
            }],
            ..Default::default()
        };
        let reply = serde_json::json!({
            "accessibility": ax, "screenRecording": screen,
            "windows": [
                {"pid":42,"windowId":75,"title":"  Shopping  "},
                {"pid":42,"windowId":75,"title":"duplicate"},
                {"pid":90,"windowId":81,"title":"other process"}
            ]
        });
        helper_windows::PackagedProvider::from_reply(reply).apply(&mut snapshot);
        let listing = list_desktop_apps(&ctx, Some(&FakeProvider(snapshot)));
        assert_eq!(listing.window_titles_available, screen);
        assert_eq!(
            listing.unavailable_reason,
            (!(screen && ax)).then_some(DesktopAppsUnavailableReason::PermissionsNeeded)
        );
        let windows = &listing.apps[0].windows;
        assert_eq!(windows.len(), usize::from(screen));
        if screen {
            assert_eq!(windows[0].window_id, 75);
            assert_eq!(windows[0].title, "Shopping");
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn packaged_picker_drops_stale_titles_on_denied_or_invalid_reply() {
    for reply in [
        serde_json::Value::Null,
        serde_json::json!({"screenRecording": true, "accessibility": true}),
        serde_json::json!({"screenRecording": "yes", "accessibility": true, "windows":[]}),
        serde_json::json!({"screenRecording": false, "accessibility": true,
            "windows":[{"pid":42, "windowId":4,"title":"stale"}]}),
    ] {
        let mut snapshot = DesktopAppsSnapshot {
            screen_recording_granted: true,
            windows_by_pid: HashMap::from([(
                42,
                vec![DesktopAppWindow {
                    title: "old".into(),
                    window_id: 4,
                }],
            )]),
            ..Default::default()
        };
        helper_windows::PackagedProvider::from_reply(reply).apply(&mut snapshot);
        assert!(!snapshot.screen_recording_granted);
        assert!(snapshot.windows_by_pid.is_empty());
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn packaged_nightly_picker_requests_only_windows_on_a_verified_service_pipe() {
    use crate::cua::{
        driver::HelperApp,
        helper::{HelperSource, desktop_windows},
    };
    let dir = tempfile::tempdir().unwrap();
    let app = HelperApp {
        app: dir.path().join("GOAT 2 Computer Use (Nightly).app"),
        executable: dir.path().join("picker-service"),
        bundle_id: "si.goat.goat2.nightly.computer-use".into(),
        source: HelperSource::Bundled,
    };
    crate::cua::test_script::write_fake_executable(
        &app.executable,
        r#"#!/usr/bin/env python3
import os, sys, json
print(json.dumps({"type":"hello", "protocol":1, "pid":os.getpid(),
    "bundleId":"si.goat.goat2.nightly.computer-use",
    "features":["sessions","overlayAck","desktopWindows"]}),flush=True)
req = json.loads(sys.stdin.readline())
assert req["method"] == "desktopWindows" and req["params"] == {}
print(json.dumps({"id":req["id"],"result":{"accessibility":True, "screenRecording":True,
    "windows":[{"pid":42,"windowId":7,"title":"Project"}]}}),flush=True)
"#,
    );
    let mut snapshot = DesktopAppsSnapshot::default();
    helper_windows::PackagedProvider::from_reply(desktop_windows(&app).await.unwrap())
        .apply(&mut snapshot);
    assert!(snapshot.accessibility_granted && snapshot.screen_recording_granted);
    assert_eq!(snapshot.windows_by_pid[&42][0].title, "Project");
    let other = HelperApp {
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        ..app
    };
    assert!(desktop_windows(&other).await.is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn disabled_mac_picker_never_exposes_granted_titles() {
    let provider = helper_windows::PackagedProvider::from_reply(serde_json::Value::Null);
    assert!(!provider.helper_available());
    let mut host = DesktopAppsSnapshot {
        screen_recording_granted: true,
        accessibility_granted: true,
        ..Default::default()
    };
    let granted = FakeProvider(host.clone());
    provider.apply(&mut host);
    assert!(!host.screen_recording_granted);
    struct FailedHelper(DesktopAppsSnapshot);
    impl DesktopAppsProvider for FailedHelper {
        fn snapshot(&self, _: Option<&Path>) -> DesktopAppsSnapshot {
            self.0.clone()
        }

        fn helper_available(&self) -> bool {
            false
        }
    }
    let unavailable = FailedHelper(host);
    for (disabled, engine, source, reason) in [
        (
            true,
            true,
            &granted as &dyn DesktopAppsProvider,
            DesktopAppsUnavailableReason::ComputerUseDisabled,
        ),
        (
            false,
            false,
            &unavailable,
            DesktopAppsUnavailableReason::HelperUnavailable,
        ),
        (
            false,
            true,
            &unavailable,
            DesktopAppsUnavailableReason::HelperUnavailable,
        ),
    ] {
        let ctx = ListDesktopAppsContext {
            thread_id: None,
            always_allowed_apps: &[],
            computer_use_enabled: engine && !disabled,
            computer_use_disabled_by_setting: disabled,
            has_app_engine: engine,
            home_dir: None,
        };
        let listing = list_desktop_apps(&ctx, Some(source));
        assert_eq!(listing.unavailable_reason, Some(reason));
        assert!(!listing.window_titles_available);
    }
}
