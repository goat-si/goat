#[cfg(windows)]
#[tokio::test]
async fn windows_stdio_driver_stays_suspended_until_goat_owns_it() {
    use super::{
        stdio_start::{windows_stdio_builder, windows_stdio_command},
        win_process::WinChildLifecycle,
    };

    let mut command = windows_stdio_command("cmd.exe");
    command.args(["/D", "/C", "set /P GOAT_TEST_INPUT="]);
    command.env_clear();
    let (transport, _stderr) = windows_stdio_builder(command)
        .spawn()
        .expect("spawn driver");
    let pid = transport.id().expect("driver pid");
    let lifecycle = WinChildLifecycle::attach_pid(pid, Default::default(), None)
        .expect("attach driver to GOAT's job");
    lifecycle
        .resume_suspended(pid)
        .expect("driver was suspended until GOAT attached it");
}

#[test]
fn call_timeout_default_is_sixty_seconds() {
    assert_eq!(super::CALL_TIMEOUT, std::time::Duration::from_secs(60));
}

/// The overlay socketpair is made under the spawn lock: while another thread holds it, the pair
/// is not made, and it is made once the lock is released.
#[cfg(unix)]
#[test]
fn overlay_channel_pair_waits_for_the_descriptor_lock() {
    use std::sync::mpsc;
    use std::time::Duration;

    let (held_tx, held_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        goat2_engine_api::spawn_guard::create_locked(|| {
            held_tx.send(()).expect("signal held");
            release_rx
                .recv_timeout(Duration::from_secs(30))
                .expect("the test releases the lock");
        })
    });
    held_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the holder took the lock");
    let (attempt_tx, attempt_rx) = mpsc::channel::<()>();
    let (made_tx, made_rx) = mpsc::channel::<()>();
    let maker = std::thread::spawn(move || {
        attempt_tx.send(()).expect("signal attempt");
        let pair = super::overlay_channel_pair();
        let _ = made_tx.send(());
        pair
    });
    attempt_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("inconclusive: the maker never started");
    let made_while_held = made_rx.recv_timeout(Duration::from_millis(500)).is_ok();
    release_tx.send(()).expect("release the holder");
    holder.join().expect("holder thread");
    let pair = maker.join().expect("maker thread");
    assert!(
        !made_while_held,
        "the overlay socketpair was made while another thread held the descriptor lock"
    );
    pair.expect("overlay socketpair after the release");
}

#[test]
fn a_bundled_driver_wins_over_the_environment() {
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("goat2-host");
    let bundled = dir.path().join(BUNDLED_DRIVER);
    let named = Some(std::ffi::OsString::from("/elsewhere/cua-driver"));
    // Nothing beside a host outside an app: the environment names it (cargo runs, live tests).
    assert_eq!(
        choose_executable(Some(&host), named.clone()),
        Some(PathBuf::from("/elsewhere/cua-driver"))
    );
    std::fs::write(&bundled, b"").unwrap();
    // A driver beside the host: that copy, whatever the inherited environment says.
    assert_eq!(
        choose_executable(Some(&host), named.clone()),
        Some(bundled.clone())
    );
    // A directory of that name is not a driver; an empty variable names nothing; an unknown
    // host path gets no driver.
    let other = dir.path().join("other");
    std::fs::create_dir_all(other.join(BUNDLED_DRIVER)).unwrap();
    assert_eq!(
        choose_executable(
            Some(&other.join("goat2-host")),
            Some(std::ffi::OsString::new())
        ),
        None
    );
    assert_eq!(choose_executable(None, named.clone()), None);
    // A host inside an app bundle whose driver is missing (or a directory): none, never the
    // environment's.
    let app_bin = dir.path().join("GOAT 2 (Dev).app/Contents/Resources/bin");
    std::fs::create_dir_all(&app_bin).unwrap();
    assert_eq!(
        choose_executable(Some(&app_bin.join("goat2-host")), named.clone()),
        None
    );
    std::fs::create_dir(app_bin.join(BUNDLED_DRIVER)).unwrap();
    assert_eq!(
        choose_executable(Some(&app_bin.join("goat2-host")), named),
        None
    );
}
use serde_json::json;

use super::*;

#[test]
fn image_sizes_come_from_png_and_jpeg_headers() {
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&800u32.to_be_bytes());
    png.extend_from_slice(&600u32.to_be_bytes());
    assert_eq!(image_size(&png), Some((800, 600)));
    assert_eq!(image_size(&png[..20]), None);
    // SOI, an APP0 segment of 16 bytes, then SOF0 with height 300 and width 400.
    let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
    jpeg.extend_from_slice(&[0; 14]);
    jpeg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01, 0x2C, 0x01, 0x90]);
    assert_eq!(image_size(&jpeg), Some((400, 300)));
    // A DHT segment (C4) is not a frame header.
    let dht = [
        0xFF, 0xD8, 0xFF, 0xC4, 0x00, 0x02, 0xFF, 0xC2, 0x00, 0x11, 0x08, 0x00, 0x02, 0x00, 0x03,
    ];
    assert_eq!(image_size(&dht), Some((3, 2)));
    assert_eq!(image_size(b"GIF89a"), None);
}

/// G36 (lane G check 3): a packaged host without its helper has no computer use: not the
/// driver beside it, not an inherited GOAT2_CUA_DRIVER or GOAT2_CUA_HELPER.
#[test]
fn a_packaged_host_without_its_helper_runs_no_driver() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("G.app/Contents/Resources/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join(BUNDLED_DRIVER), "").unwrap();
    let host = bin.join("goat2-host");
    assert!(
        DriverLaunch::plan(
            Some(&host),
            Some("/elsewhere/H.app".into()),
            Some("/elsewhere/cua-driver".into()),
            dir.path().join("cua"),
        )
        .is_none()
    );
    // An unpackaged host still runs the driver beside it.
    let plain = dir.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::write(plain.join(BUNDLED_DRIVER), "").unwrap();
    let launch = DriverLaunch::plan(
        Some(&plain.join("goat2-host")),
        None,
        None,
        dir.path().join("cua"),
    )
    .expect("the driver beside an unpackaged host");
    assert_eq!(launch.executable, plain.join(BUNDLED_DRIVER));
    assert!(launch.helper.is_none());
}

/// Lane G P2: the group is killed only while its leader is still this host's unreaped
/// child; after it was reaped, dropping the handle signals nothing.
#[cfg(unix)]
#[test]
fn a_process_group_is_killed_only_while_its_leader_is_ours() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("30")
        .process_group(0)
        .spawn()
        .unwrap();
    let group = ProcessGroup(child.id());
    assert!(group.leader_unreaped());
    drop(group);
    let status = child.wait().unwrap();
    assert_eq!(status.signal(), Some(libc::SIGKILL));
    // Reaped now: the id is no longer ours to signal.
    let after = ProcessGroup(child.id());
    assert!(!after.leader_unreaped());
    drop(after);
    assert!(!ProcessGroup(1).leader_unreaped());
}

#[test]
fn a_helper_hello_names_its_pid_and_bundle() {
    assert_eq!(
        HelperHello::parse(
            r#"{"type":"hello","protocol":1,"pid":4242,"bundleId":"si.goat.goat2.dev.computer-use"}"#
        ),
        Some(HelperHello {
            pid: 4242,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            features: Vec::new(),
            accessibility: None,
            screen_recording: None,
            input_monitoring: None,
        })
    );
    assert_eq!(
        HelperHello::parse(
            r#"{"type":"hello","protocol":1,"pid":7,"bundleId":"b","features":["watch","sessions","overlayAck"]}"#
        )
        .map(|h| h.features),
        Some(vec!["watch".into(), "sessions".into(), "overlayAck".into()])
    );
    for line in [
        r#"{"type":"refused","reason":"untrusted_parent"}"#,
        r#"{"type":"hello","pid":-1,"bundleId":"x"}"#,
        r#"{"type":"hello","bundleId":"x"}"#,
        "GOAT 2 Computer Use: Start the helper through its launcher.",
        "",
    ] {
        assert_eq!(HelperHello::parse(line), None, "{line}");
    }
}

#[test]
fn a_helper_hello_keeps_its_input_monitoring_preflight() {
    let hello = |extra: &str| {
        HelperHello::parse(&format!(
            r#"{{"type":"hello","protocol":1,"pid":7,"bundleId":"b","features":["watch","sessions","overlayAck"]{extra}}}"#
        ))
        .expect("a valid hello")
    };
    assert_eq!(
        hello(r#","inputMonitoring":true"#).input_monitoring,
        Some(true)
    );
    assert_eq!(
        hello(r#","inputMonitoring":false"#).input_monitoring,
        Some(false)
    );
    // An older helper says nothing, and a value that is not a boolean says nothing either.
    assert_eq!(hello("").input_monitoring, None);
    assert_eq!(hello(r#","inputMonitoring":"yes""#).input_monitoring, None);
    assert_eq!(
        hello(r#","accessibility":true,"screenRecording":true"#).accessibility,
        Some(true)
    );
    assert_eq!(
        hello(r#","accessibility":true,"screenRecording":true"#).screen_recording,
        Some(true)
    );
    assert_eq!(
        hello(r#","accessibility":false,"screenRecording":false"#).screen_recording,
        Some(false)
    );
    assert_eq!(hello("").accessibility, None);
    assert_eq!(hello("").screen_recording, None);
    assert_eq!(hello(r#","screenRecording":"yes""#).screen_recording, None);
}

#[test]
fn the_helper_is_looked_for_only_in_the_hosts_own_bundle() {
    assert_eq!(
        enclosing_bundle(Path::new(
            "/Applications/GOAT 2 (Dev).app/Contents/Resources/bin/goat2-host"
        )),
        Some(PathBuf::from("/Applications/GOAT 2 (Dev).app"))
    );
    assert_eq!(enclosing_bundle(Path::new("/opt/goat2/goat2-host")), None);
    assert_eq!(enclosing_bundle(Path::new("/x/Not.app/goat2-host")), None);
    // A packaged host never takes a helper an inherited environment names.
    let dir = tempfile::tempdir().unwrap();
    let host = dir.path().join("G.app/Contents/Resources/bin/goat2-host");
    std::fs::create_dir_all(host.parent().unwrap()).unwrap();
    assert_eq!(
        find_helper(Some(&host), Some("/elsewhere/H.app".into())),
        None
    );
    // An unpackaged host with a path that is no signed GOAT 2 helper gets none.
    assert_eq!(
        find_helper(Some(Path::new("/opt/goat2-host")), Some(dir.path().into())),
        None
    );
}

/// G36 live: the real helper (GOAT2_CUA_HELPER, scripts/build-computer-use-helper.sh) runs
/// the pinned driver as its child, says who it is, and the driver reports the helper service
/// as its responsible process, so its grants are the helper's.
#[tokio::test]
#[ignore = "real macOS: needs GOAT2_CUA_HELPER (a built GOAT 2 Computer Use .app)"]
async fn the_helper_runs_the_driver_under_its_own_responsibility() {
    let state = tempfile::tempdir().unwrap();
    let launch = DriverLaunch::from_helper_env(state.path().join("cua"))
        .expect("GOAT2_CUA_HELPER names a signed GOAT 2 helper");
    let text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
    let driver = CuaDriver::start(&launch, &text)
        .await
        .expect("helper starts");
    assert_eq!(driver.version(), pin::DRIVER_VERSION);
    let hello = driver.helper().cloned().expect("hello");
    assert_eq!(hello.bundle_id, launch.helper.as_ref().unwrap().bundle_id);
    let reply = driver
        .call_raw("check_permissions", serde_json::json!({}))
        .await
        .expect("check_permissions");
    let source = reply
        .structured
        .as_ref()
        .and_then(|v| v.get("source"))
        .cloned();
    eprintln!("hello: {hello:?}; source: {source:?}");
    let source = source.expect("source");
    assert_eq!(
        source["responsible_pid"].as_u64(),
        Some(u64::from(hello.pid))
    );
    assert_ne!(source["pid"].as_u64(), Some(u64::from(hello.pid)));
    // Prove the real compiled macOS helper attached its overlay/safety socket via
    // `--overlay-fd` (no pre_exec) and acknowledges a hide command before clean shutdown.
    assert_eq!(
        driver
            .send_overlay_and_wait(serde_json::json!({"op": "hide"}), Duration::from_secs(2))
            .await,
        OverlayHideOutcome::Confirmed
    );
    driver.shutdown().await;
}

fn launch() -> DriverLaunch {
    DriverLaunch {
        executable: "/opt/cua-driver".into(),
        state_dir: "/data/cua".into(),
        helper: None,
    }
}

#[test]
fn the_driver_gets_no_goat_secrets_and_cannot_be_switched_to_unrestricted() {
    let host = [
        ("PATH", "/usr/bin"),
        ("HOME", "/Users/me"),
        ("GOAT2_MCP_TOKEN", "secret"),
        ("OPENAI_API_KEY", "sk-x"),
        ("CUA_DRIVER_PERMISSION_MODE", "unrestricted"),
        ("CUA_DRIVER_DANGEROUSLY_BYPASS_APPROVALS", "1"),
        ("CUA_DRIVER_POLICY_FILE", "/tmp/p"),
        ("DYLD_INSERT_LIBRARIES", "/tmp/x.dylib"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()));
    let env = launch().environment(host);
    let get = |name: &str| {
        let values: Vec<&str> = env
            .iter()
            .filter(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
            .collect();
        assert!(values.len() <= 1, "{name} set twice");
        values.first().copied()
    };
    assert_eq!(get("PATH"), Some("/usr/bin"));
    assert_eq!(get("HOME"), Some("/Users/me"));
    for gone in [
        "GOAT2_MCP_TOKEN",
        "OPENAI_API_KEY",
        "CUA_DRIVER_DANGEROUSLY_BYPASS_APPROVALS",
        "CUA_DRIVER_POLICY_FILE",
        "DYLD_INSERT_LIBRARIES",
    ] {
        assert_eq!(get(gone), None, "{gone} must not reach the driver");
    }
    assert_eq!(get("CUA_DRIVER_PERMISSION_MODE"), Some("standard"));
    assert_eq!(get("CUA_DRIVER_DISABLE_UNRESTRICTED"), Some("1"));
    assert_eq!(get("CUA_DRIVER_RS_TELEMETRY_ENABLED"), Some("false"));
    assert_eq!(get("CUA_DRIVER_RS_UPDATE_CHECK"), Some("false"));
    // The manifest path is joined with the platform separator (a backslash on Windows).
    let manifest = std::path::Path::new("/data/cua").join(MANIFEST_FILE);
    assert_eq!(
        get("CUA_DRIVER_CAPABILITY_MANIFEST_FILE"),
        manifest.to_str()
    );
    assert_eq!(get("CUA_DRIVER_CAPABILITY_MANIFEST_APPROVED"), Some("1"));
    let driver_home = std::path::Path::new("/data/cua").join("home");
    assert_eq!(get("CUA_DRIVER_RS_HOME"), driver_home.to_str());
}

#[test]
fn both_refusal_shapes_carry_their_code_and_message() {
    // Window-target paths: {"code", "effect": "refused", "message"}.
    let flat = reply_from_parts(
        "click",
        json!([{"type": "text", "text": "refused"}]),
        Some(json!({"code": "os_security_prompt", "effect": "refused", "message": "SecurityAgent is showing"})),
        true,
    )
    .unwrap_err();
    let CuaError::Tool { code, message, .. } = flat else {
        panic!("{flat:?}")
    };
    assert_eq!(code.as_deref(), Some("os_security_prompt"));
    assert_eq!(message, "SecurityAgent is showing");
    // Element-token and daemon paths: {"status": "refused", "refusal": {code, message}}.
    let nested = reply_from_parts(
        "click",
        json!([]),
        Some(json!({"status": "refused", "refusal": {"code": "stale_token", "message": "snapshot changed"}})),
        true,
    )
    .unwrap_err();
    let CuaError::Tool { code, message, .. } = nested else {
        panic!("{nested:?}")
    };
    assert_eq!(code.as_deref(), Some("stale_token"));
    assert_eq!(message, "snapshot changed");
    // No structure: the text is the message.
    let bare = reply_from_parts(
        "click",
        json!([{"type": "text", "text": "boom"}]),
        None,
        true,
    )
    .unwrap_err();
    let CuaError::Tool { code, message, .. } = bare else {
        panic!("{bare:?}")
    };
    assert_eq!((code, message.as_str()), (None, "boom"));
}

#[test]
fn a_success_without_the_contract_shape_is_a_protocol_error() {
    let reply =
        reply_from_parts("list_apps", json!([]), Some(json!({"apps": "nope"})), false).unwrap();
    let error = reply
        .typed::<cua_driver_contract::ListAppsOutput>()
        .unwrap_err();
    assert!(matches!(error, CuaError::Protocol { .. }), "{error:?}");
    let missing = reply_from_parts("list_apps", json!([]), None, false).unwrap();
    assert!(matches!(
        missing.typed::<cua_driver_contract::ListAppsOutput>(),
        Err(CuaError::Protocol { .. })
    ));
}

#[test]
fn images_reach_the_caller_with_their_data() {
    let reply = reply_from_parts(
        "get_window_state",
        json!([
            {"type": "text", "text": "window"},
            {"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="},
            {"type": "image", "mimeType": "image/jpeg", "data": "/9j/4AAQ"}
        ]),
        Some(json!({"pid": 1, "window_id": 2})),
        false,
    )
    .unwrap();
    assert_eq!(
        reply.images,
        [
            ToolImage {
                mime_type: "image/png".into(),
                data_base64: "iVBORw0KGgo=".into()
            },
            ToolImage {
                mime_type: "image/jpeg".into(),
                data_base64: "/9j/4AAQ".into()
            },
        ]
    );
    assert_eq!(reply.text, "window");
}

#[cfg(unix)]
#[test]
fn the_manifest_is_private_and_never_written_through_a_planted_link() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("cua");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Someone left a link where the manifest goes, pointing at a file they want rewritten.
    let victim = root.path().join("victim.txt");
    std::fs::write(&victim, "keep me").unwrap();
    std::os::unix::fs::symlink(&victim, dir.join(MANIFEST_FILE)).unwrap();

    let path = write_private(&dir, MANIFEST_FILE, "version: 3\n").unwrap();
    assert_eq!(path, dir.join(MANIFEST_FILE));
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
    let meta = std::fs::symlink_metadata(&path).unwrap();
    assert!(
        meta.file_type().is_file(),
        "the link was replaced, not followed"
    );
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "version: 3\n");
    let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700, "a wider state dir is narrowed");
    // A rewrite replaces the file; no temp file is left behind.
    write_private(&dir, MANIFEST_FILE, "version: 3\n# again\n").unwrap();
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, [std::ffi::OsString::from(MANIFEST_FILE)]);
}

#[test]
fn display_mask_env_plumbing_and_menu_bar_extras_read_only_guard() {
    // Forward-compatible DisplayMaskPolicy env allowlist plumbing + strict read-only guard.
    let policy = crate::cua::private_mode::DisplayMaskPolicy::default_security(true)
        .with_allowed_pids([101, 202]);
    let mut extra = policy.to_driver_env();
    extra.push(("UNRELATED_SECRET".into(), "never-pass".into()));
    let env = launch().environment_with_extra(Vec::<(String, String)>::new(), &extra);
    let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    assert_eq!(get("CUA_DRIVER_ALLOWED_PIDS"), Some("101,202"));
    assert!(
        get("CUA_DRIVER_EXCLUDED_BUNDLES").is_some_and(|v| v.contains("com.apple.securityagent"))
    );
    assert_eq!(get("UNRELATED_SECRET"), None);

    assert!(is_menu_bar_extras_read_only(
        &json!({"operation": "system"})
    ));
    assert!(is_menu_bar_extras_read_only(
        &json!({"operation": "list", "pid": 42})
    ));
    for forbidden in [
        json!({"operation": "open", "pid": 42, "item": "Wi-Fi"}),
        json!({"operation": "click", "pid": 42, "open_handle": "h1", "menu_item": "Quit"}),
        json!({"operation": "close", "pid": 42, "open_handle": "h1"}),
        json!({"operation": "list", "pid": 42, "item": "Wi-Fi"}),
        json!({"operation": "list", "pid": 42, "open_handle": "h1"}),
        json!({"pid": 42}),
    ] {
        assert!(!is_menu_bar_extras_read_only(&forbidden), "{forbidden}");
    }
}

#[cfg(unix)]
#[test]
fn a_state_dir_that_is_a_link_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let link = root.path().join("cua");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let error = write_private(&link, MANIFEST_FILE, "version: 3\n").unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(
        std::fs::read_dir(&real).unwrap().next().is_none(),
        "nothing written"
    );
}

#[test]
fn parse_human_input_event_filters_goatcua1_and_invalid_ages() {
    use super::super::input_log::InputKind;
    let now = 10_000;
    // Driver-tagged numeric and string GOATCUA1 events are discarded.
    for bad in [
        json!({"humanInput": {"source": "pointer", "ageMs": 5, "userData": DRIVER_EVENT_USER_DATA_TAG}}),
        json!({"humanInput": {"source": "keyboard", "ageMs": 5, "userData": "GOATCUA1"}}),
        json!({"humanInput": {"source": "pointer", "ageMs": 5, "userData": DRIVER_EVENT_USER_DATA_TAG.to_string()}}),
        json!({"humanInput": {"source": "pointer", "ageMs": -1}}),
        json!({"humanInput": {"source": "pointer", "ageMs": -0.5}}),
        json!({"humanInput": {"source": "pointer", "ageMs": "bad"}}),
        json!({"other": true}),
    ] {
        assert_eq!(parse_human_input_event(&bad, now), None, "{bad}");
    }
    assert_eq!(
        parse_human_input_event(
            &json!({"humanInput": {"source": "pointer", "ageMs": 42}}),
            now
        ),
        Some((9_958, Some(InputKind::Pointer)))
    );
    assert_eq!(
        parse_human_input_event(
            &json!({"humanInput": {"source": "keyboard", "ageMs": 0, "userData": 123}}),
            now
        ),
        Some((10_000, Some(InputKind::Keyboard)))
    );
    assert_eq!(
        parse_human_input_event(
            &json!({"humanInput": {"source": "scroll", "ageMs": 10}}),
            now
        ),
        Some((9_990, None))
    );
}

#[cfg(unix)]
use super::super::test_script::write_fake_executable;

#[cfg(unix)]
fn fake_script_command(path: &Path) -> std::process::Command {
    #[cfg(target_os = "macos")]
    {
        super::super::test_script::std_command_for_test_executable(path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::process::Command::new(path)
    }
}

#[cfg(unix)]
fn spawn_fake_child(command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    for attempt in 0..50 {
        match command.spawn() {
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) && attempt < 49 => {
                std::thread::sleep(Duration::from_millis(10));
            }
            result => return result,
        }
    }
    unreachable!()
}

#[cfg(target_os = "linux")]
#[test]
fn fake_child_retries_text_file_busy_without_masking_other_errors() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("busy-child");
    write_fake_executable(&script, "#!/bin/sh\nexit 0\n");
    let writer = std::fs::OpenOptions::new()
        .write(true)
        .open(&script)
        .unwrap();
    let error = std::process::Command::new(&script).spawn().unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY));
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        drop(writer);
    });
    let mut child = spawn_fake_child(&mut std::process::Command::new(&script)).unwrap();
    release.join().unwrap();
    assert!(child.wait().unwrap().success());
    let error =
        spawn_fake_child(&mut std::process::Command::new(dir.path().join("missing"))).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
}

