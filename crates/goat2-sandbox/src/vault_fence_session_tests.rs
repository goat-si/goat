//! What a policy adds for one session: its work folders, startup files, and the sockets of displays, containers and
//! terminals. Also the programs that put up the fence of the next one.

use std::os::unix::fs::symlink;

use super::tests::{Home, hide, refused};
use super::*;

/// The policy of a session that works in workspaces.
fn working_in(home: &Home, workspaces: &[PathBuf]) -> VaultFencePolicy {
    VaultFencePolicy {
        workspaces: workspaces.to_vec(),
        ..home.policy(&home.path.join(".goat2"))
    }
}

fn protects(plan: &FencePlan, path: &Path) -> bool {
    plan.mounts
        .contains(&FenceMount::Protect { path: path.into() })
}

#[test]
fn a_link_of_a_data_folder_that_takes_a_work_folder_away_is_named() {
    // The link, where it leads and the work folder.
    for (link, target, workspace) in [
        (".goat2-release", "code/app", "code/app"),
        (".goat2-release", "code", "code/app"),
        (".goat2-release", "code/app/inner", "code/app"),
        (".goat2-release/skills", "code/app", "code/app"),
        (".goat2-release/skills", "code", "code/app"),
        (".goat2-release/skills", "code/app/inner", "code/app"),
        (".goat2-release/secrets", "code/app", "code/app"),
        (".goat2-release/secrets", "code/app/inner", "code/app"),
        (".goat2/skills", "code/app/inner", "code/app"),
        (".goat2/secrets", "code/app/inner", "code/app"),
    ] {
        let home = Home::new();
        home.dir(".goat2/worktrees");
        home.dir("code/app/inner");
        let link = home.path.join(link);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(home.path.join(target), &link).unwrap();
        let workspace = home.path.join(workspace);

        let refusal = home
            .plan(&working_in(&home, std::slice::from_ref(&workspace)))
            .expect_err(&format!("{link:?} to {target}"));
        assert_eq!(refusal.reason, FenceUnavailable::WorkspaceInDataFolder);
        assert!(refusal.detail.contains(&format!("{link:?}")), "{refusal}");

        // Another session is not affected.
        let other = home.dir("elsewhere");
        home.plan(&working_in(&home, &[other])).unwrap();
        // One work folder of several is enough.
        let both = [home.path.join("elsewhere"), workspace];
        assert!(home.plan(&working_in(&home, &both)).is_err());
    }
}

#[test]
fn a_work_folder_that_is_itself_hidden_is_refused() {
    let home = Home::new();
    let hidden = home.dir(".goat2/claude-home");
    let refusal = home.plan(&working_in(&home, &[hidden])).unwrap_err();
    assert_eq!(refusal.reason, FenceUnavailable::WorkspaceInDataFolder);
}

#[test]
fn links_that_take_nothing_away_from_a_work_folder_refuse_nothing() {
    // Managed worktrees on another disk.
    let home = Home::new();
    home.dir(".goat2");
    let worktree = home.dir("disk/worktrees/w1");
    symlink(
        home.path.join("disk/worktrees"),
        home.path.join(".goat2/worktrees"),
    )
    .unwrap();
    home.plan(&working_in(&home, &[worktree])).unwrap();

    // The whole data folder on another disk, and a session in the home folder.
    let home = Home::new();
    let worktree = home.dir("disk/goat/worktrees/w1");
    symlink(home.path.join("disk/goat"), home.path.join(".goat2")).unwrap();
    home.plan(&working_in(&home, &[worktree, home.path.clone()]))
        .unwrap();

    // Planted between data folders: only the link is hidden.
    let home = Home::new();
    let worktree = home.dir(".goat2/worktrees/w1");
    symlink(&worktree, home.path.join(".goat2-release")).unwrap();
    home.plan(&working_in(&home, &[worktree, home.path.clone()]))
        .unwrap();

    // One that would hide the home folder is no data folder.
    let home = Home::new();
    home.dir(".goat2");
    symlink(&home.path, home.path.join(".goat2-release")).unwrap();
    home.plan(&working_in(&home, std::slice::from_ref(&home.path)))
        .unwrap();
}

