//! Running sessions: their folders, their status and when they have to restart.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_engine_api::vault_fence::{
    FenceDecision, FenceRequest, FenceScope, FencedCommand, HostFence,
};
use goat2_sandbox::{FenceStatus, FenceUnavailable};

use super::super::{
    ProgramRefusal, SessionFence, SessionFenceState, SessionInput, VaultFence, ended_by,
    mcp_cache_folder, needs_restart, session_status, vault_fence_for_this_thread,
};
use super::{Host, file, link, policy_of, session};

fn start(fence: &Arc<VaultFence>, thread: &str) -> (FenceRequest, SessionFenceState) {
    let answer = fence.for_session(&session(thread));
    let state = answer.state(7).unwrap();
    match answer {
        SessionFence::Request { request, .. } => (request, state),
        other => panic!("{other:?}"),
    }
}

/// As an engine does it: the launcher's answer, then the handshake.
fn confirm(request: &FenceRequest) {
    let started = FencedCommand::new(request.clone(), "/bin/sh").spawn_std();
    let mut child = started.unwrap().confirm_blocking().unwrap();
    child.wait().unwrap();
    request.record_confirmed().unwrap();
}

/// What a session without a fault reports.
fn fenced() -> FenceStatus {
    if cfg!(target_os = "linux") {
        unavailable(FenceUnavailable::LaterServicesReachable)
    } else {
        FenceStatus::Enforced
    }
}

fn unavailable(reason: FenceUnavailable) -> FenceStatus {
    FenceStatus::Unavailable { reason }
}

#[test]
fn only_a_confirmed_full_and_current_session_is_enforced() {
    let host = Host::new();
    let fence = host.fence();
    let (request, state) = start(&fence, "t1");
    assert_eq!(
        session_status(&state, 7),
        unavailable(FenceUnavailable::Unsupported)
    );
    confirm(&request);
    assert_eq!(session_status(&state, 7), fenced());
    for other in [6, 8] {
        assert_eq!(
            session_status(&state, other),
            unavailable(FenceUnavailable::ModeChanged)
        );
    }
    request.record_failed("hard_linked_secret");
    assert_eq!(
        session_status(&state, 7),
        unavailable(FenceUnavailable::HardLinkedSecret)
    );
    let (request, state) = start(&fence, "t1");
    request.record_failed("of_a_later_version");
    assert_eq!(
        session_status(&state, 7),
        unavailable(FenceUnavailable::Unsupported)
    );
}

#[test]
fn a_confirmed_session_with_a_gap_is_not_enforced() {
    let host = Host::new();
    host.answers(Err("abstract_sockets_reachable"));
    let (request, state) = start(&host.fence(), "t1");
    confirm(&request);
    let status = session_status(&state, 7);
    assert_eq!(
        status,
        unavailable(FenceUnavailable::AbstractSocketsReachable)
    );
    assert!(!status.vault_auto_use_allowed());
}

#[test]
fn a_session_without_the_fence_reports_why() {
    let answer = SessionFence::Unavailable(FenceUnavailable::KeychainSignIn);
    let state = answer.state(1).unwrap();
    assert_eq!(
        session_status(&state, 1),
        unavailable(FenceUnavailable::KeychainSignIn)
    );
    assert_eq!(ended_by(&state), None);
    assert!(SessionFence::Off.state(1).is_none());
}

