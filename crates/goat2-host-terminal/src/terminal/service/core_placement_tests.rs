use super::hc_process::{CorePlacement, core_command, in_service_cgroup, placement_for};
use super::*;

#[cfg(unix)]
#[tokio::test]
async fn hc_listens_where_this_host_connects() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("hc");
    let said = dir.path().join("said");
    let script = format!(
        "#!/bin/sh\necho \"$2 $HC_SOCKET\" >> '{}'\n",
        said.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();
    let socket = Path::new("/run/user/7/herdr-core/default.sock");
    super::hc_process::start_core(&program, socket)
        .await
        .unwrap();
    super::hc_process::run_core_command(&program, "restart", socket)
        .await
        .unwrap();
    let said = std::fs::read_to_string(said).unwrap();
    let socket = socket.display();
    assert_eq!(said, format!("start {socket}\nrestart {socket}\n"));
}

#[test]
fn hc_runs_in_its_own_scope_only_from_inside_a_systemd_service() {
    let service = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/goat2-host.service\n";
    let session = "0::/user.slice/user-1000.slice/session-3.scope\n";
    let manager =
        "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-gnome-goat2-77.scope\n";
    assert!(in_service_cgroup(service));
    assert!(!in_service_cgroup(session));
    assert!(!in_service_cgroup(manager));
    let run = || Some(PathBuf::from("/usr/bin/systemd-run"));
    assert_eq!(
        placement_for(Some(service), true, run(), None),
        CorePlacement::Scope {
            systemd_run: PathBuf::from("/usr/bin/systemd-run"),
            runtime_dir: None
        }
    );
    for (cgroup, bus, systemd_run) in [
        (Some(session), true, run()),
        (Some(manager), true, run()),
        (Some(service), false, run()),
        (Some(service), true, None),
        (None, true, run()),
    ] {
        assert_eq!(
            placement_for(cgroup, bus, systemd_run, None),
            CorePlacement::Here,
            "{cgroup:?} {bus}"
        );
    }

    let scope = CorePlacement::Scope {
        systemd_run: PathBuf::from("/usr/bin/systemd-run"),
        runtime_dir: Some(PathBuf::from("/run/user/1000")),
    };
    let command = core_command(Path::new("/data/bin/hc"), "restart", &scope);
    let std = command.as_std();
    assert_eq!(std.get_program(), "/usr/bin/systemd-run");
    let args: Vec<_> = std
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        &args[..5],
        ["--user", "--scope", "--collect", "--quiet", "--unit"]
    );
    assert!(args[5].starts_with("goat2-hc-"), "{args:?}");
    assert_eq!(&args[6..], ["--", "/data/bin/hc", "server", "restart"]);
    // Two calls in the same millisecond still name different scopes (systemd refuses a loaded name).
    let again = core_command(Path::new("/data/bin/hc"), "start", &scope);
    let again_unit = again.as_std().get_args().nth(5).unwrap().to_owned();
    assert_ne!(again_unit.to_string_lossy(), args[5], "{args:?}");
    assert!(
        std.get_envs()
            .any(|(k, v)| k == "XDG_RUNTIME_DIR"
                && v == Some(std::ffi::OsStr::new("/run/user/1000")))
    );
    let here = core_command(Path::new("/data/bin/hc"), "start", &CorePlacement::Here);
    assert_eq!(here.as_std().get_program(), "/data/bin/hc");
    let args: Vec<_> = here.as_std().get_args().collect();
    assert_eq!(args, ["server", "start"]);
}

#[test]
fn embedded_core_drops_inherited_vte_version() {
    for placement in [
        CorePlacement::Here,
        CorePlacement::Scope {
            systemd_run: "systemd-run".into(),
            runtime_dir: None,
        },
    ] {
        let command = core_command(Path::new("hc"), "start", &placement);
        for key_name in [
            "VTE_VERSION",
            "NO_COLOR",
            "COLORFGBG",
            "TERM_PROGRAM",
            "TERM_PROGRAM_VERSION",
        ] {
            assert!(
                command
                    .as_std()
                    .get_envs()
                    .any(|(k, v)| k == key_name && v.is_none()),
                "{key_name}"
            );
        }
    }
}

#[test]
fn wsl_restore_and_delete_match_share_aliases_lexically() {
    use super::close::{is_missing_managed_worktree, path_within};
    let root = Path::new(r"\\wsl$\Ubuntu\home\my link");
    let cwd = r"\\?\UNC\wsl.localhost\Ubuntu\home\my link\project files";
    assert!(path_within(Path::new(cwd), root));
    assert!(!path_within(
        Path::new(r"\\wsl$\Ubuntu\home\my links"),
        root
    ));
    assert!(!is_missing_managed_worktree(
        cwd,
        &normalize_path_for_match(root)
    ));
}