#[test]
fn startup_files_are_read_only_and_missing_ones_are_named() {
    let home = Home::new();
    let data = home.dir(".goat2");
    let zshrc = home.file(".zshrc");
    let real = home.file("dotfiles/profile");
    let link = home.path.join(".profile");
    symlink("dotfiles/profile", &link).unwrap();
    symlink("dotfiles/missing", home.path.join(".zprofile")).unwrap();
    let zdotdir = home.dir("zsh");
    let policy = VaultFencePolicy::for_host(&FenceInputs {
        zdotdir: Some(&zdotdir),
        ..home.inputs(&home.recorded(&data))
    })
    .unwrap();
    let plan = home.plan(&policy).unwrap();
    assert!(protects(&plan, &zshrc));
    assert!(protects(&plan, &real));
    assert!(!protects(&plan, &link));
    // Whoever replaces the link or the folder of its target decides what the shell reads.
    for (path, link) in [(link.clone(), true), (home.path.join("dotfiles"), false)] {
        assert!(plan.mounts.contains(&FenceMount::Pin { path, link }));
    }
    for name in [
        ".zshrc",
        ".profile",
        "dotfiles/profile",
        ".zshenv",
        "dotfiles/missing",
        "zsh/.zshrc",
        "zsh/.zlogout",
        ".config/fish",
        ".ssh/authorized_keys",
        ".ssh/config",
    ] {
        assert!(plan.startup.contains(&home.path.join(name)), "{name}");
    }
    // Neither folder exists, and one prepared elsewhere could be moved there.
    for name in [".config", ".ssh"] {
        assert!(
            plan.missing_parents.contains(&home.path.join(name)),
            "{name}"
        );
    }
    assert!(!plan.missing_parents.contains(&home.path));
    let services = if cfg!(target_os = "macos") {
        "Library/LaunchAgents"
    } else {
        ".config/systemd/user"
    };
    assert!(plan.startup.contains(&home.path.join(services)));
}

/// Whoever makes one of these folders as a link decides where a service that starts later puts its socket.
#[test]
fn folders_above_a_socket_that_is_not_there_are_named() {
    let home = Home::new();
    home.dir(".goat2");
    home.dir(".local");
    symlink("elsewhere", home.path.join(".rd")).unwrap();
    let plan = home.plan(&home.policy(&home.path.join(".goat2"))).unwrap();
    for name in [
        ".docker",
        ".orbstack",
        ".local/share",
        ".local/share/containers",
    ] {
        assert!(
            plan.missing_parents.contains(&home.path.join(name)),
            "{name}"
        );
    }
    assert!(!plan.missing_parents.contains(&home.path.join(".local")));
    for name in [".docker/run", ".colima", "elsewhere"] {
        assert!(plan.denied.contains(&home.path.join(name)), "{name}");
    }
}

/// A person keeps the settings elsewhere, and that folder is not there now.
#[test]
fn a_folder_that_is_a_link_to_nothing_protects_what_it_leads_to() {
    let home = Home::new();
    home.dir(".goat2");
    symlink("dot/ssh", home.path.join(".ssh")).unwrap();
    let plan = home.plan(&home.policy(&home.path.join(".goat2"))).unwrap();
    for name in [".ssh", "dot/ssh/config", "dot/ssh/authorized_keys"] {
        assert!(plan.startup.contains(&home.path.join(name)), "{name}");
    }
    for name in ["dot", "dot/ssh"] {
        assert!(
            plan.missing_parents.contains(&home.path.join(name)),
            "{name}"
        );
    }
}

