//! The setting, the machine and the records of this host.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Barrier, Mutex};

use goat2_contracts::{RuntimeMode, RuntimeModeKnown};
use goat2_engine_api::vault_fence::{
    FenceDecision, FenceScope, FolderList, HostFence, HostFolder, VaultFenceSupport,
};

use super::super::fence::Able;
use super::super::{SessionFence, SessionInput, VAULT_FENCE_OFFERED, for_session};
use super::super::{current, vault_fence_for_this_thread};
use super::{Host, file, link, policy_of, session};

fn word(fence: &SessionFence) -> String {
    match fence {
        SessionFence::Off => "off".into(),
        SessionFence::Request { full: true, .. } => "fenced".into(),
        SessionFence::Request { full: false, .. } => "fenced, with a gap".into(),
        SessionFence::Unavailable(reason) => format!("plain: {}", reason.code()),
        SessionFence::Refuse(_) => "refused".into(),
    }
}

/// Setting, access mode, driver and what the launcher said.
#[test]
fn a_session_is_fenced_only_when_everything_allows_it() {
    use VaultFenceSupport::{KeychainSignIn, Supported, Unsupported};
    const FULL: &str = "full-access";
    let no_namespace = Err("user_namespace_blocked");
    for (on, mode, support, launcher, expected) in [
        (false, FULL, Supported, Ok(()), "off"),
        (false, "auto", Unsupported, no_namespace, "off"),
        (true, FULL, Supported, Ok(()), "fenced"),
        (
            true,
            FULL,
            Supported,
            Err("abstract_sockets_reachable"),
            "fenced, with a gap",
        ),
        (
            true,
            FULL,
            KeychainSignIn,
            Ok(()),
            "plain: keychain_sign_in",
        ),
        (
            true,
            FULL,
            Unsupported,
            Ok(()),
            "plain: provider_unsupported",
        ),
        (true, "auto", Supported, Ok(()), "plain: access_mode"),
        (
            true,
            "approval-required",
            Supported,
            Ok(()),
            "plain: access_mode",
        ),
        (
            true,
            "a-later-mode",
            Supported,
            Ok(()),
            "plain: access_mode",
        ),
        (
            true,
            FULL,
            Supported,
            no_namespace,
            "plain: user_namespace_blocked",
        ),
        (
            true,
            FULL,
            Supported,
            Err("kernel_too_old"),
            "plain: kernel_too_old",
        ),
        (
            true,
            FULL,
            Supported,
            Err("system_unsupported"),
            "plain: system_unsupported",
        ),
        // About paths, not known here, or no answer at all.
        (true, FULL, Supported, Err("unsupported"), "refused"),
        (true, FULL, Supported, Err("hard_linked_secret"), "refused"),
        (true, FULL, Supported, Err("of_a_later_version"), "refused"),
        // Nobody is held back then, so these start as before.
        (
            true,
            FULL,
            KeychainSignIn,
            Err("unsupported"),
            "plain: keychain_sign_in",
        ),
        (
            true,
            "auto",
            Supported,
            Err("unsupported"),
            "plain: access_mode",
        ),
    ] {
        let host = Host::new();
        host.answers(launcher);
        let _installed = vault_fence_for_this_thread(on.then(|| host.fence()));
        let mode: RuntimeMode = serde_json::from_value(mode.into()).unwrap();
        let input = SessionInput {
            mode: &mode,
            support,
            ..session("t1")
        };
        let answer = for_session(&input);
        assert_eq!(
            word(&answer),
            expected,
            "{on} {mode:?} {support:?} {launcher:?}"
        );
        if !on {
            assert_eq!(host.asked(), 0);
        }
    }
}

#[test]
fn a_person_can_turn_it_on_and_until_then_there_is_none() {
    const { assert!(VAULT_FENCE_OFFERED) };
    assert!(current().is_none());
}