#[cfg(unix)]
#[tokio::test]
async fn driver_kill_now_sends_sigterm_first_and_escalates_to_sigkill_if_ignored() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};

    let dir = tempfile::tempdir().unwrap();

    // 1. Child with SIGTERM handler: must receive SIGTERM first, run cleanup, and exit cleanly.
    let ready1 = dir.path().join("child1.ready");
    let cleaned1 = dir.path().join("child1.cleaned");
    let script1 = dir.path().join("graceful-child.py");
    write_fake_executable(
        &script1,
        format!(
            r#"#!/usr/bin/env python3
import signal, sys, time
def on_term(_sig, _frame):
    with open({cleaned:?}, "w") as f:
        f.write("cleaned\n")
        f.flush()
    sys.exit(0)
signal.signal(signal.SIGTERM, on_term)
with open({ready:?}, "w") as f:
    f.write("ready\n")
    f.flush()
while True:
    time.sleep(0.05)
"#,
            cleaned = cleaned1.display().to_string(),
            ready = ready1.display().to_string(),
        ),
    );
    let mut child1 = spawn_fake_child(fake_script_command(&script1).process_group(0)).unwrap();
    let wait_ready1 = std::time::Instant::now();
    while !ready1.exists() {
        assert!(
            wait_ready1.elapsed() < Duration::from_secs(10),
            "graceful fake child never became ready"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (abort_tx1, _abort_rx1) = tokio::sync::watch::channel(false);
    let mut handle1 = DriverKillHandle {
        cancel_token: None,
        pid: Some(child1.id()),
        is_process_group: true,
        #[cfg(target_os = "macos")]
        lifecycle: None,
        #[cfg(windows)]
        win_lifecycle: None,
        daemon_liveness_stdin: None,
        daemon_endpoint: None,
        abort_tx: abort_tx1,
        overlay_tx: None,
        shared_session_handle: None,
    };
    // Generous grace for the graceful-SIGTERM sub-case so signal cleanup never races
    // CPU load; sub-case 2 exercises the real 200ms SIGKILL escalation grace.
    handle1.kill_now_with_grace(Duration::from_secs(2));
    let status1 = tokio::task::spawn_blocking(move || child1.wait().unwrap())
        .await
        .unwrap();
    assert!(
        cleaned1.exists(),
        "child must run SIGTERM cleanup before any SIGKILL (status: {status1:?})"
    );
    assert!(
        status1.success(),
        "graceful child must exit 0 on SIGTERM, got {status1:?}"
    );

    // 2. Child ignoring SIGTERM: must be forcefully killed with SIGKILL after the 200ms grace.
    let ready2 = dir.path().join("child2.ready");
    let script2 = dir.path().join("stubborn-child.py");
    write_fake_executable(
        &script2,
        format!(
            r#"#!/usr/bin/env python3
import signal, time
signal.signal(signal.SIGTERM, signal.SIG_IGN)
with open({ready:?}, "w") as f:
    f.write("ready\n")
    f.flush()
while True:
    time.sleep(0.05)
"#,
            ready = ready2.display().to_string(),
        ),
    );
    let mut child2 = spawn_fake_child(fake_script_command(&script2).process_group(0)).unwrap();
    let wait_ready2 = std::time::Instant::now();
    while !ready2.exists() {
        assert!(
            wait_ready2.elapsed() < Duration::from_secs(10),
            "stubborn fake child never became ready"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let (abort_tx2, _abort_rx2) = tokio::sync::watch::channel(false);
    let mut handle2 = DriverKillHandle {
        cancel_token: None,
        pid: Some(child2.id()),
        is_process_group: true,
        #[cfg(target_os = "macos")]
        lifecycle: None,
        #[cfg(windows)]
        win_lifecycle: None,
        daemon_liveness_stdin: None,
        daemon_endpoint: None,
        abort_tx: abort_tx2,
        overlay_tx: None,
        shared_session_handle: None,
    };
    let kill_started = std::time::Instant::now();
    handle2.kill_now();
    let status2 = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || child2.wait().unwrap()),
    )
    .await
    .expect("SIGKILL escalation must finish promptly")
    .unwrap();
    assert_eq!(
        status2.signal(),
        Some(libc::SIGKILL),
        "child ignoring SIGTERM must be terminated by SIGKILL"
    );
    assert!(
        kill_started.elapsed() >= Duration::from_millis(150),
        "SIGKILL must wait for the SIGTERM grace window, elapsed {:?}",
        kill_started.elapsed()
    );

    // 3. Process-group leader exited as an unreaped zombie while a grandchild in the group
    //    is still alive: kill_now must still signal the group (F6).
    let gc_ready = dir.path().join("gc.ready");
    let gc_pid_file = dir.path().join("gc.pid");
    let script3 = dir.path().join("zombie-leader.sh");
    write_fake_executable(
        &script3,
        format!(
            "#!/bin/sh\n/bin/sleep 30 &\necho $! > \"{pidf}\"\necho ready > \"{ready}\"\nexit 0\n",
            pidf = gc_pid_file.display(),
            ready = gc_ready.display(),
        ),
    );
    let mut child3 = spawn_fake_child(fake_script_command(&script3).process_group(0)).unwrap();
    let wait_gc = std::time::Instant::now();
    while !gc_ready.exists() || is_child_pid_running(child3.id()) {
        assert!(
            wait_gc.elapsed() < Duration::from_secs(10),
            "zombie leader + grandchild setup timed out"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Leader is now an unreaped zombie, yet grandchild is still alive in the process group!
    assert!(!is_child_pid_running(child3.id()));
    assert!(is_child_leader_unreaped(child3.id()));
    let gc_pid: libc::pid_t = std::fs::read_to_string(&gc_pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 checks grandchild existence.
    assert_eq!(unsafe { libc::kill(gc_pid, 0) }, 0);

    let (abort_tx3, _abort_rx3) = tokio::sync::watch::channel(false);
    let mut handle3 = DriverKillHandle {
        cancel_token: None,
        pid: Some(child3.id()),
        is_process_group: true,
        #[cfg(target_os = "macos")]
        lifecycle: None,
        #[cfg(windows)]
        win_lifecycle: None,
        daemon_liveness_stdin: None,
        daemon_endpoint: None,
        abort_tx: abort_tx3,
        overlay_tx: None,
        shared_session_handle: None,
    };
    handle3.kill_now();
    let wait_dead = std::time::Instant::now();
    while unsafe { libc::kill(gc_pid, 0) } == 0 {
        assert!(
            wait_dead.elapsed() < Duration::from_secs(5),
            "grandchild in zombie leader's process group was not terminated"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let _ = child3.wait();
}

/// Antigravity run on Nightly 3e6d0dcfa68e: an older helper generation (GOAT 1's, hello
/// features watch/frames/captureCheck/sessions, bare fd-3 acks) is refused at start with a reason that
/// names what it lacks, instead of failing every screenshot later.
#[cfg(unix)]
#[tokio::test]
async fn an_older_helper_generation_is_refused_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("fake-goat1-helper");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let version = pin::DRIVER_VERSION;
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys

sys.stderr.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "frames", "captureCheck", "sessions"]}}) + "\n")
sys.stderr.flush()

for raw in sys.stdin:
    req = json.loads(raw)
    if req.get("method") == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": req.get("id"),
            "result": {{
                "protocolVersion": req.get("params", {{}}).get("protocolVersion", "2024-11-05"),
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
    );
    write_fake_executable(&exe, script);
    let helper = HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Installed,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
    let err = match CuaDriver::start_with_driver_callbacks(
        &launch,
        &manifest_text,
        DriverCallbacks::default(),
    )
    .await
    {
        Ok(_) => panic!("an older helper generation must not start"),
        Err(err) => err.to_string(),
    };
    assert!(err.contains("older than GOAT 2 needs"), "{err}");
    assert!(err.contains("missing: overlayAck, framesPrivacy"), "{err}");
}

#[cfg(unix)]
#[tokio::test]
async fn fd3_overlay_ack_human_input_and_channel_close() {
    let dir = tempfile::tempdir().unwrap();
    let ready_file = dir.path().join("fd3.ready");
    let exe = dir.path().join("fake-helper-fd3");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let version = pin::DRIVER_VERSION;
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, threading

sys.stderr.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "sessions", "overlayAck"]}}) + "\n")
sys.stderr.flush()

