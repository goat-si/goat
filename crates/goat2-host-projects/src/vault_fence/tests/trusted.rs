//! What counts as a program that a person installed: where it lies, who could change it, and which setting chose it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_engine_api::vault_fence::{
    FenceDecision, FenceScope, HostFence, VaultFenceSupport, fence_for_this_thread,
    program_installed,
};
use goat2_sandbox::FENCE_WRITABLE_DIRS;

use super::super::programs::Programs;
use super::super::{
    Choice, ProgramRefusal, SessionFence, SessionInput, SessionRefusal, VaultFence,
};
use super::sessions::start;
use super::{Host, chosen, file, link, policy_of, session};

fn on(host: &Host, folders: &[&str]) -> Arc<VaultFence> {
    let fence = host.fence();
    let path = host.path(folders);
    (fence.programs.record(&path, host.chosen.clone())).unwrap();
    fence
}

fn reason(refusal: &ProgramRefusal) -> &'static str {
    match refusal.cause() {
        ProgramRefusal::CannotProtect { reason, .. } => reason,
        other => panic!("{other:?}"),
    }
}

/// GOAT keeps programs of its own in the data folder, and no agent sees them.
#[test]
fn a_program_in_the_data_folder_counts_when_no_policy_opens_its_folder() {
    let host = Host::new();
    file(&host.home.join("bin/node"), "native");
    let fence = on(&host, &["bin"]);
    let names = [
        "threads",
        "checkpoints",
        "cache/mcp-lazy",
        "trash",
        "cache/private-starts",
        "provider-homes",
        "claude-home",
        "agent-downloads",
    ];
    let open: Vec<PathBuf> = (FENCE_WRITABLE_DIRS.iter().chain(&names))
        .map(|name| host.data.join(name))
        .collect();
    let mut known = super::super::policy::open_folders(&host.data);
    assert_eq!(known.len(), open.len());
    known.retain(|folder| !open.contains(folder));
    assert!(known.is_empty(), "{known:?}");
    for (folder, counts) in (open.iter().map(|folder| (folder.clone(), false)))
        .chain([(host.data.join("tools/registry"), true)])
    {
        let (program, script) = (folder.join("x/run"), folder.join("x/cli.js"));
        file(&program, "native");
        file(&script, "#!/usr/bin/env node\n");
        let path = std::env::join_paths([folder.join("x")]).unwrap();
        let by_name = fence.unfenced_start(Path::new("run"), &[], Some(&path));
        assert_eq!(by_name.is_ok(), counts, "{folder:?}: {by_name:?}");
        for path in [&program, &script] {
            let start = fence.unfenced_start(path, &[], None);
            assert_eq!(start.is_ok(), counts, "{path:?}: {start:?}");
            assert_eq!(fence.agent_writable(path), !counts, "{path:?}");
        }
        let argument = fence.unfenced_start(Path::new("/bin/sh"), &[script], None);
        assert_eq!(argument.is_ok(), counts, "{folder:?}: {argument:?}");
    }
    // It leads to a place that agents can change.
    let outside = host.home.join("outside");
    file(&outside, "native");
    link(&host.data.join("tools/linked"), &outside);
    assert!(
        fence
            .unfenced_start(&host.data.join("tools/linked"), &[], None)
            .is_err()
    );
}

/// A person can name any folder as the home of an account.
#[test]
fn a_program_in_a_folder_that_was_a_fenced_home_does_not_count() {
    let host = Host::new();
    let program = host.data.join("tools/claude");
    file(&program, "native");
    let fence = on(&host, &[]);
    assert!(fence.unfenced_start(&program, &[], None).is_ok());
    let input = SessionInput {
        provider_homes: &[host.data.join("tools")],
        ..session("t2")
    };
    drop(fence.for_session(&input));
    for fence in [fence, on(&host, &[])] {
        assert!(fence.unfenced_start(&program, &[], None).is_err());
        assert!(fence.agent_writable(&program));
    }
}

/// The list of folders and the policy cannot differ without somebody noticing.
#[test]
fn a_policy_opens_no_folder_that_counts_as_closed() {
    let host = Host::new();
    let fence = on(&host, &[]);
    for (name, is_open) in [("checkpoints/a.git", true), ("tools/a.git", false)] {
        let repository = host.data.join(name);
        std::fs::create_dir_all(&repository).unwrap();
        let decision = fence.decide(FenceScope::Work {
            folder: &host.home,
            private_folders: &[&repository],
        });
        assert_eq!(
            matches!(decision, FenceDecision::Fenced(_)),
            is_open,
            "{name}"
        );
    }
}