#[test]
fn a_host_without_a_launcher_beside_it_asks_no_other_one() {
    let host = Host::new();
    std::fs::remove_file(host.install.join("goat2-sandbox-exec")).unwrap();
    // The start of an ordinary sandbox would find this one on PATH. It is a link's folder here, as in ~/.local/bin.
    let bin = host.home.join(".local/bin");
    file(&bin.join("goat2-sandbox-exec"), "planted");
    link(&bin.join("goat2-host"), &host.install.join("goat2-host"));
    let mut config = host.config();
    config.host_program = Some(bin.join("goat2-host"));
    let fence = super::super::VaultFence::new(config);
    assert_eq!(
        word(&fence.for_session(&session("t1"))),
        "plain: launcher_missing"
    );
    assert_eq!(fence.decide(FenceScope::Startup), FenceDecision::Plain);
    assert_eq!(host.asked(), 0);
    assert!(
        !host.home.join(".goat2-dev").exists(),
        "nothing is made for a fence that cannot be"
    );
}

#[test]
fn a_machine_that_cannot_fence_answers_like_a_host_without_the_setting() {
    let host = Host::new();
    host.answers(Err("user_namespace_blocked"));
    let fence = host.fence();
    fence.set_port(4100);
    let program = host.home.join("bin/tool");
    file(&program, "tool");
    assert_eq!(fence.decide(FenceScope::Startup), FenceDecision::Plain);
    assert_eq!(fence.folders(), FolderList::default());
    assert!(fence.denied_ports().is_empty());
    assert!(!fence.agent_writable(&program));
    assert_eq!(fence.unfenced_start(&program, &[], None), Ok(None));
    assert!(fence.sign_in_check(&program, &[]).unwrap().is_none());
    assert_eq!(
        host.asked(),
        1,
        "the answer is about the machine and is kept"
    );
}

#[test]
fn an_unknown_answer_refuses_and_is_asked_again() {
    let host = Host::new();
    host.answers(Err("unsupported"));
    let fence = host.fence();
    for asked in 1..=2 {
        let FenceDecision::Refuse(error) = fence.decide(FenceScope::Startup) else {
            panic!("it must not start");
        };
        assert_eq!(
            (error.failure.code(), error.detail()),
            ("unsupported", "said the launcher")
        );
        assert_eq!(host.asked(), asked);
    }
    host.answers(Ok(()));
    for _ in 0..2 {
        assert!(matches!(
            fence.decide(FenceScope::Startup),
            FenceDecision::Fenced(_)
        ));
    }
    assert_eq!(host.asked(), 3);
}

/// Starts that wait for one question all take its answer.
#[test]
fn only_one_start_at_a_time_asks_an_unknown_machine() {
    const STARTS: usize = 4;
    let host = Host::new();
    let mut config = host.config();
    let (entered, entered_rx) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel::<()>();
    let (asked, release_rx) = (host.asked.clone(), Mutex::new(release_rx));
    config.probe = Arc::new(move |_| {
        if asked.fetch_add(1, Ordering::SeqCst) == 0 {
            entered.send(()).unwrap();
            let _ = release_rx.lock().unwrap().recv();
        }
        Err(goat2_engine_api::vault_fence::FenceFailure::TimedOut.into())
    });
    let fence = super::super::VaultFence::new(config);
    let waiting = Arc::new(Barrier::new(STARTS));
    std::thread::scope(|scope| {
        let first = scope.spawn(|| fence.decide(FenceScope::Startup));
        let limit = std::time::Duration::from_secs(10);
        entered_rx
            .recv_timeout(limit)
            .expect("the machine is asked");
        let others: Vec<_> = (1..STARTS)
            .map(|_| {
                let (fence, waiting) = (&fence, waiting.clone());
                scope.spawn(move || {
                    // Taken before the first answer is there, as a start that has to wait does.
                    let ticket = fence.machine.ticket();
                    waiting.wait();
                    fence.machine.answer_after(ticket)
                })
            })
            .collect();
        waiting.wait();
        release.send(()).unwrap();
        assert!(matches!(first.join().unwrap(), FenceDecision::Refuse(_)));
        for other in others {
            other.join().unwrap();
        }
    });
    assert_eq!(host.asked(), 1);
}