def fd3_loop():
    argv = sys.argv[1:]
    assert "--overlay-fd" in argv, f"missing --overlay-fd in {{argv!r}}"
    ov_fd = int(argv[argv.index("--overlay-fd") + 1])
    fd = os.dup(ov_fd)
    f_in = os.fdopen(fd, "r", buffering=1)
    with open({ready_file:?}, "w") as rf:
        rf.write("ready\n")
        rf.flush()
    for line in f_in:
        msg = json.loads(line)
        seq = msg.get("seq", 0)
        cmd = msg.get("command", {{}})
        mode = cmd.get("mode")
        if mode == "ok":
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
        elif mode == "fail":
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": False, "reason": "panel_failed"}}) + "\n").encode())
        elif mode == "missing":
            os.write(ov_fd, (json.dumps({{"ack": seq}}) + "\n").encode())
        elif mode == "malformed":
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": "true"}}) + "\n").encode())
        elif mode == "emit_human":
            # Send GOATCUA1-tagged event (must be filtered) then real keyboard event.
            os.write(ov_fd, (json.dumps({{"humanInput": {{"source": "pointer", "ageMs": 5, "userData": {tag}}}}}) + "\n").encode())
            os.write(ov_fd, (json.dumps({{"humanInput": {{"source": "keyboard", "ageMs": 15}}}}) + "\n").encode())
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
        elif mode == "close":
            os.close(ov_fd)
            f_in.close()
            return
        # mode == "silent": intentionally do not ack

threading.Thread(target=fd3_loop, daemon=True).start()

for raw in sys.stdin:
    req = json.loads(raw)
    method = req.get("method")
    req_id = req.get("id")
    if method == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": req.get("params", {{}}).get("protocolVersion", "2024-11-05"),
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
        bundle_id = bundle_id,
        ready_file = ready_file.display().to_string(),
        tag = DRIVER_EVENT_USER_DATA_TAG,
        version = version,
    );
    write_fake_executable(&exe, script);

    let helper = HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
    let seen_human = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_clone = seen_human.clone();
    let mut driver = CuaDriver::start_with_driver_callbacks(
        &launch,
        &manifest_text,
        DriverCallbacks {
            on_emergency_stop: None,
            on_human_input: Some(std::sync::Arc::new(move |at, kind| {
                seen_clone.lock().unwrap().push((at, kind));
            })),
            on_escape_tap: None,
        },
    )
    .await
    .expect("start fake helper");

    let wait_ready = std::time::Instant::now();
    while !ready_file.exists() {
        assert!(wait_ready.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    assert_eq!(
        driver
            .send_overlay_and_wait(json!({"op": "hide", "mode": "ok"}), Duration::from_secs(2))
            .await,
        OverlayHideOutcome::Confirmed
    );
    assert_eq!(
        driver
            .send_overlay_and_wait(
                json!({"op": "hide", "mode": "fail"}),
                Duration::from_secs(2)
            )
            .await,
        OverlayHideOutcome::Unconfirmed(Some("panel_failed".into()))
    );
    for mode in ["missing", "malformed"] {
        assert_eq!(
            driver
                .send_overlay_and_wait(json!({"op": "hide", "mode": mode}), Duration::from_secs(2))
                .await,
            OverlayHideOutcome::Unconfirmed(None)
        );
    }
    assert_eq!(
        driver
            .send_overlay_and_wait(
                json!({"op": "hide", "mode": "silent"}),
                Duration::from_millis(60)
            )
            .await,
        OverlayHideOutcome::TimedOut
    );
    assert_eq!(
        driver
            .send_overlay_and_wait(
                json!({"op": "hide", "mode": "emit_human"}),
                Duration::from_secs(2)
            )
            .await,
        OverlayHideOutcome::Confirmed
    );
    let wait_hi = std::time::Instant::now();
    while seen_human.lock().unwrap().is_empty() {
        assert!(wait_hi.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let events = seen_human.lock().unwrap().clone();
    assert_eq!(
        events.len(),
        1,
        "GOATCUA1 pointer event must be ignored, only keyboard event delivered: {events:?}"
    );
    assert_eq!(
        events[0].1,
        Some(super::super::input_log::InputKind::Keyboard)
    );

    assert_eq!(
        driver
            .send_overlay_and_wait(
                json!({"op": "hide", "mode": "close"}),
                Duration::from_secs(2)
            )
            .await,
        OverlayHideOutcome::ChannelClosed
    );
    driver.overlay_tx = None;
    assert_eq!(
        driver
            .send_overlay_and_wait(json!({"op": "hide"}), Duration::from_secs(1))
            .await,
        OverlayHideOutcome::ChannelClosed
    );
    driver.helper = None;
    assert_eq!(
        driver
            .send_overlay_and_wait(json!({"op": "hide"}), Duration::from_secs(1))
            .await,
        OverlayHideOutcome::NoChannel
    );
    driver.shutdown().await;
}

#[test]
fn helper_bundle_ids_only_include_goat2_helpers() {
    for bundle_id in HELPER_BUNDLE_IDS {
        assert!(
            bundle_id.starts_with("si.goat.goat2."),
            "{bundle_id} must be a GOAT 2 helper bundle id"
        );
    }
    assert!(!HELPER_BUNDLE_IDS.contains(&"si.goat.desktop.nightly.computer-use"));
    assert!(!HELPER_BUNDLE_IDS.contains(&"si.goat.desktop.computer-use"));
    assert!(!HELPER_BUNDLE_IDS.contains(&"com.example.other"));
}

#[test]
fn passed_env_includes_linux_desktop_session_variables() {
    let host = [
        ("XDG_DATA_HOME", "/home/me/.local/share"),
        ("SWAYSOCK", "/run/user/1000/sway-ipc.sock"),
        ("HYPRLAND_INSTANCE_SIGNATURE", "sig-123"),
        ("NIRI_SOCKET", "/run/user/1000/niri.sock"),
        ("KDE_FULL_SESSION", "true"),
        ("GNOME_SHELL_SESSION_MODE", "ubuntu"),
        ("AT_SPI_BUS_ADDRESS", "unix:path=/run/user/1000/at-spi/bus"),
        ("QT_ACCESSIBILITY", "1"),
        ("GTK_MODULES", "gail:atk-bridge"),
        ("UNRELATED_SECRET", "drop-me"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()));
    let env = launch().environment(host);
    let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    assert_eq!(get("XDG_DATA_HOME"), Some("/home/me/.local/share"));
    assert_eq!(get("SWAYSOCK"), Some("/run/user/1000/sway-ipc.sock"));
    assert_eq!(get("HYPRLAND_INSTANCE_SIGNATURE"), Some("sig-123"));
    assert_eq!(get("NIRI_SOCKET"), Some("/run/user/1000/niri.sock"));
    assert_eq!(get("KDE_FULL_SESSION"), Some("true"));
    assert_eq!(get("GNOME_SHELL_SESSION_MODE"), Some("ubuntu"));
    assert_eq!(
        get("AT_SPI_BUS_ADDRESS"),
        Some("unix:path=/run/user/1000/at-spi/bus")
    );
    assert_eq!(get("QT_ACCESSIBILITY"), Some("1"));
    assert_eq!(get("GTK_MODULES"), Some("gail:atk-bridge"));
    assert_eq!(get("UNRELATED_SECRET"), None);
}

#[test]
fn passed_env_preserves_wayland_enable_and_xdg_config_home() {
    let host = [
        ("CUA_DRIVER_RS_ENABLE_WAYLAND", "1"),
        ("XDG_CONFIG_HOME", "/home/me/.config"),
        ("SECRET_TOKEN", "drop-me"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()));
    let env = launch().environment(host);
    let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    assert_eq!(get("CUA_DRIVER_RS_ENABLE_WAYLAND"), Some("1"));
    assert_eq!(get("XDG_CONFIG_HOME"), Some("/home/me/.config"));
    assert_eq!(get("SECRET_TOKEN"), None);
}

#[test]
fn packaged_windows_and_linux_installs_fail_closed_without_bundled_driver() {
    let dir = tempfile::tempdir().unwrap();
    let env_driver = Some(std::ffi::OsString::from("/untrusted/cua-driver"));
    // Packaged Linux/Windows Electron desktop layout: .../resources/bin/goat2-host(.exe)
    let desktop_bin = dir.path().join("GOAT 2/resources/bin");
    std::fs::create_dir_all(&desktop_bin).unwrap();
    assert_eq!(
        choose_executable(Some(&desktop_bin.join("goat2-host")), env_driver.clone()),
        None
    );
    assert_eq!(
        choose_executable(
            Some(&desktop_bin.join("goat2-host.exe")),
            env_driver.clone()
        ),
        None
    );
    // Packaged server core archive: sibling runtime-manifest.json beside goat2-host
    let server_dir = dir.path().join("goat2-server");
    std::fs::create_dir_all(&server_dir).unwrap();
    std::fs::write(server_dir.join("runtime-manifest.json"), "{}").unwrap();
    assert_eq!(
        choose_executable(Some(&server_dir.join("goat2-host")), env_driver),
        None
    );
}

#[test]
fn screenshot_validation_rejects_bad_magic_bad_mime_and_oversized_images() {
    // Spoofed MIME (SVG or PNG bytes claiming image/jpeg) must be withheld.
    let reply = reply_from_parts(
        "get_window_state",
        json!([
            {"type": "image", "mimeType": "image/svg+xml", "data": "PHN2Zz48L3N2Zz4="},
            {"type": "image", "mimeType": "image/jpeg", "data": "iVBORw0KGgo="},
            {"type": "image", "mimeType": "image/png", "data": "not-base64!!!"},
            {"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="}
        ]),
        None,
        false,
    )
    .unwrap();
    assert_eq!(reply.images.len(), 1, "only valid PNG image should pass");
    assert_eq!(reply.images[0].mime_type, "image/png");
    assert!(
        reply.text.contains("GOAT withheld a screenshot"),
        "withheld images must emit a note: {}",
        reply.text
    );

    // 25 MiB exact boundary: > 25 MiB is rejected BEFORE decoding without allocating the full payload.
    assert_eq!(
        withheld_screenshot_reason("image/png", "iVBORw0KGgo="),
        None
    );
    assert_eq!(withheld_screenshot_reason("image/jpeg", "/9j/4AAQ"), None);
    assert_eq!(
        withheld_screenshot_reason("image/gif", "R0lGODlh"),
        Some("it is not a PNG or JPEG image")
    );
    // Construct a base64 string whose decoded length is 25 MiB + 3 bytes (starts with PNG magic).
    let over_limit_b64_len = ((COMPUTER_USE_SCREENSHOT_MAX_BYTES / 3) + 2) * 4;
    let mut oversized = String::with_capacity(over_limit_b64_len);
    oversized.push_str("iVBORw0KGgoA");
    while oversized.len() < over_limit_b64_len {
        oversized.push('A');
    }
    assert_eq!(
        withheld_screenshot_reason("image/png", &oversized),
        Some("it is larger than 25 MiB")
    );
}

#[test]
fn automation_and_manifest_refusal_mapping_matches_goat1_semantics() {
    // 1. automation_denied -> permissionsNotGranted / automation_not_allowed + block + note.
    let mut auto_denied = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "content": [{"type": "text", "text": "Apple Events denied"}],
            "structuredContent": {
                "effect": "refused",
                "code": "automation_denied"
            }
        }
    });
    type_automation_refusal(
        &mut auto_denied,
        Some(AutomationHolder::Helper),
        Some("com.apple.TextEdit"),
    );
    let sc = &auto_denied["result"]["structuredContent"];
    assert_eq!(sc["refused"], "permissionsNotGranted");
    assert_eq!(sc["detail"], "automation_not_allowed");
    assert_eq!(sc["app"], "com.apple.TextEdit");
    assert_eq!(sc["block"]["holder"], "helper");
    assert_eq!(sc["block"]["target"], "com.apple.TextEdit");
    assert_eq!(sc["block"]["missing"], json!(["automation"]));

    // 2. background_unavailable wrapping automation_timeout -> permissionsPending / automation_pending.
    let mut auto_timeout = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "content": [],
            "structuredContent": {
                "status": "refused",
                "code": "background_unavailable",
                "refusal": {
                    "message": "scripting interface did not complete (automation_timeout: timed out)"
                }
            }
        }
    });
    type_automation_refusal(&mut auto_timeout, Some(AutomationHolder::App), None);
    assert_eq!(
        auto_timeout["result"]["structuredContent"]["refused"],
        "permissionsPending"
    );
    assert_eq!(
        auto_timeout["result"]["structuredContent"]["detail"],
        "automation_pending"
    );

    // 3. Manifest denial (permission_denied + "capability manifest") -> targetRefused / outside_manifest.
    let mut manifest_denied = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "content": [{"type": "text", "text": "denied by capability manifest"}],
            "structuredContent": {
                "code": "permission_denied",
                "effect": "refused"
            }
        }
    });
    type_manifest_refusal(&mut manifest_denied);
    assert_eq!(
        manifest_denied["result"]["structuredContent"]["refused"],
        "targetRefused"
    );
    assert_eq!(
        manifest_denied["result"]["structuredContent"]["detail"],
        "outside_manifest"
    );
    assert!(
        manifest_denied["result"]["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["text"]
                .as_str()
                .is_some_and(|t| t.contains("not a missing macOS permission")))
    );

    // Non-manifest permission_denied passes through untouched.
    let mut normal_denied = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "content": [{"type": "text", "text": "missing accessibility"}],
            "structuredContent": {"code": "permission_denied"}
        }
    });
    type_manifest_refusal(&mut normal_denied);
    assert!(
        normal_denied["result"]["structuredContent"]
            .get("refused")
            .is_none()
    );
}

