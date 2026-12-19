//! Unit tests for Android SDK and tool discovery (#6582), covering fake home/SDK/Homebrew
//! layouts across macOS, Linux and Windows, plus actionable not-found diagnostics.

use super::*;
use std::collections::HashMap;
use std::path::Path;

fn touch(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "").unwrap();
}

fn env_map(pairs: Vec<(&str, OsString)>) -> impl Fn(&str) -> Option<OsString> {
    let map: HashMap<String, OsString> =
        pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    move |key: &str| map.get(key).cloned().filter(|v| !v.is_empty())
}

fn mac_ctx(homebrew: &Path) -> AndroidDiscoveryContext {
    AndroidDiscoveryContext {
        platform: "macos",
        system_prefixes: vec![homebrew.to_path_buf()],
        system_sdk_roots: Vec::new(),
    }
}

fn linux_ctx(linuxbrew: &Path, sys_sdk: &Path) -> AndroidDiscoveryContext {
    AndroidDiscoveryContext {
        platform: "linux",
        system_prefixes: vec![linuxbrew.to_path_buf()],
        system_sdk_roots: vec![sys_sdk.to_path_buf()],
    }
}

fn win_ctx() -> AndroidDiscoveryContext {
    AndroidDiscoveryContext {
        platform: "windows",
        system_prefixes: Vec::new(),
        system_sdk_roots: Vec::new(),
    }
}

fn override_value<'a>(overrides: &'a [(OsString, OsString)], key: &str) -> Option<&'a OsString> {
    overrides
        .iter()
        .find(|(k, _)| k.to_string_lossy() == key)
        .map(|(_, v)| v)
}

/// #6582 Mac Studio: ANDROID_HOME has platform-tools/adb and emulator/emulator, no
/// cmdline-tools/latest/bin/avdmanager; avdmanager exists only on the Homebrew path, and the host
/// process has a minimal launchd PATH without Homebrew.
#[test]
fn mac_studio_finds_homebrew_avdmanager_and_adds_it_to_hub_path() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("Users/studio");
    let sdk = home.join("Library/Android/sdk");
    let brew = tmp.path().join("opt/homebrew");
    touch(&sdk.join("platform-tools/adb"));
    touch(&sdk.join("emulator/emulator"));
    let brew_avd = brew.join("bin/avdmanager");
    touch(&brew_avd);

    let get = env_map(vec![
        ("HOME", home.as_os_str().to_owned()),
        ("ANDROID_HOME", sdk.as_os_str().to_owned()),
        ("PATH", OsString::from("/usr/bin:/bin")),
    ]);
    let ctx = mac_ctx(&brew);
    let found = discover_android_sdk_with(&get, &ctx);
    let info = found.sdk.expect("SDK should be found");
    assert_eq!(info.root, sdk);
    assert_eq!(info.adb, sdk.join("platform-tools/adb"));
    assert_eq!(info.emulator, Some(sdk.join("emulator/emulator")));
    assert_eq!(info.avdmanager, Some(brew_avd.clone()));

    let overrides = device_host_env_overrides_with(&get, &ctx);
    let path_str = override_value(&overrides, "PATH")
        .expect("PATH override")
        .to_string_lossy()
        .into_owned();
    let entries: Vec<&str> = path_str.split(':').collect();
    assert!(
        entries.contains(&sdk.join("platform-tools").to_string_lossy().as_ref()),
        "{path_str}"
    );
    assert!(
        entries.contains(&sdk.join("emulator").to_string_lossy().as_ref()),
        "{path_str}"
    );
    assert!(
        entries.contains(&brew.join("bin").to_string_lossy().as_ref()),
        "avdmanager's Homebrew bin dir must reach expo-device-hub on PATH: {path_str}"
    );
}