#[test]
fn turning_it_on_makes_the_folders_that_could_not_be_hidden_later() {
    let host = Host::new();
    host.fence().prepare();
    for name in [".goat2-dev", ".goat2-release", ".local/state/herdr-core"] {
        use std::os::unix::fs::PermissionsExt;
        let meta = host.home.join(name).metadata().expect(name);
        assert_eq!(meta.permissions().mode() & 0o777, 0o700, "{name}");
    }
    let sign_in = if cfg!(target_os = "macos") {
        goat2_host_service::service::launchd::agents_dir(&host.home)
    } else {
        host.home.join(".config/systemd/user")
    };
    assert!(sign_in.is_dir());
}

#[test]
fn a_terminal_socket_elsewhere_refuses_every_fenced_start() {
    let folder = ".local/state/herdr-core";
    for (socket, allowed) in [
        (format!("{folder}/own.sock"), true),
        (format!("{folder}/default/own.sock"), true),
        ("elsewhere/own.sock".to_owned(), false),
        (format!("{folder}/../own.sock"), false),
        (format!("{folder}/out/own.sock"), false),
        (folder.to_owned(), false),
    ] {
        let mut host = Host::new();
        link(&host.home.join(folder).join("out"), &host.home);
        std::fs::set_permissions(
            host.home.join(folder),
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        host.env.terminal_socket = Some(host.home.join(&socket));
        let fence = host.fence();
        match fence.decide(FenceScope::Startup) {
            FenceDecision::Fenced(_) => assert!(allowed, "{socket}"),
            FenceDecision::Refuse(error) => {
                assert!(!allowed, "{socket}: {error:?}");
                assert_eq!(error.failure.code(), "terminal_socket_elsewhere");
            }
            FenceDecision::Plain => panic!("{socket}: started without the fence"),
        }
        assert_eq!(
            word(&fence.for_session(&session("t1"))) == "fenced",
            allowed
        );
    }
}

#[test]
fn a_folder_that_cannot_be_made_refuses_every_fenced_start() {
    let host = Host::new();
    file(&host.home.join(".local/state"), "a file in the way");
    let fence = host.fence();
    let FenceDecision::Refuse(error) = fence.decide(FenceScope::Startup) else {
        panic!("it must not start");
    };
    assert_eq!(error.failure.code(), "terminal_folder_unusable");
    assert!(
        fence.agent_writable(&host.home.join(".local/state")),
        "nothing is protected"
    );
}

#[test]
fn a_default_folder_that_leads_into_another_one_stays_hidden() {
    let host = Host::new();
    file(&host.data.join("claude-home/.credentials.json"), "canary");
    link(
        &host.home.join(".goat2-release"),
        &host.data.join("claude-home"),
    );
    let plan = policy_of(&host.fence(), &session("t1")).plan().unwrap();
    let canary = host.data.join("claude-home/.credentials.json");
    assert!(plan.protects(&canary) && plan.protects(&host.home.join(".goat2-release")));
    assert!(!plan.mounts.iter().any(|step| {
        matches!(step, goat2_sandbox::FenceMount::Show { path, .. } if path.starts_with(host.data.join("claude-home")))
    }));
}

#[test]
fn other_starts_get_a_policy_for_their_own_folder() {
    let host = Host::new();
    let fence = host.fence();
    fence.set_port(4100);
    let work = host.home.join("work");
    let private = host.data.join("checkpoints/a.git");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&private).unwrap();
    let requests: Vec<_> = [
        FenceScope::Work {
            folder: &work,
            private_folders: &[],
        },
        FenceScope::Work {
            folder: &work,
            private_folders: &[&private],
        },
        FenceScope::Provider {
            home: None,
            folder: None,
        },
        FenceScope::Startup,
    ]
    .into_iter()
    .map(|scope| match fence.decide(scope) {
        FenceDecision::Fenced(request) => request,
        other => panic!("{other:?}"),
    })
    .collect();
    assert_ne!(
        requests[0], requests[1],
        "only one of them may write to the repository"
    );
    assert_ne!(requests[0], requests[3]);
    assert_eq!(requests[2], requests[3]);

    let Able::Ready { records, .. } = fence.able() else {
        panic!("the fence is ready");
    };
    let scope = FenceScope::Work {
        folder: &work,
        private_folders: &[&private],
    };
    let policy = fence.policy_for(&records, scope, &[], &[]).unwrap();
    assert_eq!(policy.workspaces, [work]);
    assert_eq!(policy.denied_loopback_ports, [4100]);
    assert!(policy.visible_subdirs.contains(&private));
    assert!(!policy.plan().unwrap().protects(&private));
}

