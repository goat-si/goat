use super::hc_process::{CorePlacement, core_command, in_service_cgroup, placement_for};
use super::*;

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