/// #6582 Mac Studio (Homebrew share layout): android-commandlinetools cask under
/// `<homebrew>/share/android-commandlinetools/cmdline-tools/<ver>/bin/avdmanager` and split
/// Homebrew `android-platform-tools` cask symlinked from `<homebrew>/bin/adb` while `emulator`
/// lives in `~/Library/Android/sdk`.
#[cfg(unix)]
#[test]
fn mac_studio_split_homebrew_adb_and_commandlinetools_keeps_sdk_root_for_emulator() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("Users/studio");
    let sdk = home.join("Library/Android/sdk");
    let brew = tmp.path().join("opt/homebrew");

    let cask_adb = brew.join("Caskroom/android-platform-tools/35.0.2/platform-tools/adb");
    touch(&cask_adb);
    std::fs::create_dir_all(brew.join("bin")).unwrap();
    std::os::unix::fs::symlink(&cask_adb, brew.join("bin/adb")).unwrap();

    touch(&sdk.join("emulator/emulator"));
    let brew_avd = brew.join("share/android-commandlinetools/cmdline-tools/19.0/bin/avdmanager");
    touch(&brew_avd);

    let get = env_map(vec![
        ("HOME", home.as_os_str().to_owned()),
        ("PATH", OsString::from("/usr/bin:/bin")),
    ]);
    let ctx = mac_ctx(&brew);
    let info = discover_android_sdk_with(&get, &ctx)
        .sdk
        .expect("split Homebrew + SDK tools should be found");
    assert_eq!(
        info.root, sdk,
        "SDK root with emulator must win over Caskroom platform-tools folder"
    );
    assert_eq!(info.emulator, Some(sdk.join("emulator/emulator")));
    assert_eq!(info.avdmanager, Some(brew_avd.clone()));
    assert!(info.adb.is_file());

    let overrides = device_host_env_overrides_with(&get, &ctx);
    assert_eq!(
        override_value(&overrides, "ANDROID_HOME"),
        Some(&sdk.as_os_str().to_owned())
    );
    let path_str = override_value(&overrides, "PATH")
        .unwrap()
        .to_string_lossy();
    assert!(
        path_str.contains(&brew_avd.parent().unwrap().to_string_lossy().into_owned()),
        "{path_str}"
    );
}

/// Versioned cmdline-tools folders: numeric version order (19.0 > 12.0 > 9.0), `latest` wins over
/// versioned, and legacy `tools/bin` is the last SDK fallback.
#[test]
fn versioned_cmdline_tools_picks_newest_numeric_version_and_respects_latest() {
    let tmp = tempfile::tempdir().unwrap();
    let sdk = tmp.path().join("sdk");
    let brew = tmp.path().join("empty-brew");
    touch(&sdk.join("platform-tools/adb"));
    touch(&sdk.join("cmdline-tools/9.0/bin/avdmanager"));
    touch(&sdk.join("cmdline-tools/12.0/bin/avdmanager"));
    touch(&sdk.join("cmdline-tools/19.0/bin/avdmanager"));
    touch(&sdk.join("tools/bin/avdmanager"));

    let get = env_map(vec![("ANDROID_HOME", sdk.as_os_str().to_owned())]);
    let ctx = mac_ctx(&brew);
    let info = discover_android_sdk_with(&get, &ctx).sdk.unwrap();
    assert_eq!(
        info.avdmanager,
        Some(sdk.join("cmdline-tools/19.0/bin/avdmanager"))
    );

    // Once `latest` exists, it wins over versioned folders.
    touch(&sdk.join("cmdline-tools/latest/bin/avdmanager"));
    let info_latest = discover_android_sdk_with(&get, &ctx).sdk.unwrap();
    assert_eq!(
        info_latest.avdmanager,
        Some(sdk.join("cmdline-tools/latest/bin/avdmanager"))
    );
}