#[test]
fn the_folders_and_ports_for_everything_the_host_opens_itself() {
    let host = Host::new();
    let fence = host.fence();
    assert!(fence.denied_ports().is_empty());
    fence.set_port(0);
    assert!(fence.denied_ports().is_empty(), "port 0 is not a port yet");
    fence.set_port(4100);
    assert_eq!(fence.denied_ports(), [4100]);
    let folders = fence.folders();
    let release = host.home.join(".goat2-release");
    assert_eq!(
        folders.private,
        [
            host.data.clone(),
            host.home.join(".goat2-dev"),
            release.clone()
        ]
    );
    assert!(folders.worktrees.contains(&host.data.join("worktrees")));
    assert!(folders.projects.contains(&release.join("projects")));
    for path in ["apps/goat", ".zshrc", ".ssh/config"] {
        assert!(folders.read_only.contains(&host.home.join(path)), "{path}");
    }
}

/// The default folders are listed in two crates.
#[test]
fn the_names_of_the_data_folders_are_those_the_fence_hides() {
    let home = Path::new("/nonexistent/home");
    let recorded =
        goat2_sandbox::FenceDataDir::record_all(Path::new("/nonexistent/own"), Some(home));
    let recorded: Vec<_> = recorded.unwrap().into_iter().map(|dir| dir.path).collect();
    let named = super::super::records::data_folders(Path::new("/nonexistent/own"), Some(home));
    assert_eq!(named, recorded);
    assert_eq!(
        RuntimeMode::from(RuntimeModeKnown::FullAccess),
        *session("t1").mode
    );
}

/// Neither an agent nor GOAT on its behalf opens what lies in the folder of a helper that ran before the fence.
#[test]
fn the_folder_of_a_helper_is_hidden_by_every_policy_and_from_goats_own_tools() {
    let mut host = Host::new();
    host.env.host_folders = super::super::HostEnv::of_this_process().host_folders;
    let helper = HostFolder::new("g2p-").unwrap();
    let path = helper.path().to_path_buf();
    let fence = host.fence();
    let hides = || {
        let policy = policy_of(&fence, &session("t1"));
        [policy.hidden_sockets, fence.folders().private].map(|list| list.contains(&path))
    };
    assert_eq!(hides(), [true, true]);
    assert!(
        !fence
            .folders()
            .worktrees
            .iter()
            .any(|dir| dir.starts_with(&path))
    );
    drop(helper);
    assert_eq!(hides(), [false, false]);
}

/// GOAT opens no file for an agent while it cannot say which folders of helpers there are, and the fence closes them by name.
#[test]
fn what_is_known_of_the_helpers_folders_reaches_the_policy_and_goats_own_tools() {
    use super::super::HostFolders;

    let mut host = Host::new();
    let known = |knows_all| HostFolders {
        open: Vec::new,
        for_policy: || vec!["/tmp/g2p-left".into()],
        knows_all: if knows_all { || true } else { || false },
        names: || vec!["/tmp/g2p-".into()],
    };
    host.env.host_folders = Some(known(true));
    let fence = host.fence();
    let policy = policy_of(&fence, &session("t1"));
    assert!(policy.hidden_sockets.contains(&"/tmp/g2p-left".into()));
    assert_eq!(
        policy.hidden_prefixes,
        [std::path::PathBuf::from("/tmp/g2p-")]
    );
    assert!(!fence.folders().is_incomplete);

    host.env.host_folders = Some(known(false));
    assert!(host.fence().folders().is_incomplete);
}