#[test]
fn a_refusal_names_the_setting() {
    let mut host = Host::new();
    let (program, script) = (
        host.home.join("own/claude"),
        host.home.join("scripts/cli.js"),
    );
    let home = host.home.join("accounts/claude-2");
    let of = |path: &Path, setting: &str| Choice {
        path: path.to_path_buf(),
        source: setting.to_owned(),
        account: None,
    };
    // None of them is there when the setting is turned on.
    host.chosen.programs = vec![
        of(&program, "the path of Work"),
        of(&program, "the path of Home"),
    ];
    host.chosen.arguments = vec![of(&script, "the arguments of Work")];
    host.chosen.homes = vec![of(&home, "the home folder of Work")];
    let fence = on(&host, &[]);
    file(&program, "planted");
    file(&script, "planted");
    std::fs::create_dir_all(&home).unwrap();
    // The list keeps the names when the host starts again.
    for fence in [fence, host.fence()] {
        let refused = fence.unfenced_start(&program, &[], None).unwrap_err();
        let text = refused.to_string();
        assert!(
            text.contains("the path of Work and the path of Home"),
            "{text}"
        );
        assert!(text.contains(program.to_str().unwrap()), "{text}");
        assert!(matches!(
            refused.cause(),
            ProgramRefusal::NotRecorded { .. }
        ));
        let arguments = [script.clone()];
        let refused = fence.unfenced_start(Path::new("/bin/sh"), &arguments, None);
        let text = refused.unwrap_err().to_string();
        assert!(text.contains("the arguments of Work"), "{text}");
        let answer = fence.for_session(&SessionInput {
            support: VaultFenceSupport::KeychainSignIn,
            provider_homes: std::slice::from_ref(&home),
            ..session("t1")
        });
        let SessionFence::Refuse(SessionRefusal::Program(refused)) = answer else {
            panic!("{answer:?}");
        };
        let text = refused.to_string();
        assert!(text.contains("the home folder of Work"), "{text}");
    }
}

/// commandPath is node, and commandArgs names the script.
#[test]
fn an_argument_that_names_a_script_is_protected_like_a_program() {
    let mut host = Host::new();
    let node = host.home.join("bin/node");
    file(&node, "native");
    let script = host.home.join("agent/dist/cli.js");
    file(&script, "import './other.js'\n");
    file(&host.home.join("agent/package.json"), "{}");
    let native = host.home.join("tools/helper");
    file(&native, "\u{0}native");
    let (loose, later) = (host.home.join("loose.js"), host.home.join("agent-2/cli.js"));
    file(&loose, "run()\n");
    file(&later, "run()\n");
    host.chosen.programs = vec![chosen(&node)];
    host.chosen.arguments = vec![chosen(&script), chosen(&native), chosen(&loose)];
    let fence = on(&host, &[]);
    let begin = |arguments: &[&PathBuf]| {
        let arguments: Vec<PathBuf> = arguments.iter().map(|path| (*path).clone()).collect();
        fence.for_session(&SessionInput {
            support: VaultFenceSupport::Unsupported,
            program: Some(&node),
            arguments: &arguments,
            ..session("t1")
        })
    };
    let starts = |arguments: &[&PathBuf]| matches!(begin(arguments), SessionFence::Unavailable(_));
    assert!(starts(&[]) && starts(&[&script, &native]));
    let plan = policy_of(&fence, &session("t2")).plan().unwrap();
    assert!(plan.protects(&script) && plan.protects(&native));
    assert!(
        plan.protects(&host.home.join("agent/dist/other.js")),
        "the script loads it"
    );
    assert!(!plan.protects(&host.home.join("tools/other")));

    // What the script loads from the home folder cannot be protected.
    for refused in [&loose, &later, &PathBuf::from("cli.js")] {
        assert!(!starts(&[&script, refused]), "{refused:?}");
    }
    // As a program it says nothing about the files beside it, so it does not count as one.
    assert!(fence.sign_in_check(&node, &[later]).is_err());
    std::fs::hard_link(&script, host.home.join("second")).unwrap();
    assert!(!starts(&[&script]));
}