/// ANDROID_HOME and ANDROID_SDK_ROOT layouts: ANDROID_HOME takes precedence, missing ANDROID_HOME
/// falls through to ANDROID_SDK_ROOT, and tools split across the two roots are combined.
#[test]
fn android_home_and_android_sdk_root_precedence_and_split_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("sdk-primary");
    let secondary = tmp.path().join("sdk-secondary");
    let brew = tmp.path().join("empty-brew");
    touch(&primary.join("platform-tools/adb"));
    touch(&primary.join("emulator/emulator"));
    touch(&secondary.join("platform-tools/adb"));
    touch(&secondary.join("cmdline-tools/16.0/bin/avdmanager"));

    let ctx = mac_ctx(&brew);
    let both = env_map(vec![
        ("ANDROID_HOME", primary.as_os_str().to_owned()),
        ("ANDROID_SDK_ROOT", secondary.as_os_str().to_owned()),
    ]);
    let info = discover_android_sdk_with(&both, &ctx).sdk.unwrap();
    assert_eq!(info.root, primary);
    assert_eq!(info.adb, primary.join("platform-tools/adb"));
    assert_eq!(info.emulator, Some(primary.join("emulator/emulator")));
    assert_eq!(
        info.avdmanager,
        Some(secondary.join("cmdline-tools/16.0/bin/avdmanager"))
    );

    // Missing ANDROID_HOME falls through to ANDROID_SDK_ROOT.
    let missing_home = env_map(vec![
        (
            "ANDROID_HOME",
            tmp.path().join("does-not-exist").as_os_str().to_owned(),
        ),
        ("ANDROID_SDK_ROOT", secondary.as_os_str().to_owned()),
    ]);
    let fallback = discover_android_sdk_with(&missing_home, &ctx).sdk.unwrap();
    assert_eq!(fallback.root, secondary);
    assert_eq!(fallback.adb, secondary.join("platform-tools/adb"));
}

/// #6582 Mac mini (service without ANDROID_HOME, SDK in custom folder under $HOME):
/// - When not on PATH and ANDROID_HOME is unset, Android is unavailable and the host status
///   names `adb`, every place tried, and how to set ANDROID_HOME (including service.env).
/// - When the custom SDK is supplied via ANDROID_HOME (from service.env) or any of its tool
///   folders is on PATH, discovery finds the full SDK layout.
#[test]
fn mac_mini_custom_home_sdk_reports_places_tried_and_works_via_env_or_path() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("Users/mini");
    let custom_sdk = home.join("dev-tools/custom-android-sdk");
    let brew = tmp.path().join("opt/homebrew");
    touch(&custom_sdk.join("platform-tools/adb"));
    touch(&custom_sdk.join("emulator/emulator"));
    touch(&custom_sdk.join("cmdline-tools/17.0/bin/avdmanager"));

    let ctx = mac_ctx(&brew);

    // 1. Service host without ANDROID_HOME and minimal PATH: unavailable with actionable message.
    let bare = env_map(vec![
        ("HOME", home.as_os_str().to_owned()),
        ("PATH", OsString::from("/usr/bin:/bin")),
    ]);
    let missing = discover_android_sdk_with(&bare, &ctx);
    assert!(missing.sdk.is_none());
    let msg = missing.missing_tool_message(AndroidTool::Adb);
    assert!(msg.contains("adb"), "must name tool: {msg}");
    assert!(
        msg.contains("ANDROID_HOME (unset)"),
        "must report unset ANDROID_HOME: {msg}"
    );
    assert!(
        msg.contains("ANDROID_SDK_ROOT (unset)"),
        "must report unset ANDROID_SDK_ROOT: {msg}"
    );
    assert!(
        msg.contains(
            &home
                .join("Library/Android/sdk")
                .to_string_lossy()
                .into_owned()
        ),
        "must list macOS default SDK path tried: {msg}"
    );
    assert!(
        msg.contains(&brew.join("bin/adb").to_string_lossy().into_owned()),
        "must list Homebrew path tried: {msg}"
    );
    assert!(msg.contains("PATH"), "must mention PATH: {msg}");
    assert!(
        msg.contains("service.env"),
        "must tell service operators how to supply ANDROID_HOME: {msg}"
    );

    // 2. Service host with ANDROID_HOME from service.env finds the custom SDK.
    let via_env = env_map(vec![
        ("HOME", home.as_os_str().to_owned()),
        ("ANDROID_HOME", custom_sdk.as_os_str().to_owned()),
        ("PATH", OsString::from("/usr/bin:/bin")),
    ]);
    let from_env = discover_android_sdk_with(&via_env, &ctx).sdk.unwrap();
    assert_eq!(from_env.root, custom_sdk);
    assert_eq!(from_env.adb, custom_sdk.join("platform-tools/adb"));
    assert_eq!(
        from_env.emulator,
        Some(custom_sdk.join("emulator/emulator"))
    );
    assert_eq!(
        from_env.avdmanager,
        Some(custom_sdk.join("cmdline-tools/17.0/bin/avdmanager"))
    );

    // 3. Service host without ANDROID_HOME, but custom SDK's cmdline-tools or emulator is on PATH.
    for tool_dir in [
        custom_sdk.join("platform-tools"),
        custom_sdk.join("emulator"),
        custom_sdk.join("cmdline-tools/17.0/bin"),
    ] {
        let via_path = env_map(vec![
            ("HOME", home.as_os_str().to_owned()),
            ("PATH", tool_dir.as_os_str().to_owned()),
        ]);
        let from_path = discover_android_sdk_with(&via_path, &ctx)
            .sdk
            .unwrap_or_else(|| panic!("should derive SDK from {}", tool_dir.display()));
        assert_eq!(from_path.root, custom_sdk);
        assert_eq!(from_path.adb, custom_sdk.join("platform-tools/adb"));
        assert_eq!(
            from_path.emulator,
            Some(custom_sdk.join("emulator/emulator"))
        );
        assert_eq!(
            from_path.avdmanager,
            Some(custom_sdk.join("cmdline-tools/17.0/bin/avdmanager"))
        );
    }
}