#[test]
fn linux_systemd_display_hydration_only_fills_missing_allowlisted_keys() {
    let systemd_out = "\
WAYLAND_DISPLAY=wayland-0
DISPLAY=:0
XAUTHORITY=/run/user/1000/.mutter-Xwaylandauth.ABC
XDG_CURRENT_DESKTOP=ubuntu:GNOME
AT_SPI_BUS_ADDRESS=unix:path=/run/user/1000/at-spi/bus
GOAT2_MCP_TOKEN=must-never-leak
SSH_AUTH_SOCK=/run/user/1000/ssh
";
    // When DISPLAY and WAYLAND_DISPLAY are unset, hydrate allowlisted keys only without
    // overwriting pre-existing keys or leaking non-allowlisted secrets.
    let mut env = vec![("XDG_CURRENT_DESKTOP".into(), "existing-desktop".into())];
    merge_linux_systemd_display_env(&mut env, systemd_out);
    let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    assert_eq!(get("WAYLAND_DISPLAY"), Some("wayland-0"));
    assert_eq!(get("DISPLAY"), Some(":0"));
    assert_eq!(
        get("XAUTHORITY"),
        Some("/run/user/1000/.mutter-Xwaylandauth.ABC")
    );
    assert_eq!(get("XDG_CURRENT_DESKTOP"), Some("existing-desktop"));
    assert_eq!(
        get("AT_SPI_BUS_ADDRESS"),
        Some("unix:path=/run/user/1000/at-spi/bus")
    );
    assert_eq!(get("GOAT2_MCP_TOKEN"), None);
    assert_eq!(get("SSH_AUTH_SOCK"), None);

    // When WAYLAND_DISPLAY is already set, hydration is a no-op.
    let mut already_graphical = vec![("WAYLAND_DISPLAY".into(), "wayland-1".into())];
    merge_linux_systemd_display_env(&mut already_graphical, systemd_out);
    assert_eq!(already_graphical.len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn embedded_daemon_never_retries_after_request_bytes_written() {
    use tokio::io::AsyncBufReadExt as _;

    let dir = tempfile::Builder::new()
        .prefix("cua-no-retry-")
        .tempdir_in("/tmp")
        .unwrap();
    let sock = dir.path().join("drop-after-read.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    let accepts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let accepts_server = accepts.clone();
    let server = tokio::spawn(async move {
        if let Ok((stream, _)) = listener.accept().await {
            accepts_server.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut reader = tokio::io::BufReader::new(stream);
            let mut line = String::new();
            let _ = reader.read_line(&mut line).await;
            // Close connection immediately after reading request without answering.
            drop(reader);
        }
    });

    let req = DaemonRequest {
        method: "call".into(),
        name: Some("click".into()),
        args: Some(json!({"x": 10, "y": 20})),
        session_id: Some(HOST_CURSOR_SESSION.into()),
        observation_origin: Some(DaemonObservationOrigin::Direct),
    };
    let err = daemon_exchange_raw(
        sock.to_str().unwrap(),
        &req,
        tokio::time::Instant::now() + Duration::from_secs(2),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, DaemonExchangeError::Transport(_)), "{err:?}");
    server.await.unwrap();
    assert_eq!(
        accepts.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "post-write transport drop must never auto-retry a daemon call"
    );
}

#[test]
fn default_transport_selects_embedded_daemon_for_direct_and_mcp_stdio_for_helper() {
    assert_eq!(
        launch().default_transport(),
        DriverTransport::EmbeddedDaemon
    );
    let helper = HelperApp {
        app: PathBuf::from("/Applications/Helper.app"),
        executable: PathBuf::from("/Applications/Helper.app/Contents/MacOS/Helper"),
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: super::super::helper::HelperSource::Bundled,
    };
    assert_eq!(
        DriverLaunch::through(helper, "/data/cua").default_transport(),
        DriverTransport::McpStdio
    );
}

#[cfg(unix)]
#[tokio::test]
async fn goat2_helper_passes_explicit_overlay_fd_and_inherits_only_that_socket() {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::io::AsRawFd;

    let dir = tempfile::tempdir().unwrap();
    let ready_file = dir.path().join("explicit-fd.ready");
    let meta_file = dir.path().join("explicit-fd.meta.json");
    let exe = dir.path().join("fake-helper-explicit-fd");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let version = pin::DRIVER_VERSION;

    // Open a CLOEXEC sentinel file in the parent so we prove the child never inherits
    // unrelated parent descriptors, and also occupy low fds so child_fd > 3.
    let sentinel_path = dir.path().join("sentinel.txt");
    std::fs::write(&sentinel_path, "secret-sentinel").unwrap();
    let sentinel_file = std::fs::File::open(&sentinel_path).unwrap();
    let sentinel_fd = sentinel_file.as_raw_fd();
    // The child looks for the sentinel by file identity: the other tests in this binary make descriptors at the
    // same time, and a descriptor number alone can name one of theirs (or one the child opened itself).
    let sentinel_meta = sentinel_file.metadata().unwrap();
    let (sentinel_dev, sentinel_ino) = (sentinel_meta.dev(), sentinel_meta.ino());

    let script = format!(
        r#"#!/usr/bin/env python3
import errno, json, os, stat, sys, threading

sys.stderr.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "sessions", "overlayAck"]}}) + "\n")
sys.stderr.flush()

argv = sys.argv[1:]
assert {overlay_flag:?} in argv, f"missing --overlay-fd in {{argv!r}}"
idx = argv.index({overlay_flag:?})
ov_fd = int(argv[idx + 1])

sentinel_inherited = True
try:
    st = os.fstat({sentinel_fd})
    sentinel_inherited = (st.st_dev, st.st_ino) == ({sentinel_dev}, {sentinel_ino})
except OSError as e:
    if e.errno == errno.EBADF:
        sentinel_inherited = False
    else:
        raise
for name in os.listdir("/dev/fd"):
    try:
        st = os.fstat(int(name))
    except OSError:
        continue
    if (st.st_dev, st.st_ino) == ({sentinel_dev}, {sentinel_ino}):
        sentinel_inherited = True

st = os.fstat(ov_fd)
assert stat.S_ISSOCK(st.st_mode), f"fd {{ov_fd}} is not a socket"

with open({meta_file:?}, "w") as mf:
    json.dump({{"ov_fd": ov_fd, "sentinel_inherited": sentinel_inherited, "argv": argv}}, mf)
    mf.flush()

def overlay_loop():
    dup_fd = os.dup(ov_fd)
    f_in = os.fdopen(dup_fd, "r", buffering=1)
    with open({ready_file:?}, "w") as rf:
        rf.write("ready\n")
        rf.flush()
    for line in f_in:
        msg = json.loads(line)
        seq = msg.get("seq", 0)
        cmd = msg.get("command", {{}})
        if cmd.get("mode") == "person_stop":
            os.write(ov_fd, b'{{"personStop":"person_panic_chord"}}\n')
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
        elif cmd.get("op") == "hide":
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())

threading.Thread(target=overlay_loop, daemon=True).start()

for raw in sys.stdin:
    req = json.loads(raw)
    method = req.get("method")
    req_id = req.get("id")
    if method == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": req.get("params", {{}}).get("protocolVersion", "2024-11-05"),
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
        bundle_id = bundle_id,
        overlay_flag = OVERLAY_FD_ARG,
        sentinel_fd = sentinel_fd,
        sentinel_dev = sentinel_dev,
        sentinel_ino = sentinel_ino,
        meta_file = meta_file.display().to_string(),
        ready_file = ready_file.display().to_string(),
        version = version,
    );
    write_fake_executable(&exe, script);

    let helper = HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
    let stops = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let stops_clone = stops.clone();
    let driver = CuaDriver::start_with_callbacks(
        &launch,
        &manifest_text,
        Some(std::sync::Arc::new(move |reason| {
            stops_clone.lock().unwrap().push(reason);
        })),
    )
    .await
    .expect("start GOAT 2 fake helper");

    let wait_ready = std::time::Instant::now();
    while !ready_file.exists() {
        assert!(wait_ready.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let meta: Value = serde_json::from_str(&std::fs::read_to_string(&meta_file).unwrap()).unwrap();
    assert_eq!(
        meta["sentinel_inherited"].as_bool(),
        Some(false),
        "unrelated CLOEXEC sentinel fd must not be inherited: {meta}"
    );
    assert!(
        meta["ov_fd"].as_i64().is_some_and(|fd| fd >= 3),
        "explicit --overlay-fd must be >= 3: {meta}"
    );

    assert_eq!(
        driver
            .send_overlay_and_wait(json!({"op": "hide"}), Duration::from_secs(2))
            .await,
        OverlayHideOutcome::Confirmed
    );
    assert_eq!(
        driver
            .send_overlay_and_wait(
                json!({"op": "hide", "mode": "person_stop"}),
                Duration::from_secs(2)
            )
            .await,
        OverlayHideOutcome::Confirmed
    );
    let wait_stop = std::time::Instant::now();
    while stops.lock().unwrap().is_empty() {
        assert!(wait_stop.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        stops.lock().unwrap().as_slice(),
        &[super::super::leases::EMERGENCY_STOP_ESC_REASON.to_owned()]
    );

    drop(sentinel_file);
    driver.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn older_installed_goat2_helper_without_overlay_fd_flag_support_keeps_safety_channel() {
    // Simulates an older signed GOAT 2 Installed helper retained across a busy/deferred/
    // rejected update or grant-loss rollback (helper.rs:1403-1417, 1464-1477, 1659-1674):
    // it ignores unknown CLI flags like `--overlay-fd` and attaches strictly to fixed fd 3.
    let dir = tempfile::tempdir().unwrap();
    let ready_file = dir.path().join("old-installed.ready");
    let exe = dir.path().join("fake-older-installed-goat2-helper");
    let bundle_id = "si.goat.goat2.computer-use";
    let version = pin::DRIVER_VERSION;

    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, stat, sys, threading

sys.stderr.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "sessions", "overlayAck"]}}) + "\n")
sys.stderr.flush()

# Older GOAT 2 Overlay.swift ignores --overlay-fd and hardcodes channel = 3.
st = os.fstat(3)
assert stat.S_ISSOCK(st.st_mode), "older installed GOAT 2 helper expects overlay socket on fd 3"