/// Git and a person's browser use these without the fence.
#[test]
fn agents_only_read_gits_settings_and_where_the_browser_saves_their_downloads() {
    let mut host = Host::new();
    let config = host.home.join("settings");
    host.env.config_home = Some(config.clone());
    file(
        &config.join("user-dirs.dirs"),
        r#"XDG_MUSIC_DIR="$HOME/Musik"
XDG_DOWNLOAD_DIR="$HOME/Geladen""#,
    );
    let policy = policy_of(&host.fence(), &session("t1"));
    let downloads = if cfg!(target_os = "macos") {
        "Downloads"
    } else {
        "Geladen"
    };
    let downloads = host.home.join(downloads).join("goat-downloads");
    for path in [
        host.home.join(".gitconfig"),
        host.home.join(".config/git"),
        config.join("git"),
        downloads.clone(),
    ] {
        assert!(policy.startup_paths.contains(&path), "{path:?}");
    }
    // On Linux a missing folder could not be protected.
    let is_made = cfg!(target_os = "linux");
    assert_eq!(downloads.is_dir(), is_made);
    assert_eq!(config.join("git").is_dir(), is_made);
}

#[test]
fn agents_only_read_what_the_startup_files_of_a_shell_load() {
    let host = Host::new();
    file(
        &host.home.join(".zshrc"),
        "source ~/.aliases\n[ -f ~/.new ] && . ~/.new\n",
    );
    file(&host.home.join(".aliases"), "");
    let policy = policy_of(&host.fence(), &session("t1"));
    // The second one is not there, and an agent must not make it.
    for name in [".aliases", ".new"] {
        assert!(
            policy.startup_paths.contains(&host.home.join(name)),
            "{name}"
        );
    }
}

/// As on Linux, where an agent could make what is missing.
#[test]
fn what_could_not_be_protected_while_it_is_missing_is_made_before_a_start() {
    use std::os::unix::fs::PermissionsExt;

    let mut host = Host::new();
    host.env.missing_names_stay_open = true;
    let starts = |host: &Host| host.fence().decide(FenceScope::Startup).request().map(drop);
    starts(&host).unwrap();
    assert!(host.home.join(".config/git").is_dir());
    if cfg!(not(target_os = "macos")) {
        let named = std::fs::read_to_string(host.home.join(".config/user-dirs.dirs")).unwrap();
        assert_eq!(named, "XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\n");
    }
    let made = host.home.join("Downloads/goat-downloads");
    assert!(made.is_dir());

    // The person's own folder that lets nobody in now could let an agent in later.
    std::fs::remove_dir(&made).unwrap();
    let mode = |mode| {
        let folder = host.home.join("Downloads");
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o500);
    let refused = starts(&host);
    mode(0o700);
    assert!(refused.is_err());

    // Nobody can make anything on a disk that is not there, so an agent cannot either.
    let gone = |name: &str| {
        let place = host.home.join(name);
        std::fs::remove_dir_all(&place).unwrap();
        link(&place, Path::new("/not-mounted/disk"));
    };
    host.env.config_home = Some("/dev/null".into());
    starts(&host).unwrap();
    host.env.config_home = None;
    gone("Downloads");
    starts(&host).unwrap();
    gone(".config/git");
    starts(&host).unwrap();
    assert!(!super::super::reach::can_appear(
        &host.home.join("Downloads/goat-downloads")
    ));
    assert!(super::super::reach::can_appear(
        &host.home.join("new/folder")
    ));

    // What a link of the person leads to is made too, because an agent could make it.
    let git = host.home.join(".config/git");
    std::fs::remove_file(&git).unwrap();
    link(&git, Path::new("../dotfiles/git"));
    starts(&host).unwrap();
    assert!(host.home.join("dotfiles/git").is_dir());
}