/// Default per-OS install locations for macOS, Linux (including /opt/android-sdk and Linuxbrew),
/// and Windows (LOCALAPPDATA, ProgramFiles, .exe/.bat names and `;`-separated PATH).
#[test]
fn default_per_os_install_locations_work_on_macos_linux_and_windows() {
    // macOS fallback ~/Android/Sdk
    let tmp = tempfile::tempdir().unwrap();
    let mac_home = tmp.path().join("mac");
    let mac_alt = mac_home.join("Android/Sdk");
    touch(&mac_alt.join("platform-tools/adb"));
    let mac_env = env_map(vec![("HOME", mac_home.as_os_str().to_owned())]);
    let found_mac = discover_android_sdk_with(&mac_env, &mac_ctx(&tmp.path().join("nobrew")))
        .sdk
        .unwrap();
    assert_eq!(found_mac.root, mac_alt);

    // Linux /opt/android-sdk + Linuxbrew avdmanager
    let linux_home = tmp.path().join("linux-home");
    let sys_sdk = tmp.path().join("opt/android-sdk");
    let linuxbrew = tmp.path().join("home/linuxbrew/.linuxbrew");
    touch(&sys_sdk.join("platform-tools/adb"));
    touch(&linuxbrew.join("bin/avdmanager"));
    let linux_env = env_map(vec![("HOME", linux_home.as_os_str().to_owned())]);
    let found_linux = discover_android_sdk_with(&linux_env, &linux_ctx(&linuxbrew, &sys_sdk))
        .sdk
        .unwrap();
    assert_eq!(found_linux.root, sys_sdk);
    assert_eq!(
        found_linux.avdmanager,
        Some(linuxbrew.join("bin/avdmanager"))
    );

    // Windows %LOCALAPPDATA%\Android\Sdk with .exe / .bat and versioned cmdline-tools
    let win_local = tmp.path().join("AppData/Local");
    let win_sdk = win_local.join("Android/Sdk");
    touch(&win_sdk.join("platform-tools/adb.exe"));
    touch(&win_sdk.join("emulator/emulator.exe"));
    touch(&win_sdk.join("cmdline-tools/14.0/bin/avdmanager.bat"));
    let win_env = env_map(vec![("LOCALAPPDATA", win_local.as_os_str().to_owned())]);
    let found_win = discover_android_sdk_with(&win_env, &win_ctx()).sdk.unwrap();
    assert_eq!(found_win.root, win_sdk);
    assert_eq!(found_win.adb, win_sdk.join("platform-tools/adb.exe"));
    assert_eq!(
        found_win.emulator,
        Some(win_sdk.join("emulator/emulator.exe"))
    );
    assert_eq!(
        found_win.avdmanager,
        Some(win_sdk.join("cmdline-tools/14.0/bin/avdmanager.bat"))
    );
}