/// A session on Linux can create a missing startup file, also as a link. That must not stop or cripple the next one.
#[test]
fn a_startup_file_that_leads_to_the_home_folder_does_not_make_it_read_only() {
    let home = Home::new();
    home.dir(".goat2/worktrees");
    home.dir(".config");
    for target in [home.path.clone(), home.path.join(".goat2/worktrees")] {
        let link = home.path.join(".config/fish");
        symlink(&target, &link).unwrap();
        let plan = home.plan(&home.policy(&home.path.join(".goat2"))).unwrap();
        assert!(!protects(&plan, &target));
        assert!(plan.startup.contains(&link));
        assert!(!plan.startup.contains(&target));
        std::fs::remove_file(link).unwrap();
    }
}

#[test]
fn container_and_terminal_sockets_are_hidden() {
    let home = Home::new();
    let data = home.dir(".goat2");
    let policy = VaultFencePolicy::for_host(&FenceInputs {
        runtime_dir: Some(Path::new("/run/user/7")),
        tmux_tmpdir: Some(Path::new("/scratch")),
        ..home.inputs(&home.recorded(&data))
    })
    .unwrap();
    // SAFETY: infallible query.
    let uid = unsafe { libc::geteuid() };
    for path in [
        "/var/run/docker.sock".into(),
        "/run/docker.sock".into(),
        "/run/podman".into(),
        "/run/containerd".into(),
        "/run/user/7/docker.sock".into(),
        "/run/user/7/podman".into(),
        "/run/user/7/at-spi".into(),
        format!("/tmp/tmux-{uid}"),
        format!("/scratch/tmux-{uid}"),
    ] {
        assert!(
            policy.hidden_sockets.contains(&path.clone().into()),
            "{path}"
        );
    }
    for name in [
        ".docker/run",
        ".docker/desktop",
        ".colima",
        ".orbstack/run",
        ".rd",
        ".local/share/containers/podman/machine",
    ] {
        assert!(
            policy.hidden_sockets.contains(&home.path.join(name)),
            "{name}"
        );
    }
}

#[test]
fn the_sockets_of_every_display_are_found_and_hidden() {
    let home = Home::new();
    let data = home.dir(".goat2");
    let runtime = home.dir("runtime");
    for name in ["wayland-0", "wayland-1", "other"] {
        home.file(&format!("runtime/{name}"));
    }
    let xquartz = home.file("launchd.x/org.xquartz:0");
    let elsewhere = home.file("elsewhere/wayland");
    let find = |display: &str, wayland: &Path| {
        display_sockets(Some(&runtime), Some(display), wayland.to_str()).unwrap()
    };
    let found = find(&format!("{}.1", xquartz.display()), &elsewhere);
    for path in [
        &runtime.join("wayland-0"),
        &runtime.join("wayland-1"),
        &xquartz,
        &elsewhere,
    ] {
        assert!(found.contains(path), "{path:?}");
    }
    assert!(!found.contains(&runtime.join("other")));
    assert!(find(&format!("unix:{}", xquartz.display()), &elsewhere).contains(&xquartz));
    assert!(find(":0", Path::new("other")).contains(&runtime.join("other")));
    let x11 = Path::new("/tmp/.X11-unix");
    assert_eq!(find(":0", &elsewhere).contains(&x11.into()), x11.exists());
    // Nothing is there, so nothing is said to be.
    assert!(!find("/nowhere:0", Path::new("missing")).contains(&"/nowhere:0".into()));

    let policy = VaultFencePolicy::for_host(&FenceInputs {
        runtime_dir: Some(&runtime),
        display: Some("build-host:10.0"),
        ..home.inputs(&home.recorded(&data))
    })
    .unwrap();
    assert!(policy.hidden_sockets.contains(&runtime.join("wayland-1")));
    // The folder of X11 sockets by name, because a display can start later.
    assert!(policy.hidden_sockets.contains(&x11.into()));
    // A display over TCP, as ssh forwards it.
    assert_eq!(policy.denied_loopback_ports, [4100, 6010]);
}