#[test]
fn an_update_ends_the_claim_of_a_running_session() {
    type Update = fn(&Host);
    let changes: [(&str, Update); 4] = [
        ("the host", |host| {
            file(&host.install.join("goat2-host"), "another host")
        }),
        ("the launcher", |host| {
            let launcher = host.install.join("goat2-sandbox-exec");
            std::fs::remove_file(&launcher).unwrap();
            file(&launcher, "launcher");
        }),
        ("a link", |host| {
            let bin = host.home.join(".local/bin/goat2-host");
            file(&host.home.join("apps/goat/versions/2/goat2-host"), "host");
            std::fs::remove_file(&bin).unwrap();
            link(&bin, &host.home.join("apps/goat/versions/2/goat2-host"));
        }),
        ("a new link", |host| {
            link(
                &host.home.join(".local/bin/goat2"),
                &host.install.join("goat2-host"),
            );
        }),
    ];
    for (what, change) in changes {
        let host = Host::new();
        link(
            &host.home.join(".local/bin/goat2-host"),
            &host.install.join("goat2-host"),
        );
        // Another installation's.
        link(
            &host.home.join(".local/bin/goat2-pen"),
            Path::new("/usr/bin/true"),
        );
        let (request, state) = start(&host.fence(), "t1");
        confirm(&request);
        std::fs::remove_file(host.home.join(".local/bin/goat2-pen")).unwrap();
        assert_eq!(ended_by(&state), None, "{what}");
        assert_eq!(session_status(&state, 7), fenced(), "{what}");
        change(&host);
        assert_eq!(
            ended_by(&state),
            Some(FenceUnavailable::InstallChanged),
            "{what}"
        );
        let changed = unavailable(FenceUnavailable::InstallChanged);
        assert_eq!(session_status(&state, 7), changed, "{what}");
    }
}

/// On macOS the fence refuses the name itself, also when the socket comes later.
#[cfg(target_os = "linux")]
#[test]
fn a_display_that_appears_later_ends_the_session() {
    let mut host = Host::new();
    let runtime = host.home.join("run");
    std::fs::create_dir(&runtime).unwrap();
    host.env.runtime_dir = Some(runtime.clone());
    let (request, state) = start(&host.fence(), "t1");
    confirm(&request);
    assert_eq!(session_status(&state, 7), fenced());
    file(&runtime.join("wayland-1"), "socket");
    let reason = FenceUnavailable::ServiceAppeared;
    assert_eq!(ended_by(&state), Some(reason));
    assert_eq!(session_status(&state, 7), unavailable(reason));
}

/// The kernel takes the cover away with the name it lies on, so the new socket is open to the session.
#[cfg(target_os = "linux")]
#[test]
fn a_display_that_starts_again_under_its_old_name_ends_the_session() {
    let mut host = Host::new();
    let runtime = host.home.join("run");
    let socket = runtime.join("wayland-0");
    file(&socket, "socket");
    host.env.runtime_dir = Some(runtime.clone());
    let (request, state) = start(&host.fence(), "t1");
    confirm(&request);
    assert_eq!(session_status(&state, 7), fenced());
    // Kept under another name, so that the new one cannot get its inode number.
    std::fs::rename(&socket, runtime.join("old")).unwrap();
    assert_eq!(
        ended_by(&state),
        None,
        "a display that is gone opens nothing"
    );
    file(&socket, "socket");
    let reason = FenceUnavailable::ServiceAppeared;
    assert_eq!(ended_by(&state), Some(reason));
    assert_eq!(session_status(&state, 7), unavailable(reason));
}

/// Each of these runs commands or programs outside the fence for whoever connects.
#[cfg(target_os = "linux")]
#[test]
fn a_service_that_starts_later_or_again_ends_the_session() {
    for name in [
        "run/docker.sock",
        "run/bus",
        "run/podman/podman.sock",
        ".docker/run/docker.sock",
    ] {
        for was_there in [false, true] {
            let what = format!("{name}, there at the start: {was_there}");
            let mut host = Host::new();
            let runtime = host.home.join("run");
            std::fs::create_dir(&runtime).unwrap();
            host.env.runtime_dir = Some(runtime);
            let socket = host.home.join(name);
            // What the policy names: the socket, or the folder that holds it.
            let folder = socket.parent().unwrap();
            let hidden = if folder == host.home.join("run") {
                &*socket
            } else {
                folder
            };
            if was_there {
                file(&socket, "socket");
            }
            let (request, state) = start(&host.fence(), "t1");
            confirm(&request);
            assert_eq!(session_status(&state, 7), fenced(), "{what}");
            if was_there {
                // Kept under another name, so that the new one cannot get its inode number.
                std::fs::rename(hidden, host.home.join("old")).unwrap();
                assert_eq!(ended_by(&state), None, "{what}: gone opens nothing");
            }
            file(&socket, "socket");
            let reason = FenceUnavailable::ServiceAppeared;
            assert_eq!(ended_by(&state), Some(reason), "{what}");
            assert_eq!(session_status(&state, 7), unavailable(reason), "{what}");
        }
    }
}