#[test]
fn a_program_that_a_person_installed_counts_from_then_on() {
    let host = Host::new();
    let fence = on(&host, &["bin"]);
    let grok = host.home.join(".grok/bin/grok");
    file(&grok, "native");
    let ask = |fence: &VaultFence| {
        let path = host.path(&["bin"]);
        fence.unfenced_start(Path::new("grok"), &[], Some(&path))
    };
    assert!(ask(&fence).is_err());
    {
        let _installed = fence_for_this_thread(Some(fence.clone()));
        program_installed("grok", &grok).unwrap();
    }
    // Earlier on PATH.
    file(&host.home.join("bin/grok"), "planted");
    for fence in [&fence, &host.fence()] {
        assert_eq!(ask(fence).unwrap().unwrap().program, grok);
        assert!(!fence.agent_writable(&grok));
    }
    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    assert!(plan.protects(&grok));
    for name in ["", "..", "bin/grok", "/bin/grok"] {
        assert!(fence.program_installed(name, &grok).is_err(), "{name:?}");
    }
    // Another place, and one that cannot be protected.
    let moved = host.home.join("grok-2/grok");
    file(&moved, "native");
    fence.program_installed("grok", &moved).unwrap();
    assert_eq!(ask(&fence).unwrap().unwrap().program, moved);
    std::fs::hard_link(&moved, host.home.join("second")).unwrap();
    let refused = fence.program_installed("grok", &moved).unwrap_err();
    assert_eq!(refused, ask(&fence).unwrap_err());
    assert_eq!(reason(&refused), "the file has a second name");
    assert!(ask(&host.fence()).is_err(), "nor does the old one count");
}

#[test]
fn a_program_that_is_installed_while_an_agent_could_change_it_does_not_count() {
    let host = Host::new();
    let fence = on(&host, &[]);
    let (_, state) = start(&fence, "t1");
    let grok = host.home.join(".grok/bin/grok");
    file(&grok, "native");
    let refused = fence.program_installed("grok", &grok).unwrap_err();
    assert!(reason(&refused).contains("still running"), "{refused}");
    let ask = || fence.unfenced_start(Path::new("grok"), &[], None);
    assert_eq!(ask().unwrap_err(), refused);
    drop(state);
    assert_eq!(ask().unwrap_err(), refused, "it could have changed it");
    fence.program_installed("grok", &grok).unwrap();
    assert_eq!(ask().unwrap().unwrap().program, grok);
}

/// Everything that runs found the old file read-only. The kernel takes that cover away with the name it lies on, so the
/// new file is open to all of them.
#[cfg(target_os = "linux")]
#[test]
fn a_protected_program_that_is_replaced_while_something_runs_does_not_count() {
    for is_session in [true, false] {
        let host = Host::new();
        let program = host.home.join("own/claude");
        file(&program, "native");
        let fence = on(&host, &["own"]);
        let ask = || fence.unfenced_start(Path::new("claude"), &[], None);
        let (mut session, mut script) = (None, None);
        if is_session {
            session = Some(start(&fence, "t1"));
        } else {
            script = fence.decide(FenceScope::Startup).request().unwrap();
        }
        assert!(!host.running.is_empty(), "session {is_session}");
        assert_eq!(ask().unwrap().unwrap().program, program);

        let update = || {
            let new = host.home.join("own/claude.new");
            file(&new, "native, and newer");
            std::fs::rename(&new, &program).unwrap();
            fence.program_updated("claude", &program)
        };
        assert!(update().is_err());
        // Its policy still names the path, so only the rule for new files can refuse.
        assert!(!host.running.let_change(std::slice::from_ref(&program)));
        let refused = ask().unwrap_err();
        assert!(reason(&refused).contains("still running"), "{refused}");
        drop((session.take(), script.take()));
        assert!(host.running.is_empty(), "session {is_session}");
        assert_eq!(ask().unwrap_err(), refused, "it could have changed it");
        update().unwrap();
        assert_eq!(ask().unwrap().unwrap().program, program);
    }
}

/// GOAT updates a program while an older session runs, and that session puts its own one there before it ends.
#[tokio::test]
async fn a_program_that_a_session_swaps_while_the_start_waits_does_not_start() {
    for is_lost in [true, false] {
        let host = Host::new();
        let program = host.home.join("own/claude");
        let elsewhere = host.home.join("elsewhere/claude");
        file(&program, "native");
        let fence = on(&host, &["own"]);
        if is_lost {
            std::fs::remove_file(&program).unwrap();
        }
        let (_, state) = start(&fence, "t1");
        // GOAT's update either brings it back, or lets its name lead to a new place.
        if !is_lost {
            std::fs::remove_file(&program).unwrap();
            file(&elsewhere, "native");
            link(&program, &elsewhere);
        } else {
            file(&program, "native");
        }
        // Refused only where the session could change it, which the start below finds out as well.
        let _ = fence.program_updated("claude", &program);
        let limit = Duration::from_secs(60);
        let waiting = fence.unfenced_start_within(&program, &[], limit);
        let swaps = async {
            tokio::task::yield_now().await;
            file(&std::fs::canonicalize(&program).unwrap(), "planted");
            drop(state);
        };
        let (started, ()) = tokio::join!(waiting, swaps);
        let refused = started.unwrap_err();
        assert!(reason(&refused).contains("still running"), "{refused}");
        assert_eq!(fence.unfenced_start(&program, &[], None), Err(refused));
        assert!(fence.agent_writable(&program));
        // By its name too, on the test's own PATH: this machine's can lead to a real Claude.
        let path = host.path(&["own"]);
        for fence in [&fence, &host.fence()] {
            assert!(
                fence
                    .unfenced_start(Path::new("claude"), &[], Some(&path))
                    .is_err()
            );
        }
        // GOAT writes it once more, and nothing runs.
        file(&std::fs::canonicalize(&program).unwrap(), "native");
        fence.program_updated("claude", &program).unwrap();
        let started = fence.unfenced_start(&program, &[], None).unwrap();
        assert_eq!(started.unwrap().program, program);
    }
}