/// Standalone `adb` on PATH (e.g. Debian `/usr/bin/adb`) is discovered for physical Android devices
/// without exporting a bogus `ANDROID_HOME=/usr/bin`.
#[test]
fn standalone_adb_on_path_is_found_without_exporting_bogus_android_home() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("usr/bin");
    touch(&bin.join("adb"));
    let get = env_map(vec![
        ("HOME", tmp.path().join("home").as_os_str().to_owned()),
        ("PATH", bin.as_os_str().to_owned()),
    ]);
    let ctx = linux_ctx(&tmp.path().join("nobrew"), &tmp.path().join("nosys"));
    let found = discover_android_sdk_with(&get, &ctx);
    let info = found.sdk.expect("standalone adb on PATH should be found");
    assert_eq!(info.adb, bin.join("adb"));
    assert!(!info.has_sdk_root);

    let overrides = device_host_env_overrides_with(&get, &ctx);
    assert!(
        override_value(&overrides, "ANDROID_HOME").is_none(),
        "must not export /usr/bin as ANDROID_HOME: {overrides:?}"
    );
    assert!(
        override_value(&overrides, "ANDROID_SDK_ROOT").is_none(),
        "must not export /usr/bin as ANDROID_SDK_ROOT: {overrides:?}"
    );
}

/// Missing `avdmanager` and missing `emulator` diagnostics name the specific missing tool and the
/// SDK / Homebrew / PATH places tried.
#[test]
fn missing_avdmanager_and_emulator_messages_name_tool_and_places_tried() {
    let tmp = tempfile::tempdir().unwrap();
    let sdk = tmp.path().join("sdk");
    let brew = tmp.path().join("opt/homebrew");
    touch(&sdk.join("platform-tools/adb"));
    let get = env_map(vec![
        ("HOME", tmp.path().join("home").as_os_str().to_owned()),
        ("ANDROID_HOME", sdk.as_os_str().to_owned()),
        ("PATH", OsString::from("/usr/bin:/bin")),
    ]);
    let ctx = mac_ctx(&brew);
    let found = discover_android_sdk_with(&get, &ctx);
    assert!(found.sdk.is_some());

    let avd_msg = found.missing_tool_message(AndroidTool::AvdManager);
    assert!(avd_msg.contains("avdmanager"), "{avd_msg}");
    assert!(
        avd_msg.contains(
            &sdk.join("cmdline-tools/latest/bin/avdmanager")
                .to_string_lossy()
                .into_owned()
        ),
        "{avd_msg}"
    );
    assert!(
        avd_msg.contains(&brew.join("bin/avdmanager").to_string_lossy().into_owned()),
        "{avd_msg}"
    );

    let emu_msg = found.missing_tool_message(AndroidTool::Emulator);
    assert!(emu_msg.contains("emulator"), "{emu_msg}");
    assert!(
        emu_msg.contains(&sdk.join("emulator/emulator").to_string_lossy().into_owned()),
        "{emu_msg}"
    );
}