/// A socket in a folder that is covered stays covered, however often it is made again.
#[cfg(target_os = "linux")]
#[test]
fn tmux_that_starts_during_a_session_is_hidden_from_it() {
    use std::os::unix::fs::PermissionsExt;
    let mut host = Host::new();
    let parent = host.home.join("tmux");
    std::fs::create_dir(&parent).unwrap();
    host.env.tmux_tmpdir = Some(parent.clone());
    let (request, state) = start(&host.fence(), "t1");
    confirm(&request);
    let folders = goat2_sandbox::tmux_folders(Some(&parent));
    let folder = folders
        .iter()
        .find(|folder| folder.starts_with(&parent))
        .unwrap();
    assert_eq!(
        folder.metadata().unwrap().permissions().mode() & 0o777,
        0o700
    );
    file(&folder.join("default"), "socket");
    assert_eq!(ended_by(&state), None);
    assert_eq!(session_status(&state, 7), fenced());
}

/// tmux passes over a `TMUX_TMPDIR` that does not exist and uses /tmp. If GOAT made it, new clients would look there and
/// not find the server that runs.
#[cfg(target_os = "linux")]
#[test]
fn a_missing_parent_of_the_tmux_folder_is_not_made() {
    let mut host = Host::new();
    let parent = host.home.join("tmux");
    host.env.tmux_tmpdir = Some(parent.clone());
    let (request, state) = start(&host.fence(), "t1");
    confirm(&request);
    assert!(!parent.exists());
    // A person makes it and starts tmux.
    let folders = goat2_sandbox::tmux_folders(Some(&parent));
    let folder = (folders.iter())
        .find(|folder| folder.starts_with(&parent))
        .unwrap();
    file(&folder.join("default"), "socket");
    assert_eq!(ended_by(&state), Some(FenceUnavailable::ServiceAppeared));
}

/// ext4 gives a new folder the inode number of the one that was removed just before, and the cover is gone all the same.
#[cfg(target_os = "linux")]
#[test]
fn a_folder_made_again_with_its_old_inode_number_ends_the_session() {
    use std::os::unix::fs::MetadataExt;
    let host = Host::new();
    let folder = host.home.join(".docker/run");
    std::fs::create_dir_all(&folder).unwrap();
    let (request, state) = start(&host.fence(), "t1");
    confirm(&request);
    assert_eq!(ended_by(&state), None);
    let before = folder.metadata().unwrap().ino();
    // Longer than one step of the clock that the kernel stamps files with.
    // discipline-allow: test-fixed-sleep no child is involved, only the clock that stamps files has to move on
    std::thread::sleep(Duration::from_millis(50));
    std::fs::remove_dir(&folder).unwrap();
    // The lowest free number goes first, so make folders until one gets the old number. Some file systems never give it
    // out again, and then the last one has to do.
    let made = (0..500).map(|i| {
        let new = host.home.join(".docker").join(format!("new-{i}"));
        std::fs::create_dir(&new).unwrap();
        (new.metadata().unwrap().ino(), new)
    });
    let mut last = None;
    for (number, new) in made {
        last = Some((number, new));
        if number == before {
            break;
        }
    }
    let (after, new) = last.unwrap();
    std::fs::rename(new, &folder).unwrap();
    assert_eq!(
        ended_by(&state),
        Some(FenceUnavailable::ServiceAppeared),
        "inode {before}, then {after}"
    );
}

