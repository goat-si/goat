use super::*;
use std::collections::HashMap;

struct MapEnv(HashMap<&'static str, String>);
impl Env for MapEnv {
    fn var(&self, name: &str) -> Option<OsString> {
        self.0.get(name).map(OsString::from)
    }
}

#[test]
fn socket_follows_hc_rules() {
    let home = Path::new("/nonexistent-home");
    let env = |pairs: &[(&'static str, &str)]| {
        MapEnv(pairs.iter().map(|(k, v)| (*k, v.to_string())).collect())
    };
    // uid 4294967295 has no /run/user dir, so the state dir is used.
    assert_eq!(
        core_socket_for(&env(&[]), home, u32::MAX, false),
        PathBuf::from("/nonexistent-home/.local/state/herdr-core/default/default.sock")
    );
    assert_eq!(
        core_socket_for(
            &env(&[("HC_SESSION", "dev"), ("XDG_STATE_HOME", "/s")]),
            home,
            u32::MAX,
            false
        ),
        PathBuf::from("/s/herdr-core/dev/dev.sock")
    );
    assert_eq!(
        core_socket_for(&env(&[("XDG_RUNTIME_DIR", "/r")]), home, u32::MAX, false),
        PathBuf::from("/r/herdr-core/default.sock")
    );
    assert_eq!(
        core_socket_for(
            &env(&[("HC_SOCKET", "/x.sock"), ("XDG_RUNTIME_DIR", "/r")]),
            home,
            u32::MAX,
            false
        ),
        PathBuf::from("/x.sock")
    );
}

/// An agent can write herdr-core's config.toml. A socket it names elsewhere would give it a shell outside the fence.
#[test]
fn the_config_file_cannot_move_the_socket_out_of_its_folders() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let config = home.join(".config/herdr-core/config.toml");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    let runtime = home.join("run");
    let env = MapEnv([("XDG_RUNTIME_DIR", runtime.display().to_string())].into());
    let socket_for = |socket: &Path| {
        std::fs::write(&config, format!("socket = '{}'\n", socket.display())).unwrap();
        core_socket_for(&env, home, u32::MAX, false)
    };
    let usual = runtime.join("herdr-core/default.sock");
    let state = home.join(".local/state/herdr-core");
    for allowed in [
        runtime.join("herdr-core/mine.sock"),
        state.join("work/work.sock"),
    ] {
        assert_eq!(socket_for(&allowed), allowed);
    }
    for refused in [
        home.join("mine.sock"),
        "/tmp/x/hc.sock".into(),
        "herdr-core/mine.sock".into(),
        state.clone(),
        state.join("../../../mine.sock"),
        home.join(".local/state/herdr-core-2/mine.sock"),
    ] {
        assert_eq!(socket_for(&refused), usual, "{refused:?}");
    }
}

#[test]
fn config_socket_reads_only_the_top_level_key() {
    assert_eq!(
        config_socket("shell = [\"nu\"]\nsocket = \"/tmp/a.sock\"\n"),
        Some("/tmp/a.sock".into())
    );
    assert_eq!(
        config_socket("socket = '/tmp/b.sock'"),
        Some("/tmp/b.sock".into())
    );
    assert_eq!(config_socket("[machines]\nsocket = \"/no\""), None);
    assert_eq!(config_socket("sockets = 1\nnotes_quiet = 3"), None);
    assert_eq!(
        config_socket("\"socket\" = \"/tmp/q.sock\""),
        Some("/tmp/q.sock".into())
    );
    assert_eq!(
        config_socket("socket = \"C:\\\\x\\\\y\""),
        Some("C:\\x\\y".into())
    );
    assert_eq!(config_socket("socket = \"/a\" # note\nshell = ["), None);
}

#[cfg(unix)]
#[test]
fn stable_hc_copies_the_bundled_hc_and_replaces_it_only_by_rename_when_it_differs() {
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let bundled = dir.path().join("hc");
    std::fs::write(&bundled, b"hc build one").unwrap();

    let first = stable_hc(&bundled, &data).unwrap();
    assert!(!first.replaced());
    let stable = first.program;
    let canonical = std::fs::canonicalize(&data).unwrap();
    assert_eq!(stable, canonical.join("bin").join("hc"));
    assert_eq!(std::fs::read(&stable).unwrap(), b"hc build one");
    assert_eq!(std::fs::metadata(&stable).unwrap().mode() & 0o777, 0o755);
    assert!(is_stable_hc(&stable, &data));
    assert!(!is_stable_hc(&bundled, &data));

    // Same bytes: the file a running core was started from stays the same file.
    let inode = std::fs::metadata(&stable).unwrap().ino();
    let same = stable_hc(&bundled, &data).unwrap();
    assert!(!same.replaced());
    assert_eq!(same.program, stable);
    assert_eq!(std::fs::metadata(&stable).unwrap().ino(), inode);

    // New bytes: moved over the old path in one rename; nothing staged is left behind.
    std::fs::write(&bundled, b"hc build two").unwrap();
    std::fs::write(
        canonical
            .join("bin")
            .join(".hc.0123456789abcdef0123456789abcdef"),
        b"x",
    )
    .unwrap();
    std::fs::write(canonical.join("bin").join(".hc.notes"), b"kept").unwrap();
    let next = stable_hc(&bundled, &data).unwrap();
    assert_eq!(next.program, stable);
    assert_eq!(std::fs::read(&stable).unwrap(), b"hc build two");
    assert_ne!(std::fs::metadata(&stable).unwrap().ino(), inode);
    // The replaced file stays (same inode) until the caller knows the core moved on.
    let previous = canonical.join("bin").join(".hc.prev");
    assert!(next.replaced());
    assert_eq!(std::fs::metadata(&previous).unwrap().ino(), inode);
    next.keep();
    let mut names: Vec<_> = std::fs::read_dir(canonical.join("bin"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, [".hc.notes", "hc"]);

    // A data dir that cannot be read keeps the bundled hc (the caller falls back).
    assert!(stable_hc(&bundled, &dir.path().join("missing")).is_err());
}

/// #4766: a restart that failed while the old core still runs puts the old file back, the same
/// inode (macOS names a build by `dev:ino:mtime:size`), so that core keeps starting holders of its
/// own build; a crashed run's leftover is cleared by the next staging.
#[cfg(unix)]
#[test]
fn a_restored_stable_hc_is_the_replaced_file_again() {
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let bundled = dir.path().join("hc");
    std::fs::write(&bundled, b"hc build one").unwrap();
    let stable = stable_hc(&bundled, &data).unwrap().program;
    let before = std::fs::metadata(&stable).unwrap();

    std::fs::write(&bundled, b"hc build two").unwrap();
    let next = stable_hc(&bundled, &data).unwrap();
    assert_eq!(std::fs::read(&stable).unwrap(), b"hc build two");
    next.restore().unwrap();
    let after = std::fs::metadata(&stable).unwrap();
    assert_eq!(std::fs::read(&stable).unwrap(), b"hc build one");
    assert_eq!(
        (after.dev(), after.ino(), after.mtime(), after.len()),
        (before.dev(), before.ino(), before.mtime(), before.len())
    );
    assert!(!stable.with_file_name(".hc.prev").exists());

    // A run that crashed before keep or restore left the link: the next staging clears it.
    let crashed = stable_hc(&bundled, &data).unwrap();
    drop(crashed);
    assert!(stable.with_file_name(".hc.prev").exists());
    std::fs::write(&bundled, b"hc build three").unwrap();
    let third = stable_hc(&bundled, &data).unwrap();
    assert_eq!(
        std::fs::read(stable.with_file_name(".hc.prev")).unwrap(),
        b"hc build two"
    );
    third.keep();
    assert!(!stable.with_file_name(".hc.prev").exists());
}

/// #4766 (Windows layout, run everywhere): the core runs from a build folder in the data dir
/// holding hc.exe and the conpty tree; a new build gets a new folder, the old one goes once its
/// hc.exe can be deleted, and a folder whose hc.exe cannot be deleted (it runs) stays whole.
#[test]
fn versioned_hc_copies_hc_and_conpty_into_one_folder_per_build() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let install = dir.path().join("install").join("resources").join("bin");
    std::fs::create_dir_all(install.join("conpty").join("x64")).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let bundled = install.join("hc.exe");
    std::fs::write(&bundled, b"hc one").unwrap();
    std::fs::write(install.join("conpty").join("conpty.dll"), b"dll one").unwrap();
    std::fs::write(
        install.join("conpty").join("x64").join("OpenConsole.exe"),
        b"console one",
    )
    .unwrap();

    let first = versioned_hc(&bundled, &data).unwrap();
    let build = first.program.parent().unwrap().to_path_buf();
    assert_eq!(build.parent().unwrap(), data.join("bin").join("hc"));
    assert!(is_build_id(&build.file_name().unwrap().to_string_lossy()));
    assert_eq!(std::fs::read(&first.program).unwrap(), b"hc one");
    assert_eq!(
        std::fs::read(build.join("conpty").join("x64").join("OpenConsole.exe")).unwrap(),
        b"console one"
    );
    assert!(!first.replaced());
    first.keep();
    // Same files: the same folder, nothing copied again.
    assert_eq!(
        versioned_hc(&bundled, &data).unwrap().program.parent(),
        Some(build.as_path())
    );

    // A changed conpty file is another build.
    std::fs::write(install.join("conpty").join("conpty.dll"), b"dll two").unwrap();
    let second = versioned_hc(&bundled, &data).unwrap();
    let build_two = second.program.parent().unwrap().to_path_buf();
    assert_ne!(build_two, build);
    assert!(
        build.join("hc.exe").exists(),
        "nothing removed before the start is known"
    );
    std::fs::create_dir(data.join("bin").join("hc").join(".stage-leftover")).unwrap();
    second.keep();
    assert!(!build.exists());
    assert!(!data.join("bin").join("hc").join(".stage-leftover").exists());
    assert!(build_two.join("hc.exe").exists());

    // A folder another build runs from (its hc.exe cannot be deleted) is left whole.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(&bundled, b"hc three").unwrap();
        let third = versioned_hc(&bundled, &data).unwrap();
        std::fs::set_permissions(&build_two, std::fs::Permissions::from_mode(0o555)).unwrap();
        third.keep();
        std::fs::set_permissions(&build_two, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(build_two.join("hc.exe").exists());
        assert!(build_two.join("conpty").join("conpty.dll").exists());
    }

    // A folder of a build's name with other bytes is refused.
    let tampered = versioned_hc(&bundled, &data).unwrap().program;
    std::fs::write(&tampered, b"other").unwrap();
    assert!(versioned_hc(&bundled, &data).is_err());
}

#[test]
fn only_the_bundled_hc_counts_as_bundled() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("goat2-host");
    let bundled = dir.path().join("hc");
    std::fs::write(&bundled, b"").unwrap();
    let path_dir = dir.path().join("path-bin");
    std::fs::create_dir(&path_dir).unwrap();
    let path_hc = path_dir.join("hc");
    std::fs::write(&path_hc, b"").unwrap();
    let env = |pairs: &[(&'static str, String)]| {
        MapEnv(pairs.iter().map(|(k, v)| (*k, v.clone())).collect())
    };
    let path_env = env(&[("PATH", path_dir.to_string_lossy().into_owned())]);
    assert!(is_bundled_hc(&path_env, Some(&exe), &bundled));
    assert!(!is_bundled_hc(&path_env, Some(&exe), &path_hc));
    assert!(!is_bundled_hc(&path_env, None, &path_hc));
    let custom = env(&[("GOAT2_HC_BIN", bundled.to_string_lossy().into_owned())]);
    assert!(!is_bundled_hc(&custom, Some(&exe), &bundled));
}

#[test]
fn hc_program_resolves_windows_and_unix_candidates() {
    let dir = tempfile::tempdir().unwrap();
    let app_bin = dir.path().join("app/Contents/MacOS");
    let resources_bin = dir.path().join("app/Contents/Resources/bin");
    let nested_bin = app_bin.join("bin");
    let path_dir = dir.path().join("path-bin");
    std::fs::create_dir_all(&app_bin).unwrap();
    std::fs::create_dir_all(&resources_bin).unwrap();
    std::fs::create_dir_all(&nested_bin).unwrap();
    std::fs::create_dir_all(&path_dir).unwrap();
    let exe = app_bin.join("goat2-host");
    let env = |pairs: &[(&'static str, String)]| {
        MapEnv(pairs.iter().map(|(k, v)| (*k, v.clone())).collect())
    };

    // GOAT2_HC_BIN always wins.
    assert_eq!(
        hc_program_for(
            &env(&[("GOAT2_HC_BIN", "/custom/hc.exe".into())]),
            Some(&exe),
            true,
        ),
        Some(PathBuf::from("/custom/hc.exe"))
    );

    // PATH lookup on Windows prefers hc.exe, then herdr-core.exe, while Unix ignores .exe.
    let path_hc = path_dir.join("hc");
    let path_herdr_exe = path_dir.join("herdr-core.exe");
    std::fs::write(&path_hc, b"").unwrap();
    std::fs::write(&path_herdr_exe, b"").unwrap();
    let path_env = env(&[("PATH", path_dir.to_string_lossy().into_owned())]);
    assert_eq!(
        hc_program_for(&path_env, Some(&exe), true),
        Some(path_herdr_exe)
    );
    assert_eq!(hc_program_for(&path_env, Some(&exe), false), Some(path_hc));

    let path_hc_exe = path_dir.join("hc.exe");
    std::fs::write(&path_hc_exe, b"").unwrap();
    assert_eq!(
        hc_program_for(&path_env, Some(&exe), true),
        Some(path_hc_exe)
    );

    // Bundled candidates beside exe: bin/hc.exe, then ../Resources/bin/hc.exe, then dir/hc.exe.
    let bin_hc_exe = nested_bin.join("hc.exe");
    std::fs::write(&bin_hc_exe, b"").unwrap();
    assert_eq!(
        hc_program_for(&path_env, Some(&exe), true),
        Some(bin_hc_exe)
    );

    let res_hc_exe = app_bin.join("../Resources/bin/hc.exe");
    std::fs::write(&res_hc_exe, b"").unwrap();
    assert_eq!(
        hc_program_for(&path_env, Some(&exe), true),
        Some(res_hc_exe)
    );

    let sibling_hc_exe = app_bin.join("hc.exe");
    let sibling_hc = app_bin.join("hc");
    std::fs::write(&sibling_hc, b"").unwrap();
    assert_eq!(
        hc_program_for(&path_env, Some(&exe), false),
        Some(sibling_hc)
    );
    std::fs::write(&sibling_hc_exe, b"").unwrap();
    assert_eq!(
        hc_program_for(&path_env, Some(&exe), true),
        Some(sibling_hc_exe)
    );

    // Windows desktop release layout: <app>/goat2-host.exe with <app>/resources/bin/hc.exe.
    let win_app = dir.path().join("win-app");
    let win_resources_bin = win_app.join("resources").join("bin");
    std::fs::create_dir_all(&win_resources_bin).unwrap();
    let win_exe = win_app.join("goat2-host.exe");
    let win_res_hc_exe = win_resources_bin.join("hc.exe");
    std::fs::write(&win_res_hc_exe, b"").unwrap();
    assert_eq!(
        hc_program_for(&path_env, Some(&win_exe), true),
        Some(win_res_hc_exe)
    );
}

#[test]
fn windows_socket_follows_herdr_core_v0122_rules() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let env = |pairs: &[(&'static str, String)]| {
        MapEnv(pairs.iter().map(|(k, v)| (*k, v.clone())).collect())
    };

    // 1. Default pipe with USERNAME filtered to ASCII alphanumerics + trimmed HC_SESSION.
    assert_eq!(
        core_socket_for(
            &env(&[("USERNAME", "Alice_O.1-dev!".into())]),
            &home,
            u32::MAX,
            true,
        ),
        PathBuf::from(r"\\.\pipe\herdr-core-AliceO1dev-default.sock")
    );
    assert_eq!(
        core_socket_for(
            &env(&[
                ("USERNAME", "bob-99".into()),
                ("HC_SESSION", "  work  ".into()),
            ]),
            &home,
            u32::MAX,
            true,
        ),
        PathBuf::from(r"\\.\pipe\herdr-core-bob99-work.sock")
    );
    // Unset USERNAME and whitespace-only HC_SESSION fall back cleanly.
    assert_eq!(
        core_socket_for(&env(&[("HC_SESSION", "   ".into())]), &home, u32::MAX, true,),
        PathBuf::from(r"\\.\pipe\herdr-core--default.sock")
    );

    // 2. HC_SOCKET overrides config.toml and default pipe (empty HC_SOCKET is ignored).
    assert_eq!(
        core_socket_for(
            &env(&[
                ("HC_SOCKET", r"\\.\pipe\custom-hc.sock".into()),
                ("USERNAME", "alice".into()),
            ]),
            &home,
            u32::MAX,
            true,
        ),
        PathBuf::from(r"\\.\pipe\custom-hc.sock")
    );
    assert_eq!(
        core_socket_for(
            &env(&[("HC_SOCKET", String::new()), ("USERNAME", "alice".into())]),
            &home,
            u32::MAX,
            true,
        ),
        PathBuf::from(r"\\.\pipe\herdr-core-alice-default.sock")
    );

    // 3. config.toml resolution order: XDG_CONFIG_HOME > APPDATA > USERPROFILE/AppData/Roaming.
    let userprofile = dir.path().join("profile");
    let up_cfg_dir = userprofile
        .join("AppData")
        .join("Roaming")
        .join("herdr-core");
    std::fs::create_dir_all(&up_cfg_dir).unwrap();
    std::fs::write(
        up_cfg_dir.join("config.toml"),
        "socket = '\\\\.\\pipe\\herdr-core-from-userprofile.sock'\n",
    )
    .unwrap();
    assert_eq!(
        core_socket_for(
            &env(&[
                ("USERPROFILE", userprofile.to_string_lossy().into_owned()),
                ("USERNAME", "alice".into()),
            ]),
            &home,
            u32::MAX,
            true,
        ),
        PathBuf::from(r"\\.\pipe\herdr-core-from-userprofile.sock")
    );

    let appdata = dir.path().join("appdata");
    let ad_cfg_dir = appdata.join("herdr-core");
    std::fs::create_dir_all(&ad_cfg_dir).unwrap();
    std::fs::write(
        ad_cfg_dir.join("config.toml"),
        "socket = '\\\\.\\pipe\\herdr-core-from-appdata.sock'\n",
    )
    .unwrap();
    assert_eq!(
        core_socket_for(
            &env(&[
                ("APPDATA", appdata.to_string_lossy().into_owned()),
                ("USERPROFILE", userprofile.to_string_lossy().into_owned()),
                ("USERNAME", "alice".into()),
            ]),
            &home,
            u32::MAX,
            true,
        ),
        PathBuf::from(r"\\.\pipe\herdr-core-from-appdata.sock")
    );

    let xdg = dir.path().join("xdg");
    let xdg_cfg_dir = xdg.join("herdr-core");
    std::fs::create_dir_all(&xdg_cfg_dir).unwrap();
    std::fs::write(
        xdg_cfg_dir.join("config.toml"),
        "socket = '\\\\.\\pipe\\herdr-core-from-xdg.sock'\n",
    )
    .unwrap();
    assert_eq!(
        core_socket_for(
            &env(&[
                ("XDG_CONFIG_HOME", xdg.to_string_lossy().into_owned()),
                ("APPDATA", appdata.to_string_lossy().into_owned()),
                ("USERPROFILE", userprofile.to_string_lossy().into_owned()),
                ("USERNAME", "alice".into()),
            ]),
            &home,
            u32::MAX,
            true,
        ),
        PathBuf::from(r"\\.\pipe\herdr-core-from-xdg.sock")
    );
}

#[test]
fn windows_config_file_rejects_remote_unc_and_non_herdr_pipes() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let cfg = home.join("herdr-core/config.toml");
    std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
    let mut env = MapEnv(HashMap::from([("USERNAME", "alice".into())]));
    env.0.insert("APPDATA", home.to_string_lossy().into_owned());
    let socket = |env: &MapEnv| core_socket_for(env, home, u32::MAX, true);
    let default_pipe = PathBuf::from(r"\\.\pipe\herdr-core-alice-default.sock");

    for allowed in [
        r"\\.\pipe\herdr-core-alice-work.sock",
        r"\\.\PIPE\herdr-core-custom_1.sock",
    ] {
        std::fs::write(&cfg, format!("socket = '{allowed}'\n")).unwrap();
        assert_eq!(
            socket(&env),
            PathBuf::from(allowed),
            "expected safe local herdr-core pipe to be allowed: {allowed}"
        );
    }

    for refused in [
        r"\\attacker.evil\pipe\herdr-core-alice-default.sock",
        r"\\10.0.0.5\pipe\herdr",
        r"\\?\UNC\attacker\pipe\herdr-core-alice.sock",
        "//attacker/pipe/herdr-core-alice.sock",
        r"\\.\pipe\docker_engine",
        r"\\.\pipe\openssh-ssh-agent",
        r"\\.\pipe\herdr-core-..\..\evil",
        r"\\.\pipe\herdr-core-foo\bar",
        r"\\.\pipe\herdr-core-..",
        r"\\.\pipe\herdr-core-",
        r"\\.\pipe\herdr-core-.leading",
        r"\\.\pipe\herdr-core-trailing.",
        r"C:\Users\alice\herdr.sock",
    ] {
        std::fs::write(&cfg, format!("socket = '{refused}'\n")).unwrap();
        assert_eq!(
            socket(&env),
            default_pipe,
            "expected unsafe Windows config.toml socket to be rejected: {refused}"
        );
    }

    // Remote UNC in HC_SOCKET must also never escape to SMB on Windows.
    for bad_env_sock in [
        r"\\attacker.evil\pipe\herdr",
        r"\\?\UNC\attacker\pipe\herdr",
        "//attacker/pipe/herdr",
        r"\\.\pipe\..\evil",
    ] {
        env.0.insert("HC_SOCKET", bad_env_sock.to_owned());
        assert_eq!(socket(&env), default_pipe, "{bad_env_sock}");
    }
}

/// hc starts every terminal without the fence.
#[cfg(unix)]
#[test]
fn an_hc_that_agents_can_change_does_not_count_while_the_fence_is_on() {
    use std::os::unix::fs::PermissionsExt;

    use goat2_engine_api::vault_fence::fence_for_this_thread;
    use goat2_host_kit::fenced_start::test_support::FakeFence;

    struct Var(&'static str, std::ffi::OsString);
    impl Env for Var {
        fn var(&self, name: &str) -> Option<std::ffi::OsString> {
            (name == self.0).then(|| self.1.clone())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (tools, install) = (dir.path().join("tools"), dir.path().join("install"));
    for folder in [&tools, &install] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("hc"), "#!/bin/sh\n").unwrap();
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(folder.join("hc"), mode).unwrap();
    }
    let on_path = Var("PATH", tools.clone().into());
    let set = Var("GOAT2_HC_BIN", tools.join("hc").into());
    {
        let (_fence, _seen) = FakeFence::working().with_writable(&tools).on_this_thread();
        assert_eq!(hc_program(&on_path, None), None);
        assert_eq!(hc_program(&set, None), None);
        let beside = hc_program(&on_path, Some(&install.join("goat2-host")));
        assert_eq!(beside, Some(install.join("hc")));
    }
    let _none = fence_for_this_thread(None);
    for env in [&on_path, &set] {
        assert_eq!(hc_program(env, None), Some(tools.join("hc")));
    }
}