/// An agent can keep GOAT from finding its own installation, for example with the permissions of a folder above it.
#[test]
fn files_are_refused_while_the_fence_cannot_say_what_it_protects() {
    use goat2_host_kit::fenced_files::FencedFiles;

    let host = Host::new();
    let fence = host.fence();
    let (work, apps) = (host.home.join("work"), host.home.join("apps"));
    std::fs::create_dir_all(&work).unwrap();
    assert!(
        FencedFiles::new(fence.folders())
            .unwrap()
            .folder(&work)
            .is_ok()
    );
    std::fs::rename(&apps, host.home.join("elsewhere")).unwrap();
    assert!(fence.folders().is_incomplete);
    assert!(FencedFiles::new(fence.folders()).is_err());
    std::fs::rename(host.home.join("elsewhere"), &apps).unwrap();
    assert!(FencedFiles::new(fence.folders()).is_ok());
}

/// Before the host started again, agents may have changed programs and then made the fence fail.
#[test]
fn a_fence_that_fails_now_still_looks_at_programs_that_run_without_it() {
    let host = Host::new();
    host.answers(Err("unsupported"));
    let fence = host.fence();
    let planted = host.home.join("bin/op");
    file(&planted, "planted");
    assert!(matches!(
        fence.decide(FenceScope::Startup),
        FenceDecision::Refuse(_)
    ));
    assert!(fence.holds_back());
    let start = fence.unfenced_start(&planted, &[], None);
    assert!(!matches!(start, Ok(None)), "{start:?}");
}

#[test]
fn an_installation_that_cannot_be_looked_at_is_no_missing_launcher() {
    use std::os::unix::fs::PermissionsExt;

    let host = Host::new();
    let fence = host.fence();
    let apps = host.home.join("apps");
    let open = |mode| std::fs::set_permissions(&apps, std::fs::Permissions::from_mode(mode));
    open(0o000).unwrap();
    let can_look = host.install.metadata().is_ok();
    let start = fence.decide(FenceScope::Startup);
    open(0o755).unwrap();
    if !can_look {
        assert!(matches!(start, FenceDecision::Refuse(_)), "{start:?}");
    }
    assert!(matches!(
        fence.decide(FenceScope::Startup),
        FenceDecision::Fenced(_)
    ));
}

/// A person's own services start at sign-in without the fence.
#[test]
fn the_folder_of_services_is_protected_where_the_person_put_it() {
    let mut host = Host::new();
    let config = host.home.join("my-config");
    host.env.config_home = Some(config.clone());
    let units = config.join("systemd/user");
    std::fs::create_dir_all(&units).unwrap();
    assert!(host.fence().folders().read_only.contains(&units));
    // Something else at that place, or a setting that names no folder, is in nobody's way.
    std::fs::remove_dir_all(&config).unwrap();
    file(&config.join("systemd"), "a file");
    assert!(matches!(
        host.fence().decide(FenceScope::Startup),
        FenceDecision::Fenced(_)
    ));
    host.env.config_home = Some("/dev/null".into());
    assert!(matches!(
        host.fence().decide(FenceScope::Startup),
        FenceDecision::Fenced(_)
    ));
}

/// An update replaces the files of a host that still runs.
#[test]
fn a_launcher_that_was_there_is_not_missing_later() {
    let host = Host::new();
    host.answers(Err("unsupported"));
    let fence = host.fence();
    assert!(matches!(
        fence.decide(FenceScope::Startup),
        FenceDecision::Refuse(_)
    ));
    std::fs::remove_file(host.install.join("goat2-sandbox-exec")).unwrap();
    assert!(matches!(
        fence.decide(FenceScope::Startup),
        FenceDecision::Refuse(_)
    ));
}