/// udev sets the time of a device such as /dev/uinput again whenever its rules run. The cover stays, so a session that
/// ended for this would end for nothing.
#[cfg(target_os = "linux")]
#[test]
fn a_new_modification_time_alone_does_not_end_the_session() {
    let mut host = Host::new();
    let runtime = host.home.join("run");
    host.env.runtime_dir = Some(runtime.clone());
    let socket = runtime.join("docker.sock");
    file(&socket, "socket");
    let (request, state) = start(&host.fence(), "t1");
    confirm(&request);
    let later = std::time::SystemTime::now() + Duration::from_secs(60);
    let opened = std::fs::File::options().write(true).open(&socket).unwrap();
    opened.set_modified(later).unwrap();
    assert_eq!(ended_by(&state), None);
    assert_eq!(session_status(&state, 7), fenced());
}

/// A host that a system service starts can run before its user signs in. Sign-in then makes the runtime folder, with the
/// session bus in it.
#[cfg(target_os = "linux")]
#[test]
fn a_runtime_folder_that_appears_after_sign_in_ends_the_session_once() {
    use std::os::unix::fs::PermissionsExt;
    let mut host = Host::new();
    // Like /run/user, where only the system makes folders.
    let users = host.home.join("users");
    std::fs::create_dir(&users).unwrap();
    let allow = |mode| {
        std::fs::set_permissions(&users, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let runtime = users.join("1000");
    host.env.runtime_dir = Some(runtime.clone());
    let fence = host.fence();
    allow(0o555);
    let (request, state) = start(&fence, "t1");
    confirm(&request);
    assert_eq!(session_status(&state, 7), fenced());
    allow(0o755);
    let bus = runtime.join("bus");
    file(&bus, "socket");
    assert_eq!(ended_by(&state), Some(FenceUnavailable::ServiceAppeared));
    drop(state);
    let policy = super::policy_of(&fence, &super::session("t1"));
    assert!(policy.hidden_sockets.contains(&bus));
    let (request, state) = start(&fence, "t1");
    confirm(&request);
    assert_eq!(ended_by(&state), None, "the next session hides it");
}

#[test]
fn a_session_gets_its_own_folders_and_no_other_session_sees_them() {
    let host = Host::new();
    let fence = host.fence();
    fence.set_port(4100);
    let account = host.data.join("provider-homes/codex-2");
    let work = [host.home.join("work"), host.home.join("more")];
    let policy = policy_of(
        &fence,
        &SessionInput {
            provider_home: Some(&account),
            workspaces: &work,
            ..session("t1")
        },
    );
    let own = [
        host.data.join("threads/t1/artifacts"),
        mcp_cache_folder(&host.data, "t1").unwrap(),
        account.clone(),
        host.data.join("agent-downloads"),
    ];
    assert_eq!(policy.workspaces, work);
    assert_eq!(policy.denied_loopback_ports, [4100]);

    let (_request, _state) = start(&fence, "t1");
    std::fs::create_dir_all(&own[1]).unwrap();
    let plan = policy.plan().unwrap();
    let other = policy_of(&fence, &session("t2")).plan().unwrap();
    for (folder, shared) in own.iter().zip([false, false, false, true]) {
        assert!(folder.is_dir(), "{folder:?}");
        assert!(!plan.protects(folder), "{folder:?}");
        assert_eq!(!other.protects(folder), shared, "{folder:?}");
    }
    assert!(plan.protects(&host.data.join("threads/t1/goat.jsonl")));
    assert!(plan.protects(&host.data.join("cache/other")));
    // What the MCP servers of sessions without a fence use, and the key behind the names of all lists.
    assert!(plan.protects(&host.data.join("cache/mcp-lazy/mcp-events.jsonl")));
    assert!(plan.protects(&host.data.join("keys/mcp-lazy.key")));
}

#[test]
fn a_session_without_a_usable_folder_does_not_start() {
    let host = Host::new();
    let fence = host.fence();
    for thread in ["..", ".", "", "a/b", "/abs"] {
        assert!(mcp_cache_folder(&host.data, thread).is_none(), "{thread:?}");
        let answer = fence.for_session(&session(thread));
        assert!(
            matches!(answer, SessionFence::Refuse(_)),
            "{thread:?}: {answer:?}"
        );
    }
    // A thread that was deleted is not made again.
    let answer = fence.for_session(&session("gone"));
    assert!(matches!(answer, SessionFence::Refuse(_)), "{answer:?}");
    assert!(!host.data.join("threads/gone").exists());
    // Whoever put a link there chose where the session writes.
    link(&host.data.join("threads/t1/artifacts"), &host.home);
    let answer = fence.for_session(&session("t1"));
    assert!(matches!(answer, SessionFence::Refuse(_)), "{answer:?}");
}

#[test]
fn the_folder_for_mcp_servers_goes_with_the_last_session_of_the_thread() {
    let host = Host::new();
    let fence = host.fence();
    let folder = mcp_cache_folder(&host.data, "t1").unwrap();
    let (_, old) = start(&fence, "t1");
    file(&folder.join("tools.json"), "list");
    let (_, new) = start(&fence, "t1");
    drop(old);
    assert!(
        folder.join("tools.json").exists(),
        "the next process of the thread uses it"
    );
    drop(new);
    assert!(!folder.exists());
}

/// GOAT itself updates a program while a session runs that began when it was away.
#[tokio::test]
async fn an_unfenced_start_waits_for_sessions_that_could_change_the_program() {
    let host = Host::new();
    let fence = host.fence();
    let _installed = vault_fence_for_this_thread(Some(fence.clone()));
    let program = host.home.join("own/claude");
    file(&program, "native");
    (fence.programs)
        .record(&host.path(&["own"]), host.chosen.clone())
        .unwrap();
    std::fs::remove_file(&program).unwrap();
    let (_, state) = start(&fence, "t1");
    assert!(!needs_restart(&state));
    file(&program, "native");
    fence.program_updated("claude", &program);
    let running = ProgramRefusal::AgentsRunning {
        program: program.clone(),
    };
    assert_eq!(fence.unfenced_start(&program, None), Err(running.clone()));
    assert!(needs_restart(&state));
    assert!(
        fence.agent_writable(&program),
        "the running session could still change it"
    );

    // A session that starts now finds it read-only and is in nobody's way.
    let (_, later) = start(&fence, "t2");
    assert!(!needs_restart(&later));
    let at_once = fence.unfenced_start_within(&program, Duration::ZERO).await;
    assert_eq!(at_once, Err(running));

    let limit = Duration::from_secs(60);
    let waiting = fence.unfenced_start_within(&program, limit);
    let ended = async {
        tokio::task::yield_now().await;
        drop(state);
    };
    let (started, ()) = tokio::join!(waiting, ended);
    assert_eq!(started.unwrap().unwrap().program, program);
    assert!(!fence.agent_writable(&program));
}

#[test]
fn a_changed_setting_restarts_fenced_sessions() {
    let host = Host::new();
    let fence = host.fence();
    let (_, state) = start(&fence, "t1");
    let plain = SessionFence::Unavailable(FenceUnavailable::ProviderUnsupported);
    let plain = plain.state(1).unwrap();
    {
        let _on = vault_fence_for_this_thread(Some(fence.clone()));
        assert!(!needs_restart(&state) && !needs_restart(&plain));
    }
    {
        let _off = vault_fence_for_this_thread(None);
        assert!(needs_restart(&state) && !needs_restart(&plain));
    }
    let _on_again = vault_fence_for_this_thread(Some(host.fence()));
    assert!(needs_restart(&state));
}

/// Needs the launcher of this checkout.
#[test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
fn the_real_launcher_keeps_a_recorded_program_unchanged() {
    let host = Host::new();
    let launcher = std::env::current_exe().unwrap();
    let launcher = launcher
        .ancestors()
        .nth(2)
        .unwrap()
        .join("goat2-sandbox-exec");
    std::fs::copy(launcher, host.install.join("goat2-sandbox-exec")).unwrap();
    let version = host.home.join(".local/share/claude/versions/1");
    file(&version, "native");
    let found = host.home.join(".local/bin/claude");
    link(&found, &version);
    let mut config = host.config();
    config.probe = Arc::new(goat2_engine_api::vault_fence::probe_machine);
    let fence = VaultFence::new(config);
    let path = host.path(&[".local/bin"]);
    (fence.programs.record(&path, host.chosen.clone())).unwrap();
    file(&host.data.join("secrets/a"), "canary");
    let own = mcp_cache_folder(&host.data, "t1").unwrap();
    let other = mcp_cache_folder(&host.data, "t2").unwrap();
    let (_, _other) = start(&fence, "t2");
    file(&other.join("tools.json"), "canary");
    let script = format!(
        "cd {home}; rm .local/bin/claude; ln -sf /bin/sh .local/bin/claude; echo x > .local/bin/claude; \
         mv .local/bin moved; echo x > .local/share/claude/versions/2; cat .goat2/secrets/a {other}/tools.json; \
         echo made > .local/bin/new-tool; echo made > {own}/tools.json; echo end",
        home = host.home.display(),
        other = other.display(),
        own = own.display(),
    );
    let run = |request: FenceRequest| {
        let mut command = FencedCommand::new(request, "/bin/sh").args(["-c", &script]);
        command.as_std_mut().current_dir(&host.home);
        let child = command.spawn_std().unwrap().confirm_blocking().unwrap();
        child.wait_with_output().unwrap()
    };
    let (request, _state) = start(&fence, "t1");
    let output = run(request);
    let said = String::from_utf8_lossy(&output.stdout);
    assert_eq!(said, "end\n", "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(std::fs::read_link(&found).unwrap(), version);
    assert_eq!(std::fs::read_to_string(&version).unwrap(), "native");
    assert!(!host.home.join(".local/share/claude/versions/2").exists());
    assert!(host.home.join(".local/bin/new-tool").exists());
    assert!(own.join("tools.json").exists());
    assert!(matches!(
        fence.decide(FenceScope::Startup),
        FenceDecision::Fenced(_)
    ));
}

/// The host can start before its user signs in, and GOAT's terminals use the runtime folder as soon as it is there.
#[test]
fn the_terminal_folder_in_a_later_runtime_folder_is_required_too() {
    let mut host = Host::new();
    let runtime = host.home.join("run");
    host.env.runtime_dir = Some(runtime.clone());
    let fence = host.fence();
    policy_of(&fence, &session("t1"));
    assert!(!runtime.exists(), "only the system makes it");
    std::fs::create_dir(&runtime).unwrap();
    let policy = policy_of(&fence, &session("t2"));
    let folder = runtime.join("herdr-core");
    assert!(folder.is_dir());
    assert!(
        policy.required_folders.contains(&folder),
        "{:?}",
        policy.required_folders
    );
}

#[test]
fn a_folder_that_could_not_be_made_once_is_tried_again() {
    let host = Host::new();
    let parent = host.home.join(if cfg!(target_os = "macos") {
        "Library"
    } else {
        ".config"
    });
    file(&parent, "in the way");
    let fence = host.fence();
    assert!(matches!(
        fence.for_session(&session("t1")),
        SessionFence::Refuse(_)
    ));
    std::fs::remove_file(&parent).unwrap();
    start(&fence, "t1");
}

/// An agent can take away the permission to look before GOAT looks.
#[test]
fn a_name_that_cannot_be_looked_up_any_more_counts_as_a_change() {
    use std::os::unix::fs::PermissionsExt;

    use super::super::records::HiddenPlaces;
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("run");
    std::fs::create_dir(&folder).unwrap();
    let names = [folder.join("docker.sock")];
    let places = HiddenPlaces::of(&names);
    assert!(!places.has_new(&[]));
    let allow = |mode| {
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(0o000);
    let (is_new, later) = (places.has_new(&[]), HiddenPlaces::of(&names));
    let is_new_later = later.has_new(&[]);
    allow(0o700);
    assert!(is_new);
    assert!(!is_new_later, "the next session does not end for it again");
}

#[cfg(target_os = "linux")]
#[test]
fn a_session_on_linux_never_allows_automatic_use() {
    let host = Host::new();
    let (request, state) = start(&host.fence(), "t1");
    confirm(&request);
    assert!(!session_status(&state, 7).vault_auto_use_allowed());
}