/// A package manager puts the new version into a folder that no policy protected. A session that has ended, or what it left
/// in the background, could have written there.
#[test]
fn a_program_that_leads_to_another_place_than_the_recorded_one_does_not_count() {
    let host = Host::new();
    let (node, claude) = (
        host.home.join("brew/bin/node"),
        host.home.join("brew/bin/claude"),
    );
    let version = |version: &str| {
        let real = host.home.join("tools/node").join(version).join("bin/node");
        file(&real, "native");
        let _ = std::fs::remove_file(&node);
        link(&node, &real);
    };
    version("22");
    let package = host.home.join("brew/lib/claude");
    file(&package.join("package.json"), "{}");
    file(&package.join("cli.js"), "#!/usr/bin/env node\n");
    link(&claude, &package.join("cli.js"));
    let fence = on(&host, &["brew/bin"]);
    let path = host.path(&["brew/bin"]);
    let ask = || fence.unfenced_start(Path::new("claude"), &[], Some(&path));
    drop(start(&fence, "t1"));
    assert_eq!(ask().unwrap().unwrap().program, node);
    version("23");
    let refused = ask().unwrap_err();
    assert!(reason(&refused).contains("leads to files"), "{refused}");
    // The person takes it back, and it is the one that was protected all the time.
    version("22");
    assert!(ask().is_ok());
    version("23");
    drop(start(&fence, "t1"));
    version("22");
    assert!(ask().is_err(), "this session did not find it read-only");
    // What needs it counts again after both were installed.
    fence.program_installed("node", &node).unwrap();
    fence.program_installed("claude", &claude).unwrap();
    assert_eq!(ask().unwrap().unwrap().program, node);
    // The script itself did not change.
    version("23");
    fence.program_installed("node", &node).unwrap();
    assert!(ask().is_ok());
}

/// Turning it off and on trusts what is there, but not while an old session can still put something else there.
#[test]
fn what_an_older_session_could_change_is_not_recorded_when_the_setting_goes_on() {
    let mut host = Host::new();
    let account = host.home.join("accounts/claude-2");
    let first = on(&host, &[]);
    let (_, state) = start(&first, "t1");
    first.retire();
    Programs::forget(&host.data);
    let program = host.home.join("own/claude");
    file(&program, "native");
    std::fs::create_dir_all(&account).unwrap();
    host.chosen.homes = vec![chosen(&account)];
    let second = on(&host, &["own"]);
    drop(state);
    let refused = second.unfenced_start(Path::new("claude"), &[], None);
    assert!(reason(&refused.unwrap_err()).contains("still running"));
    let refused = second.programs.claim_home(&account).unwrap_err();
    assert!(reason(&refused).contains("still running"), "{refused}");
    assert!(
        refused.to_string().contains("the setting for claude-2"),
        "{refused}"
    );
    Programs::forget(&host.data);
    let third = on(&host, &["own"]);
    third
        .unfenced_start(Path::new("claude"), &[], None)
        .unwrap();
    third.programs.claim_home(&account).unwrap();
}

/// The program for a saved credential is the one that was there, also when an agent puts another one before it.
#[test]
fn gh_is_written_down_and_a_planted_one_is_passed_over() {
    let host = Host::new();
    let gh = host.home.join("tools/bin/gh");
    file(&gh, "native");
    let fence = on(&host, &["planted", "tools/bin"]);
    file(&host.home.join("planted/gh"), "native");
    let path = host.path(&["planted", "tools/bin"]);
    let start = fence.unfenced_start(Path::new("gh"), &[], Some(&path));
    if Path::new("/usr/bin/gh").exists() {
        // The system's own is used, and none is written down.
        return;
    }
    assert_eq!(start.unwrap().unwrap().program, gh);
    assert!(!fence.agent_writable(&gh));
    assert!(fence.agent_writable(&host.home.join("planted/gh")));
}