/// Security: relative or `..`-traversal PATH and HOMEBREW_PREFIX entries are ignored.
#[test]
fn unsafe_relative_path_and_homebrew_prefix_are_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let brew = tmp.path().join("empty-brew");
    let get = env_map(vec![
        ("HOME", tmp.path().join("home").as_os_str().to_owned()),
        ("HOMEBREW_PREFIX", OsString::from("./relative-brew")),
        ("PATH", OsString::from(".:./platform-tools:/tmp/../bin")),
    ]);
    let ctx = mac_ctx(&brew);
    let found = discover_android_sdk_with(&get, &ctx);
    assert!(found.sdk.is_none());
    assert_eq!(found.path_dir_count, 0);
}

#[test]
fn adb_server_addr_follows_the_environment_adb_reads() {
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |key: &str| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| OsString::from(value))
        }
    };
    let ok = |pairs| adb_server_addr_from(env(pairs)).unwrap();
    assert_eq!(ok(&[]), "127.0.0.1:5037");
    assert_eq!(ok(&[("ANDROID_ADB_SERVER_PORT", "")]), "127.0.0.1:5037");
    assert_eq!(
        ok(&[("ANDROID_ADB_SERVER_PORT", "15037")]),
        "127.0.0.1:15037"
    );
    assert_eq!(
        ok(&[("ANDROID_ADB_SERVER_PORT", " 15037 ")]),
        "127.0.0.1:15037"
    );
    // adb reads ADB_SERVER_SOCKET first.
    assert_eq!(
        ok(&[
            ("ADB_SERVER_SOCKET", "tcp:localhost:15038"),
            ("ANDROID_ADB_SERVER_PORT", "15037")
        ]),
        "127.0.0.1:15038"
    );
    assert_eq!(
        ok(&[("ADB_SERVER_SOCKET", "tcp::15039")]),
        "127.0.0.1:15039"
    );
    assert_eq!(
        ok(&[("ADB_SERVER_SOCKET", "tcp:[::1]:15040")]),
        "[::1]:15040"
    );
    // Values GOAT cannot follow are refused by name, never replaced by 5037.
    for (name, value) in [
        ("ANDROID_ADB_SERVER_PORT", "abc"),
        ("ANDROID_ADB_SERVER_PORT", "0"),
        ("ANDROID_ADB_SERVER_PORT", "65536"),
        ("ADB_SERVER_SOCKET", "tcp:192.168.1.5:5037"),
        ("ADB_SERVER_SOCKET", "local:/tmp/adb"),
        ("ADB_SERVER_SOCKET", "tcp:localhost:x"),
    ] {
        let err = adb_server_addr_from(env(Box::leak(Box::new([(name, value)])))).unwrap_err();
        assert!(
            err.contains(name) && err.contains(value),
            "{name}={value}: {err}"
        );
    }
}

#[test]
fn emulator_version_and_args() {
    assert_eq!(
        build_emulator_extra_args(
            Some("-snapshot 'my snapshot' -verbose -name 'hello world'"),
            false,
            false,
            None,
            &[],
            Some(16)
        ),
        "-verbose -name 'hello world' -no-audio -cores 4 -no-snapshot-save"
    );
    assert_eq!(
        parse_emulator_version("INFO | Android emulator version 36.4.9.0"),
        Some((36, 4, 9))
    );
    assert_eq!(
        software_gpu_flag_for_emulator_version(Some((36, 4, 8))),
        "-gpu swiftshader_indirect"
    );
    assert_eq!(
        software_gpu_flag_for_emulator_version(None),
        "-gpu software"
    );
    assert_eq!(
        build_emulator_extra_args(
            Some("-snapshot foo -verbose"),
            true,
            false,
            None,
            &[],
            Some(16)
        ),
        "-verbose -gpu host -no-audio -cores 4 -no-snapshot-save"
    );
}