#[test]
fn the_folder_of_the_terminal_socket_must_be_there_from_the_start() {
    let home = Home::new();
    let policy = home.policy(&home.dir(".goat2"));
    let folder = &home.terminal[0];
    let plan = home.plan(&policy).unwrap();
    assert!(plan.denied.contains(folder));
    assert!((plan.mounts).contains(&hide(folder.clone(), HiddenKind::Folder)));

    std::fs::remove_dir(folder).unwrap();
    refused(
        home.plan(&policy),
        FenceUnavailable::Unsupported,
        "herdr-core",
    );
    symlink(&home.path, folder).unwrap();
    refused(
        home.plan(&policy),
        FenceUnavailable::Unsupported,
        "herdr-core",
    );
    std::fs::remove_file(folder).unwrap();
    std::fs::write(folder, "").unwrap();
    refused(
        home.plan(&policy),
        FenceUnavailable::Unsupported,
        "herdr-core",
    );
}

#[test]
fn a_second_name_of_the_host_or_the_launcher_must_be_read_only_too() {
    let home = Home::new();
    let data = home.dir(".goat2");
    let launcher = home.host.with_file_name("launcher");
    let check = || {
        let plan = home.plan(&home.policy(&data)).unwrap();
        plan.require_protected(Ok(launcher.clone()))
    };
    // Cargo keeps a second name in the same folder.
    let deps = home.dir("install/deps");
    std::fs::hard_link(&launcher, deps.join("launcher-1")).unwrap();
    std::fs::hard_link(&home.host, deps.join("host-1")).unwrap();
    check().unwrap();
    for program in [&launcher, &home.host] {
        let second = home.path.join("second");
        std::fs::hard_link(program, &second).unwrap();
        let refusal = check().unwrap_err();
        assert!(refusal.detail.contains("3 names"), "{refusal}");
        std::fs::remove_file(second).unwrap();
    }
    check().unwrap();

    // A host that runs from another place than the policy protects.
    let mut policy = home.policy(&data);
    policy.host_program = home.file("elsewhere/goat2-host");
    let plan = home.plan(&policy).unwrap();
    let refusal = plan.require_protected(Ok(launcher)).unwrap_err();
    assert!(refusal.detail.contains("the host"), "{refusal}");
}

/// Programs that a host starts without the fence read these.
#[test]
fn settings_of_aws_and_op_are_protected_like_startup_files() {
    let home = Home::new();
    let env = ToolEnv {
        home: Some(&home.path),
        aws_config_file: Some(Path::new("~/own/config")),
        aws_credentials_file: Some(Path::new("relative")),
        op_config_dir: Some(Path::new("/dev/null")),
        config_home: Some(&home.path.join(".config")),
    };
    let aws = env.aws_settings();
    let op = env.op_settings();
    let in_home = |names: &[&str]| -> Vec<PathBuf> {
        names.iter().map(|name| home.path.join(name)).collect()
    };
    assert_eq!(aws[0], home.path.join("own/config"));
    assert_eq!(aws[1], Path::new("relative"));
    assert_eq!(
        aws[2..],
        in_home(&[".aws/config", ".aws/credentials", ".aws/cli"])
    );
    assert_eq!(op[0], Path::new("/dev/null"));
    assert_eq!(op[1..], in_home(&[".op", ".config/.op", ".config/op"]));

    home.file(".aws/config");
    let data_dir = home.dir(".goat2");
    let recorded = home.recorded(&data_dir);
    let policy = VaultFencePolicy::for_host(&FenceInputs {
        settings_paths: &[aws.clone(), op.clone(), vec!["/tmp/../x".into()]].concat(),
        ..home.inputs(&recorded)
    });
    // A policy with one that cannot be named would refuse every start.
    let policy = policy.unwrap();
    for left_out in ["relative", "/dev/null", "/tmp/../x"] {
        assert!(
            !policy.startup_paths.contains(&left_out.into()),
            "{left_out}"
        );
    }
    let plan = home.plan(&policy).unwrap();
    assert!(plan.protects(&home.path.join(".aws/config")));
    for name in aws
        .iter()
        .chain(&op)
        .filter(|name| name.starts_with(&home.path))
    {
        assert!(plan.startup.contains(name), "{name:?}");
    }
    assert!(plan.missing_parents.contains(&home.path.join("own")));
}