def legacy_fd3_loop():
    dup_fd = os.dup(3)
    f_in = os.fdopen(dup_fd, "r", buffering=1)
    with open({ready_file:?}, "w") as rf:
        rf.write("ready\n")
        rf.flush()
    for line in f_in:
        msg = json.loads(line)
        seq = msg.get("seq", 0)
        cmd = msg.get("command", {{}})
        if cmd.get("mode") == "person_stop":
            os.write(3, b'{{"personStop":"person_panic_chord"}}\n')
            os.write(3, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
        elif cmd.get("op") == "hide":
            os.write(3, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())

threading.Thread(target=legacy_fd3_loop, daemon=True).start()

for raw in sys.stdin:
    req = json.loads(raw)
    method = req.get("method")
    req_id = req.get("id")
    if method == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": req.get("params", {{}}).get("protocolVersion", "2024-11-05"),
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
        bundle_id = bundle_id,
        ready_file = ready_file.display().to_string(),
        version = version,
    );
    write_fake_executable(&exe, script);

    let helper = HelperApp {
        app: dir.path().join("GOAT Computer Use.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Installed,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
    let stops = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let stops_clone = stops.clone();
    let driver = CuaDriver::start_with_callbacks(
        &launch,
        &manifest_text,
        Some(std::sync::Arc::new(move |reason| {
            stops_clone.lock().unwrap().push(reason);
        })),
    )
    .await
    .expect("start older installed GOAT 2 helper");

    let wait_ready = std::time::Instant::now();
    while !ready_file.exists() {
        assert!(wait_ready.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    assert_eq!(
        driver
            .send_overlay_and_wait(
                json!({"op": "hide", "mode": "person_stop"}),
                Duration::from_secs(2)
            )
            .await,
        OverlayHideOutcome::Confirmed
    );
    let wait_stop = std::time::Instant::now();
    while stops.lock().unwrap().is_empty() {
        assert!(wait_stop.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        stops.lock().unwrap().as_slice(),
        &[super::super::leases::EMERGENCY_STOP_ESC_REASON.to_owned()]
    );

    driver.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn concurrent_unrelated_spawns_never_inherit_overlay_socket_or_pipes() {
    // Proves that launching CUA helpers never leaves non-CLOEXEC sockets or stdio pipes in
    // the parent process: unrelated concurrent `Command::spawn` calls (e.g. engine/agent
    // spawns) must never inherit any non-baseline Unix socketpair end (the overlay channel's
    // shape; named and never-connected sockets of other tests are excluded) OR any CUA anonymous FIFO pipe
    // (identified by `state_dir`'s `st_dev`, distinguishing our atomic `O_CLOEXEC` FIFOs from
    // `st_dev == 0` `pipe()` fds created by unrelated parallel Rust tests calling std::Command).
    use std::os::unix::fs::MetadataExt;

    let dir = tempfile::tempdir().unwrap();
    let state_dev = std::fs::metadata(dir.path()).unwrap().dev();
    let probe_exe = dir.path().join("unrelated-fd-probe");
    write_fake_executable(
        &probe_exe,
        format!(
            r#"#!/usr/bin/env python3
import errno, json, os, socket, stat, sys
STATE_DEV = {state_dev}

def socket_pair_end(fd):
    # The other tests in this binary make listeners, accepted and client sockets and failed connects at the same
    # time, and macOS sets close-on-exec on those in a second call, so one can reach this probe. The CUA overlay
    # channel is a socketpair: AF_UNIX with no name of its own or of its peer, and connected, or with its peer gone.
    # A socket that cannot be inspected counts as one.
    try:
        s = socket.socket(fileno=os.dup(fd))
    except OSError:
        return True
    try:
        if s.family != socket.AF_UNIX or s.getsockname():
            return False
        try:
            if s.getpeername():
                return False
        except OSError:
            pass
        try:
            s.recv(1, socket.MSG_PEEK | socket.MSG_DONTWAIT)
        except OSError as e:
            if e.errno == errno.ENOTCONN:
                return False
        return True
    finally:
        s.close()

descriptors = []
for fd in range(3, 128):
    try:
        st = os.fstat(fd)
        if (stat.S_ISSOCK(st.st_mode) and socket_pair_end(fd)) or (stat.S_ISFIFO(st.st_mode) and st.st_dev == STATE_DEV):
            descriptors.append([fd, stat.S_IFMT(st.st_mode), st.st_dev, st.st_ino])
    except OSError as e:
        if e.errno != errno.EBADF:
            raise
if len(sys.argv) > 1 and sys.argv[1] == "--dump":
    sys.stdout.write(json.dumps(descriptors))
    sys.exit(0)
baseline = {{tuple(x) for x in json.loads(sys.argv[1])}}
leaked = [d for d in descriptors if tuple(d) not in baseline]
if leaked:
    sys.stderr.write(f"LEAKED_FDS={{leaked}}\n")
    sys.exit(2)
"#,
            state_dev = state_dev,
        ),
    );
    let baseline_out = std::process::Command::new(&probe_exe)
        .arg("--dump")
        .output()
        .expect("baseline unrelated probe");
    assert!(baseline_out.status.success());
    let baseline_json = String::from_utf8(baseline_out.stdout).unwrap();

    let helper_exe = dir.path().join("fake-helper-concurrent");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let version = pin::DRIVER_VERSION;
    write_fake_executable(
        &helper_exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys, threading

sys.stderr.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "sessions", "overlayAck"]}}) + "\n")
sys.stderr.flush()

argv = sys.argv[1:]
ov_fd = int(argv[argv.index("--overlay-fd") + 1])

def loop():
    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as f_in:
        for line in f_in:
            msg = json.loads(line)
            seq = msg.get("seq", 0)
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())

threading.Thread(target=loop, daemon=True).start()

for raw in sys.stdin:
    req = json.loads(raw)
    if req.get("method") == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": req.get("id"),
            "result": {{
                "protocolVersion": req.get("params", {{}}).get("protocolVersion", "2024-11-05"),
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
            bundle_id = bundle_id,
            version = version,
        ),
    );

    let stop_probes = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let completed_probes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let leaked_probes = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));

    let mut probe_threads = Vec::new();
    for _ in 0..2 {
        let stop = stop_probes.clone();
        let completed = completed_probes.clone();
        let leaked = leaked_probes.clone();
        let exe = probe_exe.clone();
        let baseline = baseline_json.clone();
        probe_threads.push(std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                // Production spawns take the spawn lock (spawn_guard); the overlay socket is
                // protected against those, so the probes take it too.
                let out = goat2_engine_api::spawn_guard::spawn_locked(|| {
                    std::process::Command::new(&exe)
                        .arg(&baseline)
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::piped())
                        .spawn()
                })
                .expect("spawn unrelated probe")
                .wait_with_output()
                .expect("wait for unrelated probe");
                if !out.status.success() {
                    leaked.lock().unwrap().push(format!(
                        "status={:?} stderr={}",
                        out.status,
                        String::from_utf8_lossy(&out.stderr)
                    ));
                }
                completed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }));
    }

    let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
    for round in 0..6 {
        let helper = HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: helper_exe.clone(),
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join(format!("cua-{round}")));
        let driver = CuaDriver::start(&launch, &manifest_text)
            .await
            .expect("start helper concurrently with unrelated spawns");
        assert_eq!(
            driver
                .send_overlay_and_wait(json!({"op": "hide"}), Duration::from_secs(2))
                .await,
            OverlayHideOutcome::Confirmed
        );
        driver.shutdown().await;
    }

    // Wait until at least 8 unrelated spawns have run concurrently before stopping them.
    let wait_probes = std::time::Instant::now();
    while completed_probes.load(std::sync::atomic::Ordering::Relaxed) < 8 {
        assert!(wait_probes.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop_probes.store(true, std::sync::atomic::Ordering::Relaxed);
    for handle in probe_threads {
        handle.join().unwrap();
    }
    let leaks = leaked_probes.lock().unwrap().clone();
    assert!(
        leaks.is_empty(),
        "unrelated concurrent spawns inherited socket/pipe fd(s): {leaks:?}"
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn posix_spawn_lifecycle_serializes_kill_now_cancellation_and_reap() {
    use std::os::unix::process::CommandExt;

    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("stubborn.ready");
    let script = dir.path().join("stubborn-reap.py");
    write_fake_executable(
        &script,
        format!(
            r#"#!/usr/bin/env python3
import signal, time
signal.signal(signal.SIGTERM, signal.SIG_IGN)
with open({ready:?}, "w") as rf:
    rf.write("ready\n")
    rf.flush()
while True:
    time.sleep(0.05)
"#,
            ready = ready.display().to_string(),
        ),
    );

    let child = spawn_fake_child(fake_script_command(&script).process_group(0)).unwrap();
    let raw_pid = libc::pid_t::try_from(child.id()).unwrap();
    // Transfer reap ownership to ChildLifecycle (prevent std::process::Child from racing).
    std::mem::forget(child);
    let wait_ready = std::time::Instant::now();
    while !ready.exists() {
        assert!(wait_ready.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let lifecycle = macos_spawn::ChildLifecycle::new(raw_pid);
    assert!(lifecycle.is_running());

    // Start a graceful wait and cancel it mid-flight, then race force_kill_and_start_reap +
    // signal calls from multiple tasks; exactly one reaper must run and all post-reap
    // signals must return false.
    let lc_cancel = std::sync::Arc::clone(&lifecycle);
    let _ = tokio::time::timeout(
        Duration::from_millis(30),
        lc_cancel.wait_or_kill_and_reap(Duration::from_secs(10)),
    )
    .await;

    let mut tasks = Vec::new();
    for _ in 0..4 {
        let lc = std::sync::Arc::clone(&lifecycle);
        tasks.push(tokio::spawn(async move {
            let _ = lc.signal(true, libc::SIGTERM);
            lc.force_kill_and_start_reap();
            lc.wait_or_kill_and_reap(Duration::from_secs(2)).await;
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    assert!(lifecycle.is_reaped());
    assert!(!lifecycle.is_running());
    assert!(!lifecycle.signal(true, libc::SIGKILL));
    assert!(!is_child_leader_unreaped(raw_pid as u32));
}

#[cfg(target_os = "macos")]
#[test]
fn reaping_state_counts_as_alive_until_reaped() {
    let lifecycle = macos_spawn::ChildLifecycle::new(1);
    lifecycle.set_reaping_for_test();
    assert!(
        lifecycle.is_alive(true),
        "Reaping must remain alive/unconfirmed until waitpid + group drain finish"
    );
    assert!(lifecycle.is_alive(false));
    lifecycle.set_reaped_for_test();
    assert!(!lifecycle.is_alive(true));
    assert!(!lifecycle.is_alive(false));
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn fifo_async_reader_reports_eof_promptly_when_writer_closes() {
    use std::os::fd::AsRawFd;
    use tokio::io::AsyncBufReadExt;

    let dir = tempfile::tempdir().unwrap();
    let (read_fd, write_fd) = macos_spawn::make_atomic_cloexec_pipe_for_test(dir.path()).unwrap();
    let reader = macos_spawn::spawn_fifo_async_reader_for_test(read_fd).unwrap();
    let mut lines = tokio::io::BufReader::new(reader).lines();

    let msg = b"hello\n";
    let written = unsafe {
        libc::write(
            write_fd.as_raw_fd(),
            msg.as_ptr().cast::<libc::c_void>(),
            msg.len(),
        )
    };
    assert_eq!(written, msg.len() as isize);

    let first = tokio::time::timeout(Duration::from_secs(2), lines.next_line())
        .await
        .expect("first line arrives")
        .unwrap();
    assert_eq!(first.as_deref(), Some("hello"));

    let eof_task = tokio::spawn(async move { lines.next_line().await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    drop(write_fd);

    let eof = tokio::time::timeout(Duration::from_secs(2), eof_task)
        .await
        .expect("FIFO EOF must wake promptly on writer close (no macOS kqueue hang)")
        .unwrap()
        .unwrap();
    assert_eq!(eof, None);
}

#[cfg(target_os = "macos")]
#[test]
fn transport_eof_persists_when_marked_before_first_subscriber() {
    // When EOF happens between tool calls, no watch::Receiver exists yet; `send_replace(true)`
    // must still retain the closed state for both `is_transport_eof()` and later subscribers.
    let lifecycle = macos_spawn::ChildLifecycle::new(1);
    assert!(!lifecycle.is_transport_eof());
    lifecycle.mark_transport_eof();
    assert!(
        lifecycle.is_transport_eof(),
        "mark_transport_eof must retain true with zero active receivers"
    );
    let rx = lifecycle.subscribe_transport_eof();
    assert!(
        *rx.borrow(),
        "subscriber attached after EOF must immediately observe true"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn stale_or_non_child_pid_never_signals_and_transitions_to_reaped() {
    use std::os::unix::process::CommandExt;

    // 1. Live non-child PID (our own process): signaling would kill this test process;
    //    `ChildLifecycle` must confirm `NotOurChild` (`ECHILD`), send zero signals, and mark
    //    itself `Reaped`.
    let self_pid = libc::pid_t::try_from(std::process::id()).unwrap();
    let non_child = macos_spawn::ChildLifecycle::new(self_pid);
    assert!(!non_child.signal(true, libc::SIGKILL));
    assert!(!non_child.is_alive(true));
    assert!(non_child.is_reaped());

    // 2. Stale already-reaped child PID: must never signal even if the OS later reuses it.
    let mut child =
        spawn_fake_child(std::process::Command::new("/usr/bin/true").process_group(0)).unwrap();
    let stale_pid = libc::pid_t::try_from(child.id()).unwrap();
    let status = child.wait().unwrap();
    assert!(status.success());

    let stale = macos_spawn::ChildLifecycle::new(stale_pid);
    assert!(!stale.signal(true, libc::SIGKILL));
    assert!(!stale.is_alive(true));
    assert!(stale.is_reaped());
    stale.force_kill_and_start_reap();
    assert!(stale.is_reaped());
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn zombie_leader_stays_unreaped_while_pgrp_descendant_lives_then_reaps_cleanly() {
    use std::os::unix::process::CommandExt;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("leader-with-descendant.py");
    let desc_pid_file = dir.path().join("desc.pid");
    let desc_ready = dir.path().join("desc.ready");
    write_fake_executable(
        &script,
        format!(
            r#"#!/usr/bin/env python3
import os, time
pid = os.fork()
if pid == 0:
    with open({desc_pid:?}, "w") as f:
        f.write(str(os.getpid()))
    with open({desc_ready:?}, "w") as f:
        f.write("ready\n")
    while True:
        time.sleep(0.05)
os._exit(0)
"#,
            desc_pid = desc_pid_file.display().to_string(),
            desc_ready = desc_ready.display().to_string(),
        ),
    );

    let child = spawn_fake_child(fake_script_command(&script).process_group(0)).unwrap();
    let leader_pid = libc::pid_t::try_from(child.id()).unwrap();
    // Transfer reap ownership to ChildLifecycle so std::process::Child never races waitpid.
    std::mem::forget(child);
    let lifecycle = macos_spawn::ChildLifecycle::new(leader_pid);
    struct ReapOnDrop(std::sync::Arc<macos_spawn::ChildLifecycle>);
    impl Drop for ReapOnDrop {
        fn drop(&mut self) {
            self.0.force_kill_and_start_reap();
        }
    }
    let _cleanup = ReapOnDrop(std::sync::Arc::clone(&lifecycle));

    // Wait until descendant is live AND leader has exited into zombie state.
    let wait_start = std::time::Instant::now();
    while !desc_ready.exists() || lifecycle.is_running() {
        assert!(
            wait_start.elapsed() < Duration::from_secs(10),
            "descendant started and leader became zombie"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let desc_pid: libc::pid_t = std::fs::read_to_string(&desc_pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    // While the descendant is alive, `is_alive(true)` must report true AND keep the zombie
    // leader unreaped as our kernel ownership anchor for PGID `leader_pid`.
    assert!(lifecycle.is_alive(true));
    assert!(
        !lifecycle.is_reaped(),
        "leader must stay unreaped while PGID descendant is alive"
    );
    assert!(
        is_child_leader_unreaped(leader_pid as u32),
        "zombie leader must remain kernel-anchored until PGID drains"
    );

    // Now force-kill and drain: reaper kills PGID while leader stays unreaped, then reaps
    // leader only once the descendant has exited.
    lifecycle.force_kill_and_start_reap();
    lifecycle.wait_until_reap_cycle_ends_for_test().await;

    assert!(lifecycle.is_reaped());
    assert!(!lifecycle.is_alive(true));
    assert!(!is_child_leader_unreaped(leader_pid as u32));
    // Descendant must be gone (no leaked child process).
    let desc_check = unsafe { libc::kill(desc_pid, 0) };
    assert!(
        desc_check != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH),
        "descendant {desc_pid} must be dead after ownership-safe PGID drain"
    );
}

#[cfg(unix)]
fn write_mock_embedded_daemon(
    script_path: &Path,
    version: &str,
    embedded: bool,
    log_path: &Path,
    spawn_grandchild_pid_file: Option<&Path>,
) {
    let gc_block = match spawn_grandchild_pid_file {
        Some(pid_file) => format!(
            r#"
import subprocess
gc = subprocess.Popen(["/bin/sleep", "30"])
with open({pid_file:?}, "w") as pf:
    pf.write(str(gc.pid))
    pf.flush()
"#,
            pid_file = pid_file.display().to_string(),
        ),
        None => String::new(),
    };
    let embedded_py = if embedded { "True" } else { "False" };
    write_fake_executable(
        script_path,
        format!(
            r#"#!/usr/bin/env python3
import json, os, socket, sys, threading

LOG_PATH = {log_path:?}

def log(obj):
    with open(LOG_PATH, "a") as f:
        f.write(json.dumps(obj) + "\n")
        f.flush()

log({{"argv": sys.argv[1:]}})
if "--socket" not in sys.argv:
    sys.exit(2)
sock_path = sys.argv[sys.argv.index("--socket") + 1]
{gc_block}
stop_event = threading.Event()
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(16)
srv.settimeout(0.05)

def watch_stdin():
    try:
        sys.stdin.read()
    finally:
        log({{"stdin_eof": True}})
        stop_event.set()

threading.Thread(target=watch_stdin, daemon=True).start()

seen_turns = set()
frame_calls = 0

while not stop_event.is_set():
    try:
        conn, _ = srv.accept()
    except socket.timeout:
        continue
    except OSError:
        break
    with conn:
        data = b""
        while b"\n" not in data:
            chunk = conn.recv(65536)
            if not chunk:
                break
            data += chunk
        if not data:
            continue
        req = json.loads(data.decode("utf-8").strip())
        log({{"req": req}})
        method = req.get("method")
        if method == "metadata":
            resp = {{
                "ok": True,
                "result": {{
                    "driver_version": {version:?},
                    "embedded": {embedded_py},
                    "pid": os.getpid(),
                }},
            }}
        elif method == "call":
            name = req.get("name")
            args = req.get("args") or {{}}
            if name == "list_apps":
                resp = {{
                    "ok": True,
                    "result": {{
                        "content": [{{"type": "text", "text": "ok"}}],
                        "structuredContent": {{"apps": [{{"pid": 42, "name": "Demo", "bundle_id": "com.example.demo"}}]}},
                        "isError": False,
                    }},
                }}
            else:
                resp = {{
                    "ok": True,
                    "result": {{
                        "content": [{{"type": "text", "text": "ok"}}],
                        "structuredContent": {{"echo": name, "args": args, "origin": req.get("observation_origin")}},
                        "isError": False,
                    }},
                }}
        elif method == "turn_ended":
            args = req.get("args") or {{}}
            key = (args.get("session_id"), args.get("turn_id"))
            replay = key in seen_turns
            seen_turns.add(key)
            resp = {{
                "ok": True,
                "result": {{
                    "session_id": args.get("session_id"),
                    "turn_id": args.get("turn_id"),
                    "reason": args.get("reason"),
                    "idempotent_replay": replay,
                    "released_held_inputs": 0 if replay else 1,
                    "released_leases": 0 if replay else 1,
                    "cursor_parked": True,
                    "handles_closed": True,
                }},
            }}
        elif method == "host_cursor_frame":
            frame_calls += 1
            args = req.get("args") or {{}}
            if frame_calls == 2:
                outcome = "not_delivered"
            elif args.get("generation") == 0:
                outcome = "stale"
            else:
                outcome = "applied"
            resp = {{"ok": True, "result": {{"outcome": outcome}}}}
        elif method == "host_cursor_forget":
            resp = {{"ok": True, "result": {{"forgotten": True}}}}
        elif method == "shutdown":
            resp = {{"ok": True, "result": {{"shutdown": True}}}}
            conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
            stop_event.set()
            break
        else:
            resp = {{"ok": False, "error": f"Unknown method: {{method}}", "exit_code": 65}}
        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))

srv.close()
try:
    os.unlink(sock_path)
except FileNotFoundError:
    pass
"#,
            log_path = log_path.display().to_string(),
            version = version,
            embedded_py = embedded_py,
            gc_block = gc_block,
        ),
    );
}

#[cfg(unix)]
#[tokio::test]
async fn embedded_daemon_verifies_metadata_routes_calls_turn_ended_cursor_frames_and_shuts_down() {
    use std::os::unix::fs::PermissionsExt as _;

    // Keep tempdir short under /tmp so the Unix sun_path stays well under 104 bytes on macOS.
    let dir = tempfile::Builder::new()
        .prefix("cua-emb-")
        .tempdir_in("/tmp")
        .unwrap();
    let exe = dir.path().join("mock-daemon.py");
    let log = dir.path().join("daemon.jsonl");
    let state_dir = dir.path().join("cua");
    write_mock_embedded_daemon(&exe, pin::DRIVER_VERSION, true, &log, None);

    let launch = DriverLaunch {
        executable: exe,
        state_dir: state_dir.clone(),
        helper: None,
    };
    let manifest_text =
        manifest::capability_manifest(&[], Some(&["list_apps", "check_permissions"]));
    let driver = CuaDriver::start_with_transport(
        &launch,
        DriverTransport::EmbeddedDaemon,
        &manifest_text,
        DriverCallbacks::default(),
        &[],
    )
    .await
    .expect("embedded daemon starts");

    assert_eq!(driver.transport(), DriverTransport::EmbeddedDaemon);
    assert_eq!(driver.version(), pin::DRIVER_VERSION);
    assert!(driver.is_child_running());
    assert!(!driver.is_connection_lost());

    // Socket parent directory must be strictly 0700.
    let mode = std::fs::metadata(&state_dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);

    // Typed/raw call routes with method="call" and observation_origin="direct".
    let reply = driver
        .call_raw("check_permissions", json!({"probe": true}))
        .await
        .expect("call_raw over embedded daemon");
    assert_eq!(
        reply.structured.as_ref().unwrap()["origin"],
        json!("direct")
    );

    // Envelope call works identically to MCP.
    let env_reply = driver
        .call_envelope(
            "list_apps",
            json!({}),
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await;
    assert_eq!(env_reply.envelope["status"], json!("settled"));
    assert_eq!(
        env_reply.envelope["result"]["structuredContent"]["apps"][0]["pid"],
        json!(42)
    );

    // turn_ended RPC works and replays idempotently.
    let t1 = driver
        .send_turn_ended(
            HOST_CURSOR_SESSION,
            "turn-1",
            TurnEndReason::Stop,
            Duration::from_secs(2),
        )
        .await
        .expect("turn_ended")
        .expect("embedded daemon returns outcome");
    assert!(!t1.idempotent_replay);
    assert_eq!(t1.released_held_inputs, 1);
    assert!(t1.cursor_parked);

    let t1_replay = driver
        .send_turn_ended(
            HOST_CURSOR_SESSION,
            "turn-1",
            TurnEndReason::Stop,
            Duration::from_secs(2),
        )
        .await
        .expect("turn_ended replay")
        .expect("outcome");
    assert!(t1_replay.idempotent_replay);
    assert_eq!(t1_replay.released_held_inputs, 0);

    // Monotonic cursor frames via HostCursorEmitter + host_cursor_forget.
    let mut emitter = super::super::cursor_sync::HostCursorEmitter::new();
    let (f1, o1) = super::super::cursor_sync::emit_host_cursor_frame(
        &driver,
        &mut emitter,
        "t1:win:7",
        100.0,
        200.0,
        true,
        false,
    )
    .await
    .unwrap();
    assert_eq!((f1.epoch, f1.generation, o1), (1, 1, FrameOutcome::Applied));
    assert_eq!(emitter.acked_generation("t1:win:7"), Some((1, 1)));

    // Second call returns NotDelivered from mock -> acked generation must stay (1, 1).
    let (f2, o2) = super::super::cursor_sync::emit_host_cursor_frame(
        &driver,
        &mut emitter,
        "t1:win:7",
        110.0,
        210.0,
        true,
        true,
    )
    .await
    .unwrap();
    assert_eq!(
        (f2.epoch, f2.generation, o2),
        (1, 2, FrameOutcome::NotDelivered)
    );
    assert_eq!(emitter.acked_generation("t1:win:7"), Some((1, 1)));

    // Non-finite coords return NotDelivered without hitting the daemon.
    assert_eq!(
        driver
            .send_host_cursor_frame(&HostCursorFrame {
                epoch: 1,
                generation: 3,
                key: "t1:win:7".into(),
                x: f64::NAN,
                y: 210.0,
                visible: true,
                pressed: false,
                label: None,
                cue: None,
                target_bounds: None,
                tone: None,
            })
            .await,
        FrameOutcome::NotDelivered
    );

    assert!(super::super::cursor_sync::forget_host_cursor(&driver, &mut emitter, "t1:win:7").await);
    assert_eq!(emitter.acked_generation("t1:win:7"), None);

    assert!(driver.shutdown().await, "clean embedded daemon shutdown");
    assert!(!state_dir.join(DAEMON_SOCKET_FILE).exists());

    // Verify spawn CLI flags included serve --embedded --socket <path> --parent-liveness-stdio.
    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let argv = logged[0]["argv"].as_array().unwrap();
    assert_eq!(argv[0], json!("serve"));
    assert!(argv.contains(&json!("--embedded")));
    assert!(argv.contains(&json!("--socket")));
    assert!(argv.contains(&json!("--parent-liveness-stdio")));
}

#[cfg(unix)]
#[tokio::test]
async fn embedded_daemon_fails_closed_on_wrong_version_or_non_embedded_metadata() {
    let dir = tempfile::Builder::new()
        .prefix("cua-emb-bad-")
        .tempdir_in("/tmp")
        .unwrap();
    let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));

    // 1. Wrong version -> CuaError::Version.
    let bad_ver = dir.path().join("bad-ver.py");
    let log1 = dir.path().join("bad-ver.jsonl");
    write_mock_embedded_daemon(&bad_ver, "0.0.1-wrong", true, &log1, None);
    let launch1 = DriverLaunch {
        executable: bad_ver,
        state_dir: dir.path().join("s1"),
        helper: None,
    };
    let err1 = CuaDriver::start_with_transport(
        &launch1,
        DriverTransport::EmbeddedDaemon,
        &manifest_text,
        DriverCallbacks::default(),
        &[],
    )
    .await
    .err()
    .expect("wrong version must fail closed");
    assert!(
        matches!(err1, CuaError::Version { ref got } if got == "0.0.1-wrong"),
        "{err1:?}"
    );

    // 2. embedded == false -> CuaError::Start.
    let non_emb = dir.path().join("non-emb.py");
    let log2 = dir.path().join("non-emb.jsonl");
    write_mock_embedded_daemon(&non_emb, pin::DRIVER_VERSION, false, &log2, None);
    let launch2 = DriverLaunch {
        executable: non_emb,
        state_dir: dir.path().join("s2"),
        helper: None,
    };
    let err2 = CuaDriver::start_with_transport(
        &launch2,
        DriverTransport::EmbeddedDaemon,
        &manifest_text,
        DriverCallbacks::default(),
        &[],
    )
    .await
    .err()
    .expect("non-embedded daemon must fail closed");
    assert!(matches!(err2, CuaError::Start(_)), "{err2:?}");
}

#[cfg(unix)]
#[tokio::test]
async fn embedded_daemon_exits_on_stdin_liveness_eof_and_tears_down_process_group() {
    let dir = tempfile::Builder::new()
        .prefix("cua-emb-eof-")
        .tempdir_in("/tmp")
        .unwrap();
    let exe = dir.path().join("liveness-daemon.py");
    let log = dir.path().join("liveness.jsonl");
    let gc_pid_file = dir.path().join("gc.pid");
    write_mock_embedded_daemon(&exe, pin::DRIVER_VERSION, true, &log, Some(&gc_pid_file));

    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
    let driver = CuaDriver::start_with_transport(
        &launch,
        DriverTransport::EmbeddedDaemon,
        &manifest_text,
        DriverCallbacks::default(),
        &[],
    )
    .await
    .expect("liveness daemon starts");

    let wait_gc = std::time::Instant::now();
    while !gc_pid_file.exists() {
        assert!(wait_gc.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let gc_pid: libc::pid_t = std::fs::read_to_string(&gc_pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 checks grandchild existence.
    assert_eq!(unsafe { libc::kill(gc_pid, 0) }, 0);

    let mut kill = driver.kill_handle();
    assert!(kill.is_alive());
    kill.kill_now_with_grace(Duration::from_millis(150));

    // Dropping/shutting down must confirm both daemon and grandchild are gone.
    let _ = driver.shutdown().await;
    let wait_dead = std::time::Instant::now();
    while unsafe { libc::kill(gc_pid, 0) } == 0 {
        assert!(
            wait_dead.elapsed() < Duration::from_secs(5),
            "grandchild {gc_pid} in direct embedded daemon process group must be terminated"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let contents = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        contents.contains("\"stdin_eof\": true") || !kill.is_alive(),
        "parent-liveness stdin close or process group kill must stop daemon"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn mcp_stdio_driver_falls_back_cleanly_for_turn_ended_and_cursor_rpcs() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("fake-mcp-direct.py");
    let version = pin::DRIVER_VERSION;
    write_fake_executable(
        &exe,
        format!(
            r#"#!/usr/bin/env python3
import json, sys
for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        sys.stdout.write(json.dumps({{
            "jsonrpc": "2.0",
            "id": msg.get("id"),
            "result": {{
                "protocolVersion": "2025-03-26",
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}) + "\n")
        sys.stdout.flush()
"#
        ),
    );
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
    let driver = CuaDriver::start(&launch, &manifest_text)
        .await
        .expect("mcp stdio starts");
    assert_eq!(driver.transport(), DriverTransport::McpStdio);
    assert_eq!(
        driver
            .send_turn_ended(
                HOST_CURSOR_SESSION,
                "turn-1",
                TurnEndReason::Stop,
                Duration::from_secs(1),
            )
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        driver
            .send_host_cursor_frame(&HostCursorFrame {
                epoch: 1,
                generation: 1,
                key: "t1:win:7".into(),
                x: 10.0,
                y: 20.0,
                visible: true,
                pressed: false,
                label: None,
                cue: None,
                target_bounds: None,
                tone: None,
            })
            .await,
        FrameOutcome::NotDelivered
    );
    assert!(!driver.send_host_cursor_forget("t1:win:7").await);
    driver.shutdown().await;
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn windows_named_pipe_mock_daemon_handles_metadata_call_turn_ended_and_cursor_frames() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::windows::named_pipe::ServerOptions;

    let dir = tempfile::tempdir().unwrap();
    let endpoint = prepare_daemon_endpoint(dir.path()).unwrap();
    assert!(endpoint.starts_with(r"\\.\pipe\cua-driver-host-"));

    let server_ep = endpoint.clone();
    let server_task = tokio::spawn(async move {
        let mut first = true;
        for _ in 0..5 {
            let mut opts = ServerOptions::new();
            opts.reject_remote_clients(true);
            if first {
                opts.first_pipe_instance(true);
                first = false;
            }
            let server = opts.create(&server_ep).unwrap();
            server.connect().await.unwrap();
            let mut reader = BufReader::new(server);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            let req: DaemonRequest = serde_json::from_str(line.trim_end()).unwrap();
            let resp = match req.method.as_str() {
                "metadata" => DaemonResponse {
                    ok: true,
                    result: Some(json!({
                        "driver_version": pin::DRIVER_VERSION,
                        "embedded": true,
                        "pid": std::process::id(),
                    })),
                    error: None,
                    exit_code: None,
                },
                "call" => DaemonResponse {
                    ok: true,
                    result: Some(json!({
                        "content": [{"type": "text", "text": "ok"}],
                        "structuredContent": {"origin": req.observation_origin},
                        "isError": false,
                    })),
                    error: None,
                    exit_code: None,
                },
                "turn_ended" => DaemonResponse {
                    ok: true,
                    result: Some(json!({
                        "session_id": HOST_CURSOR_SESSION,
                        "turn_id": "turn-win",
                        "reason": "interrupt",
                        "idempotent_replay": false,
                        "released_held_inputs": 1,
                        "released_leases": 0,
                        "cursor_parked": true,
                        "handles_closed": true,
                    })),
                    error: None,
                    exit_code: None,
                },
                "host_cursor_frame" => DaemonResponse {
                    ok: true,
                    result: Some(json!({"outcome": "applied"})),
                    error: None,
                    exit_code: None,
                },
                "host_cursor_forget" => DaemonResponse {
                    ok: true,
                    result: Some(json!({"forgotten": true})),
                    error: None,
                    exit_code: None,
                },
                other => DaemonResponse {
                    ok: false,
                    result: None,
                    error: Some(format!("unexpected method: {other}")),
                    exit_code: Some(65),
                },
            };
            let wire = serde_json::to_string(&resp).unwrap() + "\n";
            reader.get_mut().write_all(wire.as_bytes()).await.unwrap();
            reader.get_mut().flush().await.unwrap();
        }
    });

    tokio::time::sleep(Duration::from_millis(30)).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let meta = daemon_exchange_raw(
        &endpoint,
        &DaemonRequest {
            method: "metadata".into(),
            name: None,
            args: None,
            session_id: None,
            observation_origin: Some(DaemonObservationOrigin::Direct),
        },
        deadline,
    )
    .await
    .unwrap();
    assert!(meta.ok);
    assert_eq!(meta.result.unwrap()["driver_version"], pin::DRIVER_VERSION);

    let call = daemon_exchange_raw(
        &endpoint,
        &DaemonRequest {
            method: "call".into(),
            name: Some("check_permissions".into()),
            args: Some(json!({})),
            session_id: Some(HOST_CURSOR_SESSION.into()),
            observation_origin: Some(DaemonObservationOrigin::Direct),
        },
        deadline,
    )
    .await
    .unwrap();
    assert_eq!(
        call.result.unwrap()["structuredContent"]["origin"],
        json!("direct")
    );

    let te = daemon_exchange_raw(
        &endpoint,
        &DaemonRequest {
            method: "turn_ended".into(),
            name: None,
            args: Some(json!({
                "session_id": HOST_CURSOR_SESSION,
                "turn_id": "turn-win",
                "reason": "interrupt",
            })),
            session_id: Some(HOST_CURSOR_SESSION.into()),
            observation_origin: Some(DaemonObservationOrigin::Direct),
        },
        deadline,
    )
    .await
    .unwrap();
    assert!(te.ok);

    let cf = daemon_exchange_raw(
        &endpoint,
        &DaemonRequest {
            method: "host_cursor_frame".into(),
            name: None,
            args: Some(
                serde_json::to_value(HostCursorFrame {
                    epoch: 1,
                    generation: 1,
                    key: "t1:win:1".into(),
                    x: 50.0,
                    y: 60.0,
                    visible: true,
                    pressed: false,
                    label: None,
                    cue: None,
                    target_bounds: None,
                    tone: None,
                })
                .unwrap(),
            ),
            session_id: Some("t1:win:1".into()),
            observation_origin: Some(DaemonObservationOrigin::Direct),
        },
        deadline,
    )
    .await
    .unwrap();
    assert_eq!(cf.result.unwrap()["outcome"], json!("applied"));

    let forget = daemon_exchange_raw(
        &endpoint,
        &DaemonRequest {
            method: "host_cursor_forget".into(),
            name: None,
            args: Some(json!({"key": "t1:win:1"})),
            session_id: Some("t1:win:1".into()),
            observation_origin: Some(DaemonObservationOrigin::Direct),
        },
        deadline,
    )
    .await
    .unwrap();
    assert!(forget.ok);

    server_task.await.unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn windows_job_object_terminates_child_and_grandchild_and_tracks_exit_code() {
    let mut child = tokio::process::Command::new("cmd.exe")
        .args(["/C", "ping -n 30 127.0.0.1 >NUL"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn Windows child");
    let liveness = std::sync::Arc::new(std::sync::Mutex::new(child.stdin.take()));
    let lifecycle = win_process::WinChildLifecycle::attach_raw_handle(
        child.raw_handle().expect("raw handle"),
        liveness,
        None,
    )
    .expect("attach to Job Object");
    assert!(lifecycle.is_alive());

    let (abort_tx, _) = tokio::sync::watch::channel(false);
    let mut kill = DriverKillHandle {
        cancel_token: None,
        pid: child.id(),
        is_process_group: false,
        win_lifecycle: Some(lifecycle.clone()),
        daemon_liveness_stdin: None,
        daemon_endpoint: None,
        abort_tx,
        overlay_tx: None,
        shared_session_handle: None,
    };
    assert!(kill.is_alive());
    kill.kill_now_with_grace(Duration::from_millis(50));

    let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .expect("Job Object terminates child and grandchild promptly")
        .expect("wait status");
    assert!(!status.success());
    assert!(!kill.is_alive());
    assert!(!lifecycle.is_alive());
}

/// A driver whose own process exits while a process it started (a UI Automation helper) still
/// runs in its Job Object is not stopped: liveness counts the whole job, and a stop terminates
/// the survivors instead of reporting the stop as confirmed.
#[cfg(windows)]
#[tokio::test]
async fn windows_job_liveness_counts_descendants_that_outlive_the_driver() {
    let mut child = tokio::process::Command::new("cmd.exe");
    child
        .raw_arg("/C ping -n 2 127.0.0.1 >NUL & start /B ping -n 60 127.0.0.1 >NUL")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = child.spawn().expect("spawn Windows child");
    let liveness = std::sync::Arc::new(std::sync::Mutex::new(child.stdin.take()));
    let lifecycle = win_process::WinChildLifecycle::attach_raw_handle(
        child.raw_handle().expect("raw handle"),
        liveness,
        None,
    )
    .expect("attach to Job Object");

    // The driver process exiting is the proof that its descendant was started.
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("driver process exits after starting its descendant")
        .expect("wait status");
    assert!(status.success());
    assert!(!lifecycle.is_leader_running());
    assert!(
        lifecycle.is_alive(),
        "a descendant still running in the Job Object keeps the driver alive"
    );

    let (abort_tx, _) = tokio::sync::watch::channel(false);
    let mut kill = DriverKillHandle {
        cancel_token: None,
        pid: child.id(),
        is_process_group: false,
        win_lifecycle: Some(lifecycle.clone()),
        daemon_liveness_stdin: None,
        daemon_endpoint: None,
        abort_tx,
        overlay_tx: None,
        shared_session_handle: None,
    };
    assert!(kill.is_alive());
    kill.kill_now_with_grace(Duration::from_millis(50));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while kill.is_alive() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !kill.is_alive(),
        "the stop terminates the descendant left in the Job Object"
    );
}

/// The Windows stdio start: a driver started suspended runs only once it is resumed inside its
/// job, so a process it starts at once (its UI Automation helper) is in the job too and dies with
/// it. A resume names this driver's own process only.
#[cfg(windows)]
#[tokio::test]
async fn windows_suspended_driver_runs_only_after_its_resume_with_its_descendants_in_the_job() {
    let mut child = tokio::process::Command::new("cmd.exe");
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window_with(
        &mut child,
        goat2_engine_api::spawn_guard::CREATE_SUSPENDED,
    );
    child
        .raw_arg("/C start /B ping -n 60 127.0.0.1 >NUL & exit 7")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = child.spawn().expect("spawn suspended Windows child");
    let pid = child.id().expect("child pid");
    let lifecycle = win_process::WinChildLifecycle::attach_pid(
        pid,
        std::sync::Arc::new(std::sync::Mutex::new(None)),
        None,
    )
    .expect("attach to Job Object");
    // Bounded negative check: a suspended driver does not run, so it does not exit.
    assert!(
        tokio::time::timeout(Duration::from_millis(500), child.wait())
            .await
            .is_err(),
        "the driver ran before its resume"
    );
    assert!(
        lifecycle.resume_suspended(pid.wrapping_add(4)).is_err(),
        "a resume of another process id is refused"
    );
    lifecycle
        .resume_suspended(pid)
        .expect("resume the driver inside its job");
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("the resumed driver exits after starting its descendant")
        .expect("wait status");
    assert_eq!(status.code(), Some(7));
    assert!(
        lifecycle.is_alive(),
        "the descendant the driver started at once runs inside the job"
    );
    lifecycle.terminate_job();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while lifecycle.is_alive() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!lifecycle.is_alive(), "the job took the descendant along");
}

/// Exit code 259 is also STILL_ACTIVE: a driver that exits with it must still read as exited.
#[cfg(windows)]
#[tokio::test]
async fn windows_driver_exiting_with_code_259_reads_as_exited() {
    let mut child = tokio::process::Command::new("cmd.exe");
    child
        .raw_arg("/C exit 259")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = child.spawn().expect("spawn Windows child");
    let liveness = std::sync::Arc::new(std::sync::Mutex::new(child.stdin.take()));
    let lifecycle = win_process::WinChildLifecycle::attach_raw_handle(
        child.raw_handle().expect("raw handle"),
        liveness,
        None,
    )
    .expect("attach to Job Object");
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("driver process exits")
        .expect("wait status");
    assert_eq!(status.code(), Some(259));
    assert!(!lifecycle.is_leader_running());
    assert!(!lifecycle.is_alive());
}

/// Drivers up to 0.86 leave native Wayland off when the variable is unset, later ones turn it on for most compositors.
/// So a Wayland session always gets goat2's own choice, the one the preflight checks the display socket for.
#[test]
fn a_wayland_session_always_names_the_backend_goat2_chose() {
    let wayland = ("WAYLAND_DISPLAY", "wayland-0");
    let x11 = ("DISPLAY", ":0");
    let gnome = ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME");
    let switch = |value| ("CUA_DRIVER_RS_ENABLE_WAYLAND", value);
    for (session, gnome_shell, winrects, chosen) in [
        // Pure Wayland is native.
        (&[wayland][..], None, None, &["1"][..]),
        (&[wayland, gnome], Some(49), None, &["1"]),
        (&[wayland, switch(" ")], None, None, &["1"]),
        // GNOME 50+ is native only when winrects@cua is known to be absent.
        (&[wayland, gnome], Some(50), Some(false), &["1"]),
        (&[wayland, gnome], Some(50), Some(true), &["0"]),
        (&[wayland, gnome], Some(50), None, &["0"]),
        // With an X server beside it, goat2 uses that.
        (&[wayland, x11], None, None, &["0"]),
        (&[wayland, x11, gnome], Some(49), Some(true), &["0"]),
        // What the person set stays.
        (&[wayland, switch("0")], None, None, &["0"]),
        (&[wayland, x11, switch("1")], None, None, &["1"]),
        // No Wayland session, nothing to choose.
        (&[x11], None, None, &[]),
        (&[], None, None, &[]),
    ] {
        let mut env: Vec<(String, String)> = session
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        apply_linux_wayland_env(&mut env, gnome_shell, winrects);
        let named: Vec<&str> = env
            .iter()
            .filter(|(k, _)| k == "CUA_DRIVER_RS_ENABLE_WAYLAND")
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(named, chosen, "{session:?} {gnome_shell:?} {winrects:?}");
    }
}

#[test]
fn passed_env_includes_userprofile_and_xdg_cache_and_data_dirs() {
    for key in [
        "USERPROFILE",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "XDG_DATA_DIRS",
        "CUA_DRIVER_RS_ENABLE_WAYLAND",
    ] {
        assert!(PASSED_ENV.contains(&key), "PASSED_ENV missing {key}");
    }
    for key in ["XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_DIRS"] {
        assert!(
            LINUX_SYSTEMD_HYDRATED_ENV.contains(&key),
            "LINUX_SYSTEMD_HYDRATED_ENV missing {key}"
        );
    }
}

#[cfg(unix)]
#[test]
fn prepare_unix_daemon_endpoint_falls_back_when_sun_path_exceeds_limit() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let long_state = dir
        .path()
        .join("a".repeat(45))
        .join("b".repeat(45))
        .join("c".repeat(45));
    let rt_dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(rt_dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();

    let primary_len = long_state
        .join(DAEMON_SOCKET_FILE)
        .as_os_str()
        .as_bytes()
        .len();
    assert!(primary_len >= UNIX_SUN_PATH_LIMIT);

    let ep = prepare_unix_daemon_endpoint_with_runtime(&long_state, Some(rt_dir.path()))
        .expect("should fall back to XDG_RUNTIME_DIR or /tmp");
    assert!(
        ep.len() < UNIX_SUN_PATH_LIMIT,
        "fallback endpoint must fit sun_path: {ep}"
    );
    assert!(ep.ends_with(".sock"), "{ep}");

    // Without XDG_RUNTIME_DIR, falls back cleanly to /tmp/goat2-cua-<uid>/s-<hash>.sock.
    let ep_tmp =
        prepare_unix_daemon_endpoint_with_runtime(&long_state, None).expect("tmp fallback");
    assert!(ep_tmp.len() < UNIX_SUN_PATH_LIMIT, "{ep_tmp}");
    assert!(ep_tmp.starts_with("/tmp/goat2-cua-"), "{ep_tmp}");
}

#[cfg(unix)]
#[tokio::test]
async fn shared_helper_session_driver_tracks_liveness_and_stops_on_kill_now() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("fake-shared-mcp-service");
    let sock_path = dir.path().join("shared-mcp.sock");
    let stop_log = dir.path().join("stopped.log");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let driver_ver = pin::DRIVER_VERSION;

    write_fake_executable(
        &exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, socket, subprocess, sys, threading

sock_path = {sock_path:?}
stop_log = {stop_log:?}
bundle_id = {bundle_id:?}
driver_ver = {driver_ver:?}
try:
    os.unlink(sock_path)
except FileNotFoundError:
    pass

srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(16)

launch_tok = "shared-launch-token-0123456789abcdef"
sessions = {{}}
conns = {{}}

def serve_mcp(conn, sid):
    buf = b""
    while True:
        try:
            chunk = conn.recv(4096)
        except OSError:
            break
        if not chunk:
            break
        buf += chunk
        while b"\n" in buf:
            line, buf = buf.split(b"\n", 1)
            line = line.strip()
            if not line:
                continue
            try:
                msg = json.loads(line.decode())
            except Exception:
                continue
            method = msg.get("method")
            rid = msg.get("id")
            if method == "initialize" and rid is not None:
                reply = {{
                    "jsonrpc": "2.0",
                    "id": rid,
                    "result": {{
                        "protocolVersion": msg.get("params", {{}}).get("protocolVersion", "2024-11-05"),
                        "capabilities": {{"tools": {{}}}},
                        "serverInfo": {{"name": "cua-driver", "version": driver_ver}},
                    }},
                }}
                conn.sendall((json.dumps(reply) + "\n").encode())
    try:
        conn.close()
    except OSError:
        pass

def accept_loop():
    while True:
        try:
            conn, _ = srv.accept()
        except OSError:
            break
        conn.sendall((json.dumps({{"type": "challenge", "protocol": 1}}) + "\n").encode())
        raw = b""
        while not raw.endswith(b"\n"):
            ch = conn.recv(1)
            if not ch:
                break
            raw += ch
        if not raw:
            conn.close()
            continue
        req = json.loads(raw.decode())
        sid = req.get("session")
        ch_name = req.get("channel")
        if req.get("launch") == launch_tok and sid in sessions and sessions[sid]["token"] == req.get("token"):
            # Report a grandchild PID (sleep child) that is NOT a direct child of goat2-host!
            gp = sessions[sid]["driver_pid"]
            reply = {{
                "type": "attached",
                "channel": ch_name,
                "servicePid": os.getpid(),
                "driverPid": gp,
                "generation": 1,
                "bundleId": bundle_id,
            }}
            conn.sendall((json.dumps(reply) + "\n").encode())
            if ch_name == "mcp":
                conns[sid] = conn
                threading.Thread(target=serve_mcp, args=(conn, sid), daemon=True).start()
            else:
                # Keep overlay socket open until session stops.
                pass
        else:
            conn.sendall((json.dumps({{"type": "refused", "reason": "unauthorized"}}) + "\n").encode())
            conn.close()

threading.Thread(target=accept_loop, daemon=True).start()

sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": bundle_id, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()

for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    method = req["method"]
    params = req.get("params") or {{}}
    if method == "openSession":
        sid = params["sessionId"]
        gp = subprocess.Popen(["/bin/sleep", "30"])
        sessions[sid] = {{"token": params["token"], "driver_pid": gp.pid, "proc": gp}}
        res = {{"sessionId": sid, "socketPath": sock_path, "servicePid": os.getpid(), "launch": launch_tok}}
        sys.stdout.write(json.dumps({{"id": rid, "result": res}}) + "\n")
    elif method == "stopSession":
        sid = params.get("sessionId")
        info = sessions.get(sid)
        stopped = info is not None
        if info is not None:
            with open(stop_log, "a") as f:
                f.write(sid + "\n")
                f.flush()
            try:
                info["proc"].terminate()
            except OSError:
                pass
            c = conns.pop(sid, None)
            if c is not None:
                try:
                    c.close()
                except OSError:
                    pass
        sys.stdout.write(json.dumps({{"id": rid, "result": {{"stopped": stopped}}}}) + "\n")
    elif method == "closeSession":
        sid = params.get("sessionId")
        info = sessions.pop(sid, None)
        if info is not None:
            try:
                info["proc"].terminate()
                info["proc"].wait(timeout=1)
            except Exception:
                pass
        sys.stdout.write(json.dumps({{"id": rid, "result": {{}}}}) + "\n")
    sys.stdout.flush()
srv.close()
"#,
            sock_path = sock_path.display().to_string(),
            stop_log = stop_log.display().to_string(),
        ),
    );

    let helper = HelperApp {
        app: dir.path().join("FakeShared.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let manager = super::super::helper::HelperServiceManager::new();
    let launch_a = DriverLaunch::through(helper.clone(), dir.path().join("state-a"));
    let launch_b = DriverLaunch::through(helper, dir.path().join("state-b"));
    let manifest_text =
        super::super::manifest::capability_manifest(&[], Some(&["check_permissions"]));

    let driver_a = CuaDriver::start_shared_helper_session(
        &launch_a,
        &manifest_text,
        DriverCallbacks::default(),
        &[],
        &manager,
    )
    .await
    .expect("start shared session A");
    let driver_b = CuaDriver::start_shared_helper_session(
        &launch_b,
        &manifest_text,
        DriverCallbacks::default(),
        &[],
        &manager,
    )
    .await
    .expect("start shared session B");

    // C-Gate P1: Shared-session driver with grandchild PID MUST report live (not ECHILD!).
    assert!(
        driver_a.is_child_running(),
        "shared session A must report is_child_running == true"
    );
    assert!(
        !driver_a.is_connection_lost(),
        "shared session A must report is_connection_lost == false"
    );
    assert!(driver_b.is_child_running());
    assert!(!driver_b.is_connection_lost());

    let mut kill_a = driver_a.kill_handle();
    assert!(kill_a.is_alive(), "kill_handle.is_alive() must be true");

    // C-Gate P1: Emergency stop (`kill_now`) stops ONLY session A via `stopSession` while
    // leaving sibling session B live on the same shared service!
    kill_a.kill_now();
    assert!(!kill_a.is_alive(), "kill_handle.is_alive() must flip false");
    assert!(
        !driver_a.is_child_running(),
        "driver A is_child_running must flip false"
    );
    assert!(
        driver_a.is_connection_lost(),
        "driver A is_connection_lost must flip true"
    );

    let wait_stop = tokio::time::Instant::now() + Duration::from_secs(5);
    while !stop_log.exists()
        || std::fs::read_to_string(&stop_log)
            .unwrap_or_default()
            .trim()
            .is_empty()
    {
        assert!(
            tokio::time::Instant::now() < wait_stop,
            "shared helper service did not receive stopSession after kill_now()"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Sibling session B remains completely unaffected on the shared helper service!
    assert!(driver_b.is_child_running());
    assert!(!driver_b.is_connection_lost());
    assert_eq!(manager.active_claims(bundle_id).await, 2);

    driver_a.shutdown().await;
    assert_eq!(manager.active_claims(bundle_id).await, 1);
    driver_b.shutdown().await;
    assert_eq!(manager.active_claims(bundle_id).await, 0);
}

#[cfg(unix)]
#[tokio::test]
async fn mcp_stdio_shutdown_escalates_to_sigkill_when_child_ignores_eof_and_sigterm() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::Builder::new()
        .prefix("cua-shutdown-sigkill-")
        .tempdir_in("/tmp")
        .unwrap();
    let ready = dir.path().join("ready");
    let exe = dir.path().join("wedged-mcp-driver");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, signal, sys, time
signal.signal(signal.SIGTERM, signal.SIG_IGN)
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        open({ready:?}, "w").write(str(os.getpid()))
        send({{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": "2025-03-26",
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {ver:?}}}
            }}
        }})
    elif method == "tools/list":
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{"tools": []}}}})
# Simulate hung Tokio blocking thread keeping process alive after stdin EOF until SIGKILL.
time.sleep(30)
"#,
        ready = ready.display().to_string(),
        ver = pin::DRIVER_VERSION,
    );
    std::fs::write(&exe, script).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let manifest = manifest::capability_manifest(&[], None);
    let driver = CuaDriver::start_with_transport_and_phase(
        &launch,
        DriverTransport::McpStdio,
        &manifest,
        DriverCallbacks::default(),
        &[],
        None,
    )
    .await
    .expect("start wedged mcp driver");

    assert!(ready.exists(), "fake driver must have recorded readiness");
    let kill = driver.kill_handle();
    assert!(
        kill.has_process_handle(),
        "direct stdio driver has an OS process handle"
    );
    assert!(kill.is_alive(), "driver must be alive before shutdown");
    let confirmed = tokio::time::timeout(Duration::from_secs(4), driver.shutdown())
        .await
        .expect("shutdown must not hang waiting on stuck stdin EOF / SIGTERM");
    assert!(
        confirmed,
        "shutdown must return true after SIGKILL confirms child exit"
    );
    assert!(
        !kill.is_alive(),
        "wedged driver process must be dead and reaped after shutdown"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn shared_helper_session_requires_cancel_ok_and_does_not_bypass_unconfirmed_stop_fence() {
    let dir = tempfile::Builder::new()
        .prefix("cua-shared-fence-")
        .tempdir_in("/tmp")
        .unwrap();
    let sock_path = dir.path().join("svc.sock");
    let exe = dir.path().join("fake-shared-stall-helper");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    write_fake_executable(
        &exe,
        format!(
            r#"#!/usr/bin/env python3
import json, os, socket, subprocess, sys, threading, time
sock_path = {sock_path:?}
bundle_id = "si.goat.goat2.dev.computer-use"
launch_tok = "launch-stall-1"
sessions = {{}}

def serve_mcp(conn, sid):
    buf = b""
    try:
        while True:
            chunk = conn.recv(4096)
            if not chunk:
                # Hold socket/session without clean teardown if client dropped.
                time.sleep(5)
                break
            buf += chunk
            while b"\n" in buf:
                raw, buf = buf.split(b"\n", 1)
                if not raw.strip():
                    continue
                msg = json.loads(raw.decode())
                m = msg.get("method")
                rid = msg.get("id")
                if m == "initialize":
                    resp = {{"jsonrpc": "2.0", "id": rid, "result": {{
                        "protocolVersion": "2024-11-05",
                        "capabilities": {{"tools": {{}}}},
                        "serverInfo": {{"name": "cua-driver", "version": "{ver}"}},
                    }}}}
                    conn.sendall((json.dumps(resp) + "\n").encode())
                elif m == "tools/list":
                    resp = {{"jsonrpc": "2.0", "id": rid, "result": {{"tools": []}}}}
                    conn.sendall((json.dumps(resp) + "\n").encode())
    except OSError:
        pass

srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(8)

def accept_loop():
    while True:
        try:
            conn, _ = srv.accept()
        except OSError:
            break
        conn.sendall((json.dumps({{"type": "challenge", "protocol": 1}}) + "\n").encode())
        raw = b""
        while not raw.endswith(b"\n"):
            ch = conn.recv(1)
            if not ch:
                break
            raw += ch
        if not raw:
            conn.close()
            continue
        req = json.loads(raw.decode())
        sid = req.get("session")
        ch_name = req.get("channel")
        if req.get("launch") == launch_tok and sid in sessions and sessions[sid]["token"] == req.get("token"):
            gp = sessions[sid]["driver_pid"]
            reply = {{
                "type": "attached",
                "channel": ch_name,
                "servicePid": os.getpid(),
                "driverPid": gp,
                "generation": 1,
                "bundleId": bundle_id,
            }}
            conn.sendall((json.dumps(reply) + "\n").encode())
            if ch_name == "mcp":
                threading.Thread(target=serve_mcp, args=(conn, sid), daemon=True).start()
        else:
            conn.close()

threading.Thread(target=accept_loop, daemon=True).start()
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": bundle_id, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()

for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    method = req["method"]
    params = req.get("params") or {{}}
    if method == "openSession":
        sid = params["sessionId"]
        gp = subprocess.Popen(["/bin/sleep", "30"])
        sessions[sid] = {{"token": params["token"], "driver_pid": gp.pid, "proc": gp}}
        res = {{"sessionId": sid, "socketPath": sock_path, "servicePid": os.getpid(), "launch": launch_tok}}
        sys.stdout.write(json.dumps({{"id": rid, "result": res}}) + "\n")
    elif method == "closeSession":
        sid = params.get("sessionId")
        info = sessions.pop(sid, None)
        if info is not None:
            try:
                info["proc"].terminate()
                info["proc"].wait(timeout=1)
            except Exception:
                pass
        sys.stdout.write(json.dumps({{"id": rid, "result": {{}}}}) + "\n")
    sys.stdout.flush()
srv.close()
"#,
            sock_path = sock_path.display().to_string(),
            ver = pin::DRIVER_VERSION,
        ),
    );

    let helper = HelperApp {
        app: dir.path().join("FakeSharedStall.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let manager = super::super::helper::HelperServiceManager::new();
    let launch_a = DriverLaunch::through(helper.clone(), dir.path().join("state-a"));
    let launch_b = DriverLaunch::through(helper, dir.path().join("state-b"));
    let manifest_text =
        super::super::manifest::capability_manifest(&[], Some(&["check_permissions"]));

    let driver_a = CuaDriver::start_shared_helper_session(
        &launch_a,
        &manifest_text,
        DriverCallbacks::default(),
        &[],
        &manager,
    )
    .await
    .expect("start shared session A");
    let driver_b = CuaDriver::start_shared_helper_session(
        &launch_b,
        &manifest_text,
        DriverCallbacks::default(),
        &[],
        &manager,
    )
    .await
    .expect("start shared session B");

    let kill_a = driver_a.kill_handle();
    // P1 invariant: shared helper sessions must NEVER report a directly-owned process handle
    // (even when `driver_pid` is populated) so `shutdown()` cannot bypass `cancel_ok`.
    assert!(
        !kill_a.has_process_handle(),
        "shared helper session must not claim a directly-owned OS process handle"
    );
    assert!(kill_a.is_alive());

    assert!(driver_a.shutdown().await, "clean shared session A shutdown");
    assert!(driver_b.shutdown().await, "clean shared session B shutdown");
}

/// The production manifest allows the host-only `type_secret` (so the driver admits the host's
/// own secret fill), yet neither agent call path sends it: both refuse before anything reaches
/// the driver, while an ordinary allowed tool still goes through.
#[cfg(unix)]
#[tokio::test]
async fn host_only_type_secret_is_in_the_manifest_but_refused_on_agent_paths() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::Builder::new()
        .prefix("cua-host-only-")
        .tempdir_in("/tmp")
        .unwrap();
    let calls = dir.path().join("calls.log");
    let exe = dir.path().join("host-only-mcp-driver");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, sys
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{
            "protocolVersion": "2025-03-26",
            "capabilities": {{"tools": {{}}}},
            "serverInfo": {{"name": "cua-driver", "version": {ver:?}}}
        }}}})
    elif method == "tools/list":
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{"tools": []}}}})
    elif method == "tools/call":
        name = msg.get("params", {{}}).get("name")
        with open({calls:?}, "a") as f:
            f.write(str(name) + "\n")
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{
            "content": [{{"type": "text", "text": "ok"}}],
            "structuredContent": {{"ok": True}},
            "isError": False
        }}}})
"#,
        calls = calls.display().to_string(),
        ver = pin::DRIVER_VERSION,
    );
    std::fs::write(&exe, script).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let manifest_text = manifest::capability_manifest(&[], None);
    assert!(manifest::manifest_allows_tool(
        &manifest_text,
        "type_secret"
    ));
    let driver = CuaDriver::start_with_transport_and_phase(
        &launch,
        DriverTransport::McpStdio,
        &manifest_text,
        DriverCallbacks::default(),
        &[],
        None,
    )
    .await
    .expect("start fake mcp driver");

    let raw = driver
        .call_raw(
            "type_secret",
            json!({"text": "CANARY-AGENT-PATH", "host_authority": "x".repeat(40)}),
        )
        .await;
    assert!(
        matches!(raw, Err(CuaError::NotAllowed { ref tool }) if tool == "type_secret"),
        "{raw:?}"
    );
    let envelope = driver
        .call_envelope(
            "type_secret",
            json!({"text": "CANARY-AGENT-PATH", "host_authority": "x".repeat(40)}),
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await;
    assert_eq!(envelope.envelope["status"], json!("not_started"));
    assert_eq!(
        envelope.envelope["result"]["structuredContent"]["detail"],
        json!("outside_manifest")
    );
    driver
        .call_raw("check_permissions", json!({}))
        .await
        .expect("an allowed tool still reaches the driver");

    let sent = std::fs::read_to_string(&calls).unwrap();
    assert_eq!(sent.lines().collect::<Vec<_>>(), ["check_permissions"]);
    driver.shutdown().await;
}
#[test]
fn bundled_helper_fits_only_its_apps_channel_and_team() {
    use crate::cua::permissions::{CodeSignatureInfo, GOAT_DEVELOPER_ID_TEAM};
    let sig = |bundle_id: &str, team: Option<&str>| CodeSignatureInfo {
        bundle_id: bundle_id.into(),
        cdhash: "abc123".into(),
        team_id: team.map(str::to_owned),
    };
    let dev_helper = |team| sig("si.goat.goat2.dev.computer-use", team);
    let maintainer_app = sig("si.goat.goat2.dev", Some("MAINT12345"));
    assert!(super::bundled_helper_fits_app(
        Some(&maintainer_app),
        &dev_helper(Some("MAINT12345"))
    ));
    assert!(!super::bundled_helper_fits_app(
        Some(&maintainer_app),
        &dev_helper(Some("OTHER67890"))
    ));
    assert!(!super::bundled_helper_fits_app(
        Some(&maintainer_app),
        &dev_helper(None)
    ));
    // Same team, wrong channel: a Dev app never runs a Nightly helper.
    let nightly_helper = sig("si.goat.goat2.nightly.computer-use", Some("MAINT12345"));
    assert!(!super::bundled_helper_fits_app(
        Some(&maintainer_app),
        &nightly_helper
    ));
    // An ad-hoc Dev app takes an ad-hoc or a team-signed Dev helper.
    let adhoc_app = sig("si.goat.goat2.dev", None);
    assert!(super::bundled_helper_fits_app(
        Some(&adhoc_app),
        &dev_helper(None)
    ));
    assert!(super::bundled_helper_fits_app(
        Some(&adhoc_app),
        &dev_helper(Some("MAINT12345"))
    ));
    // An app whose own signature did not verify (altered or unsigned) vouches for no helper at all.
    assert!(!super::bundled_helper_fits_app(
        None,
        &dev_helper(Some("MAINT12345"))
    ));
    assert!(!super::bundled_helper_fits_app(None, &dev_helper(None)));
    let release_helper = sig("si.goat.goat2.computer-use", Some(GOAT_DEVELOPER_ID_TEAM));
    assert!(!super::bundled_helper_fits_app(None, &release_helper));
    let release_app = sig("si.goat.goat2", Some(GOAT_DEVELOPER_ID_TEAM));
    assert!(super::bundled_helper_fits_app(
        Some(&release_app),
        &release_helper
    ));
}

#[test]
fn driver_launch_forwards_isolated_sessions_only_when_opted_in_and_tracks_manifest_sha256() {
    let dir = tempfile::tempdir().unwrap();
    let launch = DriverLaunch {
        executable: dir.path().join("cua-driver"),
        state_dir: dir.path().join("state"),
        helper: None,
    };
    let map = |env: Vec<(String, String)>| -> std::collections::HashMap<String, String> {
        env.into_iter().collect()
    };

    // Unset or falsy -> never forwarded.
    assert!(!map(launch.environment(Vec::new())).contains_key(DRIVER_ENABLE_ISOLATED_SESSIONS_ENV));
    assert!(
        !map(launch.environment(vec![(
            DRIVER_ENABLE_ISOLATED_SESSIONS_ENV.into(),
            "0".into()
        )]))
        .contains_key(DRIVER_ENABLE_ISOLATED_SESSIONS_ENV)
    );

    // Truthy in host env or extra env -> normalized to "1".
    assert_eq!(
        map(launch.environment(vec![(
            DRIVER_ENABLE_ISOLATED_SESSIONS_ENV.into(),
            "true".into()
        )]))
        .get(DRIVER_ENABLE_ISOLATED_SESSIONS_ENV)
        .map(String::as_str),
        Some("1")
    );
    assert_eq!(
        map(launch.environment_with_extra(
            Vec::new(),
            &[(DRIVER_ENABLE_ISOLATED_SESSIONS_ENV.into(), "1".into())]
        ))
        .get(DRIVER_ENABLE_ISOLATED_SESSIONS_ENV)
        .map(String::as_str),
        Some("1")
    );

    // Atomic manifest write returns deterministic SHA-256 and updates on content change.
    let (path1, sha1) = launch
        .write_capability_manifest("version: 3\nallow:\n  tools: [list_apps]\n")
        .unwrap();
    assert_eq!(path1, launch.manifest_path());
    assert_eq!(sha1.len(), 64);
    let (_, sha2) = launch
        .write_capability_manifest("version: 3\nallow:\n  tools: [list_apps, list_windows]\n")
        .unwrap();
    assert_ne!(sha1, sha2);
}

#[tokio::test]
async fn manifest_hot_reload_is_version_gated_and_updates_manifest_text_and_sha_atomically() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    async fn make_driver(
        version: &str,
        state_dir: Option<PathBuf>,
    ) -> (CuaDriver, tokio::task::JoinHandle<()>) {
        let ver = version.to_owned();
        let (client_io, server_io) = tokio::io::duplex(16 * 1024);
        let task = tokio::spawn(async move {
            let (read_half, mut write_half) = tokio::io::split(server_io);
            let mut lines = tokio::io::BufReader::new(read_half).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if msg
                    .get("method")
                    .and_then(Value::as_str)
                    .is_some_and(|m| m.starts_with("notifications/"))
                {
                    continue;
                }
                let req_id = msg.get("id").cloned().unwrap_or(Value::Null);
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": "2025-03-26",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "cua-driver", "version": ver}
                    }
                });
                let mut bytes = serde_json::to_vec(&reply).unwrap();
                bytes.push(b'\n');
                if write_half.write_all(&bytes).await.is_err() {
                    break;
                }
                let _ = write_half.flush().await;
            }
        });
        let client = ().serve(client_io).await.expect("in-memory mcp");
        let initial_manifest = manifest::read_only_capability_manifest(&[]);
        let mut driver =
            CuaDriver::from_test_mcp_service(client, version.to_owned(), initial_manifest);
        if let Some(dir) = state_dir {
            driver = driver.with_test_state_dir(dir);
        }
        (driver, task)
    }

    let dir = tempfile::tempdir().unwrap();

    // Older versions (< 0.73.1-goat.15) or malformed versions never claim hot-reload support.
    for old_ver in ["", "0.73.1-goat.13", "0.73.1-goat.14"] {
        let (driver, task) = make_driver(old_ver, Some(dir.path().to_path_buf())).await;
        assert!(
            !driver.supports_manifest_hot_reload(),
            "{old_ver} must not claim manifest hot-reload"
        );
        task.abort();
    }

    // 0.73.1-goat.15 direct driver supports hot-reload and atomically updates both manifest text
    // (used by manifest_allows_tool) and SHA-256 under one lock.
    let (driver, task) = make_driver("0.73.1-goat.15", Some(dir.path().to_path_buf())).await;
    assert!(driver.supports_manifest_hot_reload());
    assert!(driver.manifest_allows_tool("list_apps"));
    assert!(!driver.manifest_allows_tool("click"));
    let initial_sha = driver.manifest_sha256();

    let updated = manifest::capability_manifest(
        &[manifest::AdmittedApp::BundleId("com.apple.TextEdit".into())],
        None,
    );
    assert!(driver.reload_capability_manifest(&updated).unwrap());
    assert_ne!(driver.manifest_sha256(), initial_sha);
    assert!(
        driver.manifest_allows_tool("click"),
        "hot-reload must update in-memory manifest text atomically so manifest_allows_tool sees new tools"
    );
    // Identical manifest is a no-op.
    assert!(!driver.reload_capability_manifest(&updated).unwrap());
    task.abort();
}

#[test]
fn umbriel_socket_passes_through_and_hydrates_from_systemd() {
    let host = [
        ("UMBRIEL_SOCKET", "/run/user/1000/umbriel.sock"),
        ("UNRELATED_SECRET", "drop-me"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()));
    let env = launch().environment(host);
    let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
    assert_eq!(get("UMBRIEL_SOCKET"), Some("/run/user/1000/umbriel.sock"));
    assert_eq!(get("UNRELATED_SECRET"), None);

    let mut hydrated = Vec::new();
    merge_linux_systemd_display_env(
        &mut hydrated,
        "UMBRIEL_SOCKET=/run/user/1000/umbriel.sock\nSECRET_KEY=never\n",
    );
    assert_eq!(
        hydrated
            .iter()
            .find(|(k, _)| k == "UMBRIEL_SOCKET")
            .map(|(_, v)| v.as_str()),
        Some("/run/user/1000/umbriel.sock")
    );
    assert!(hydrated.iter().all(|(k, _)| k != "SECRET_KEY"));
}