/// QEMU runs one host thread per guest core; an AVD with `hw.cpu.ncore=8` measured 803% CPU.
#[test]
fn emulator_args_cap_cores_at_four_and_at_host_cores_unless_operator_set_them() {
    let args = |existing, cores| build_emulator_extra_args(existing, true, false, None, &[], cores);
    assert_eq!(
        args(None, Some(16)),
        "-gpu host -no-audio -cores 4 -no-snapshot-save"
    );
    assert_eq!(
        args(None, Some(2)),
        "-gpu host -no-audio -cores 2 -no-snapshot-save"
    );
    assert_eq!(
        args(None, Some(0)),
        "-gpu host -no-audio -cores 1 -no-snapshot-save"
    );
    assert_eq!(
        args(None, None),
        "-gpu host -no-audio -cores 4 -no-snapshot-save"
    );
    // The operator's own value wins, even above the cap and however it is quoted.
    assert_eq!(
        args(Some("-cores 8 -gpu swangle"), Some(16)),
        "-cores 8 -gpu swangle -no-audio -no-snapshot-save"
    );
    assert_eq!(
        args(Some("\"-cores\" 6"), Some(16)),
        "\"-cores\" 6 -gpu host -no-audio -no-snapshot-save"
    );
    assert_eq!(
        args(Some("'-cores' 6"), Some(16)),
        "'-cores' 6 -gpu host -no-audio -no-snapshot-save"
    );
    assert_eq!(
        args(Some("\\-cores 6"), Some(16)),
        "\\-cores 6 -gpu host -no-audio -no-snapshot-save"
    );
}

/// QEMU's audio backend keeps a host thread polling even while the guest is silent.
#[test]
fn emulator_args_disable_audio_unless_operator_chose_an_audio_backend() {
    let args = |existing| build_emulator_extra_args(existing, false, false, None, &[], Some(4));
    assert_eq!(args(None), "-no-audio -cores 4 -no-snapshot-save");
    assert_eq!(
        args(Some("-no-audio")),
        "-no-audio -cores 4 -no-snapshot-save"
    );
    assert_eq!(
        args(Some("-audio pa")),
        "-audio pa -cores 4 -no-snapshot-save"
    );
    assert_eq!(
        args(Some("'-audio' none")),
        "'-audio' none -cores 4 -no-snapshot-save"
    );
}

#[test]
fn discovery_skips_invalid_hints_and_supports_physical_only() {
    let tmp = tempfile::tempdir().unwrap();
    let sdk = tmp.path().join("Android/Sdk");
    std::fs::create_dir_all(sdk.join("platform-tools")).unwrap();
    std::fs::write(sdk.join("platform-tools/adb"), "").unwrap();
    let get = |key: &str| match key {
        "HOME" => Some(tmp.path().as_os_str().to_owned()),
        "ANDROID_HOME" => Some("/missing".into()),
        _ => None,
    };
    let found = find_android_sdk_with(&get, "linux").unwrap();
    assert_eq!(found.root, sdk);
    assert!(found.emulator.is_none() && found.avdmanager.is_none());
}

#[test]
fn existing_java_and_gpu_camera_rules() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("bin")).unwrap();
    std::fs::write(tmp.path().join("bin/java"), "").unwrap();
    let get = |key: &str| (key == "JAVA_HOME").then(|| tmp.path().as_os_str().to_owned());
    assert_eq!(
        find_android_java_home_with(&get, "linux"),
        Some(tmp.path().to_path_buf())
    );
    assert_eq!(
        software_gpu_flag_for_emulator_version(Some((36, 4, 9))),
        "-gpu software"
    );
    assert_eq!(
        software_gpu_flag_for_emulator_version(Some((37, 0, 0))),
        "-gpu software"
    );
    assert_eq!(
        build_emulator_extra_args(
            Some("-gpu guest -camera-front webcam0"),
            false,
            true,
            None,
            &["-camera-front emulated", "-camera-back emulated"],
            Some(4)
        ),
        "-gpu guest -camera-front webcam0 -camera-back emulated -no-audio -cores 4 -no-snapshot-save"
    );
}
