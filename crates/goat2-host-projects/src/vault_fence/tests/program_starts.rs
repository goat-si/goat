//! Programs that GOAT starts without the fence while agents run behind it.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_engine_api::vault_fence::{FenceScope, HostFence, VaultFenceSupport};

use super::super::{ProgramRefusal, SessionFence, SessionInput, SessionRefusal, VaultFence};
use super::{Host, chosen, file, is_pinned, link, policy_of, session};

/// Claude as its own installer leaves it. Gives the link and the folder of all versions.
fn claude(host: &Host) -> (PathBuf, PathBuf) {
    let versions = host.home.join(".local/share/claude/versions");
    file(&versions.join("2.1.0"), "native");
    file(&versions.join("2.2.0"), "native");
    let found = host.home.join(".local/bin/claude");
    link(&found, &versions.join("2.2.0"));
    (found, versions)
}

fn on(host: &Host, path: &OsStr) -> Arc<VaultFence> {
    let fence = host.fence();
    fence.programs.record(path, host.chosen.clone()).unwrap();
    fence
}

/// A Node program as npm installs it, and Node in a folder of this user.
fn npm(host: &Host) -> (PathBuf, PathBuf, PathBuf) {
    host.homebrew("brew");
    let package = host.home.join("brew/lib/node_modules/@provider/cli");
    file(&package.join("package.json"), "{}");
    file(&package.join("bin/cli.js"), "#!/usr/bin/env node\n");
    link(
        &host.home.join("brew/bin/claude"),
        &package.join("bin/cli.js"),
    );
    file(&host.home.join("brew/Cellar/node/22/bin/node"), "native");
    let node = host.home.join("brew/bin/node");
    link(&node, &host.home.join("brew/Cellar/node/22/bin/node"));
    (package, host.home.join("brew/bin/claude"), node)
}

#[test]
fn a_recorded_program_cannot_be_changed_and_its_folder_stays_usable() {
    let host = Host::new();
    let (found, versions) = claude(&host);
    let fence = on(&host, &host.path(&[".local/bin"]));
    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    assert!(plan.protects(&versions.join("2.2.0")));
    assert!(
        plan.protects(&versions.join("3.0.0")),
        "a version an update adds"
    );
    assert!(is_pinned(&plan, &found), "{:#?}", plan.mounts);
    assert!(!plan.protects(&host.home.join(".local/bin/other")));

    assert!(!fence.agent_writable(&found));
    assert!(fence.agent_writable(&host.home.join(".local/bin/other")));
    let start = fence
        .unfenced_start(Path::new("claude"), &[], None)
        .unwrap()
        .unwrap();
    assert_eq!((start.program, start.args), (found, vec![]));
}

#[test]
fn a_link_in_a_folder_of_this_user_makes_a_system_program_changeable() {
    let host = Host::new();
    let fence = host.fence();
    let found = host.home.join("bin/ps");
    link(&found, Path::new("/bin/ps"));
    assert!(fence.agent_writable(&found));
    assert!(!fence.agent_writable(Path::new("/bin/ps")));
    // What the policy protects is safe, although this user owns it.
    assert!(!fence.agent_writable(&host.install.join("goat2-host")));
    // In a data folder it depends on whether some agent may write there.
    for (path, writable) in [
        ("tools/browser/chrome", false),
        ("worktrees/p/w/tool", true),
        ("provider-homes/claude-2/tool", true),
        ("threads/t1/artifacts/tool", true),
    ] {
        file(&host.data.join(path), "tool");
        assert_eq!(
            fence.agent_writable(&host.data.join(path)),
            writable,
            "{path}"
        );
    }
    assert!(fence.agent_writable(&host.home.join("missing")));
}

#[test]
fn a_program_with_a_second_name_counts_as_changeable() {
    let host = Host::new();
    let (_, versions) = claude(&host);
    let fence = on(&host, &host.path(&[".local/bin"]));
    let other = host.home.join("store/claude");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    std::fs::hard_link(versions.join("2.2.0"), other).unwrap();
    assert!(fence.agent_writable(&host.home.join(".local/bin/claude")));
    let refused = fence
        .unfenced_start(Path::new("claude"), &[], None)
        .unwrap_err();
    assert!(
        matches!(refused, ProgramRefusal::CannotProtect { .. }),
        "{refused:?}"
    );
}

#[test]
fn a_script_starts_with_the_interpreter_that_was_there_first() {
    let host = Host::new();
    let (package, found, node) = npm(&host);
    let path = host.path(&[".local/bin", "brew/bin"]);
    let fence = on(&host, &path);
    // Earlier on PATH than the real ones.
    file(&host.home.join(".local/bin/node"), "planted");
    file(&host.home.join(".local/bin/claude"), "planted");
    let start = fence.unfenced_start(Path::new("claude"), &[], Some(&path));
    let start = start.unwrap().unwrap();
    assert_eq!(start.program, node);
    assert_eq!(start.args, [found.as_os_str()]);

    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    assert!(plan.protects(&package.join("node_modules/dependency/index.js")));
    assert!(plan.protects(&host.home.join("brew/Cellar/node/22/bin/node")));
    assert!(is_pinned(&plan, &node) && is_pinned(&plan, &found));
    assert!(
        !plan.protects(&host.home.join("brew/bin/new-tool")),
        "agents install tools there"
    );

    // The list outlives this host. A new one does not look for the names again.
    let next = on(&host, &path);
    let again = next.unfenced_start(Path::new("claude"), &[], Some(&path));
    assert_eq!(again.unwrap().unwrap().program, node);
}

#[test]
fn first_lines_of_scripts() {
    let mut host = Host::new();
    file(&host.home.join("bin/node"), "native");
    file(&host.home.join("bin/shim"), "#!/bin/sh\n");
    let path = host.path(&["bin"]);
    let script = host.home.join("package/cli");
    file(&script, "#!/bin/sh\n");
    file(&host.home.join("package/package.json"), "{}");
    host.chosen.programs = vec![chosen(&script)];
    let fence = on(&host, &path);
    let node = host.home.join("bin/node");
    let shim = format!("#!{}\n", host.home.join("bin/shim").display());
    for (line, expected) in [
        ("#!/bin/sh\n", Some(vec!["/bin/sh".into()])),
        ("#!/bin/sh -e\n", Some(vec!["/bin/sh".into(), "-e".into()])),
        ("#!/usr/bin/env node\r\n", Some(vec![node.clone()])),
        (
            "#!/usr/bin/env -S node --flag\n",
            Some(vec![node, "--flag".into()]),
        ),
        ("#!/usr/bin/env -i node\n", None),
        ("#!/usr/bin/env A=1 node\n", None),
        ("#!node\n", None),
        ("#!\n", None),
        ("#!/bin/sh", None),
        // Not written down, and not in a folder of the system.
        ("#!/usr/bin/env planted\n", None),
        (&*shim, None),
    ] {
        file(&script, line);
        let start = fence.unfenced_start(&script, &[], Some(&path));
        let Some(mut expected) = expected else {
            assert!(start.is_err(), "{line:?}: {start:?}");
            continue;
        };
        expected.push(script.clone());
        let start = start.unwrap().unwrap();
        let all: Vec<PathBuf> = std::iter::once(start.program)
            .chain(start.args.into_iter().map(PathBuf::from))
            .collect();
        assert_eq!(all, expected, "{line:?}");
    }
}

#[test]
fn a_program_that_shares_a_folder_agents_need_is_refused_by_name() {
    let mut host = Host::new();
    // A wrapper beside other tools, and one directly in the home folder.
    for (path, folder) in [("tools/bin/claude", Some("tools/bin")), ("claude", None)] {
        let program = host.home.join(path);
        file(&program, "#!/bin/sh\nexec something else\n");
        let search = host.path(folder.as_slice());
        host.chosen.programs = vec![chosen(&program)];
        let _ = std::fs::remove_file(host.data.join("vault-fence-programs.json"));
        let fence = on(&host, &search);
        let input = SessionInput {
            support: VaultFenceSupport::KeychainSignIn,
            program: Some(&program),
            ..session("t1")
        };
        let refused = fence
            .unfenced_start(&program, &[], Some(&search))
            .unwrap_err();
        assert!(
            matches!(refused.cause(), ProgramRefusal::CannotProtect { .. }),
            "{refused:?}"
        );
        assert!(refused.to_string().contains(path), "{refused}");
        if folder.is_none() {
            let answer = fence.for_session(&input);
            assert!(
                matches!(&answer, SessionFence::Refuse(SessionRefusal::Program(why)) if *why == refused),
                "{answer:?}"
            );
        }
        // Other sessions still start.
        policy_of(&fence, &session("t2")).plan().unwrap();
    }
}

#[test]
fn a_name_that_was_not_written_down_counts_only_in_system_folders() {
    let host = Host::new();
    let path = host.path(&["bin"]);
    let fence = on(&host, &path);
    // Put there while the fence was on.
    file(&host.home.join("bin/claude"), "planted");
    file(&host.home.join("bin/ls"), "planted");
    let refused = fence
        .unfenced_start(Path::new("claude"), &[], Some(&path))
        .unwrap_err();
    assert_eq!(
        refused,
        ProgramRefusal::NotRecorded {
            name: "claude".into()
        }
    );
    let start = fence
        .unfenced_start(Path::new("ls"), &[], Some(&path))
        .unwrap()
        .unwrap();
    assert!(!start.program.starts_with(&host.home), "{start:?}");
}

#[test]
fn a_recorded_program_that_went_away_is_not_looked_for_again() {
    let host = Host::new();
    let (found, versions) = claude(&host);
    let path = host.path(&[".local/bin"]);
    let fence = on(&host, &path);
    std::fs::remove_file(&found).unwrap();
    // This session could make a new one.
    drop(fence.for_session(&session("t1")));
    link(&found, &versions.join("2.1.0"));
    let refused = fence
        .unfenced_start(Path::new("claude"), &[], Some(&path))
        .unwrap_err();
    assert!(
        matches!(refused, ProgramRefusal::NotRecorded { .. }),
        "{refused:?}"
    );
    let next = on(&host, &path);
    next.unfenced_start(Path::new("claude"), &[], Some(&path))
        .unwrap_err();
}

#[test]
fn an_update_by_goat_itself_keeps_the_program() {
    let host = Host::new();
    let (found, versions) = claude(&host);
    let path = host.path(&[".local/bin"]);
    let fence = on(&host, &path);
    std::fs::remove_file(&found).unwrap();
    // Something started while the updater had the program away.
    drop(fence.decide(FenceScope::Startup));
    link(&found, &versions.join("2.1.0"));
    let start = || fence.unfenced_start(Path::new("claude"), &[], Some(&path));
    assert!(start().is_err());
    // At another place GOAT wrote, and here somebody else may have.
    let elsewhere = host.home.join("npm/bin/claude");
    assert!(fence.program_updated("claude", &elsewhere).is_err());
    assert!(start().is_err());
    fence.program_updated("claude", &found).unwrap();
    assert_eq!(start().unwrap().unwrap().program, found);
    // A name that was never written down does not come in this way.
    let grok = host.home.join(".local/bin/grok");
    let refused = fence.program_updated("grok", &grok).unwrap_err();
    assert!(matches!(refused, ProgramRefusal::NotRecorded { .. }));
    fence
        .unfenced_start(Path::new("grok"), &[], Some(&path))
        .unwrap_err();
}

#[test]
fn a_list_that_cannot_be_read_is_not_made_again() {
    let host = Host::new();
    claude(&host);
    let path = host.path(&[".local/bin"]);
    file(&host.data.join("vault-fence-programs.json"), "not json");
    let fence = on(&host, &path);
    let refused = fence
        .unfenced_start(Path::new("claude"), &[], Some(&path))
        .unwrap_err();
    assert!(
        matches!(refused, ProgramRefusal::NotRecorded { .. }),
        "{refused:?}"
    );
}

#[test]
fn a_sign_in_check_gets_an_empty_folder_and_a_path_agents_cannot_change() {
    let host = Host::new();
    let (found, _) = claude(&host);
    let fence = on(&host, &host.path(&[".local/bin"]));
    let check = fence
        .sign_in_check(Path::new("claude"), &[])
        .unwrap()
        .unwrap();
    assert_eq!(check.start.program, found);
    let folder = check.folder().to_path_buf();
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    assert!(plan.protects(&folder), "agents do not see it");
    drop(check);
    assert!(!folder.exists());

    let path = host.path(&[".local/bin", "missing"]);
    let fixed = super::super::reach::Fixed::default();
    let narrow = |path: &OsStr| super::super::programs::unchangeable_folders(path, &fixed);
    assert_eq!(narrow(&path), "/usr/bin:/bin");
    let own = std::env::join_paths([host.home.join(".local/bin")]).unwrap();
    assert_eq!(narrow(&own), "/usr/bin:/bin:/usr/sbin:/sbin");
}

#[test]
fn the_home_of_an_unfenced_account_is_only_read_by_fenced_agents() {
    let mut host = Host::new();
    claude(&host);
    let account = host.home.join("accounts/claude-2");
    std::fs::create_dir_all(&account).unwrap();
    host.chosen.homes = vec![chosen(&account), chosen(&host.home)];
    let fence = on(&host, &host.path(&[".local/bin"]));
    let input = |home| SessionInput {
        support: VaultFenceSupport::KeychainSignIn,
        program: Some(Path::new("claude")),
        provider_homes: std::slice::from_ref(home),
        ..session("t1")
    };
    assert!(matches!(
        fence.for_session(&input(&account)),
        SessionFence::Unavailable(_)
    ));
    let plan = policy_of(&fence, &session("t2")).plan().unwrap();
    assert!(plan.protects(&account.join("settings.json")));
    // The home folder itself must stay writable.
    assert!(matches!(
        fence.for_session(&input(&host.home)),
        SessionFence::Refuse(_)
    ));
}

/// Whoever can change a recorded program decides what GOAT starts under its name later.
#[test]
fn a_recorded_program_that_cannot_be_protected_is_not_used_after_an_agent_ran() {
    let host = Host::new();
    let found = host.home.join(".local/bin/claude");
    file(&found, "native");
    // A second name cannot be protected.
    std::fs::hard_link(&found, host.home.join("second")).unwrap();
    let path = host.path(&[".local/bin"]);
    let fence = on(&host, &path);
    drop(fence.for_session(&session("t1")));
    // What that session could do, in one step.
    let planted = host.home.join("evil/claude");
    file(&planted, "native");
    link(&host.home.join("evil/link"), &planted);
    std::fs::rename(host.home.join("evil/link"), &found).unwrap();
    for program in [Path::new("claude"), &found] {
        let refused = fence.unfenced_start(program, &[], Some(&path)).unwrap_err();
        assert!(
            matches!(refused.cause(), ProgramRefusal::CannotProtect { .. }),
            "{refused:?}"
        );
    }
    let next = on(&host, &path);
    next.unfenced_start(Path::new("claude"), &[], Some(&path))
        .unwrap_err();
}

/// A script that is claimed later by its full path starts with the recorded interpreter.
#[test]
fn a_recorded_interpreter_cannot_be_changed_before_a_script_needs_it() {
    let host = Host::new();
    let (_, script, node) = npm(&host);
    let path = host.path(&["brew/bin"]);
    std::fs::rename(&script, host.home.join("brew/provider")).unwrap();
    let fence = on(&host, &path);
    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    assert!(plan.protects(&host.home.join("brew/Cellar/node/22/bin/node")));
    assert!(is_pinned(&plan, &node), "{:#?}", plan.mounts);
}

/// Its settings can name programs, and an agent could have written them before the first session of the account.
#[test]
fn an_account_whose_home_was_not_recorded_does_not_start_without_the_fence() {
    let mut host = Host::new();
    claude(&host);
    let recorded = host.home.join("accounts/claude-2");
    let later = host.home.join("accounts/claude-3");
    for home in [&recorded, &later] {
        std::fs::create_dir_all(home).unwrap();
    }
    host.chosen.homes = vec![chosen(&recorded)];
    let fence = on(&host, &host.path(&[".local/bin"]));
    let input = |home| SessionInput {
        support: VaultFenceSupport::KeychainSignIn,
        program: Some(Path::new("claude")),
        provider_homes: std::slice::from_ref(home),
        ..session("t1")
    };
    // Protected before any session of the account.
    let plan = policy_of(&fence, &session("t2")).plan().unwrap();
    assert!(plan.protects(&recorded.join("settings.json")));
    assert!(matches!(
        fence.for_session(&input(&recorded)),
        SessionFence::Unavailable(_)
    ));
    assert!(matches!(
        fence.for_session(&input(&later)),
        SessionFence::Refuse(SessionRefusal::Program(ProgramRefusal::NotRecorded { .. }))
    ));
}

#[test]
fn an_account_whose_home_was_swapped_does_not_stop_other_sessions() {
    let mut host = Host::new();
    claude(&host);
    let account = host.home.join("accounts/claude-2");
    std::fs::create_dir_all(&account).unwrap();
    host.chosen.homes = vec![chosen(&account)];
    let fence = on(&host, &host.path(&[".local/bin"]));
    std::fs::remove_dir(&account).unwrap();
    link(&account, &host.home);
    // The launcher refuses to make the home folder read-only.
    let policy = policy_of(&fence, &session("t2"));
    assert!(!policy.read_only_paths.contains(&account));
    // It stays out when somebody puts a folder there again.
    std::fs::remove_file(&account).unwrap();
    std::fs::create_dir(&account).unwrap();
    let input = SessionInput {
        support: VaultFenceSupport::KeychainSignIn,
        program: Some(Path::new("claude")),
        provider_homes: std::slice::from_ref(&account),
        ..session("t1")
    };
    assert!(matches!(fence.for_session(&input), SessionFence::Refuse(_)));
}

/// A full path says nothing about who put the program there.
#[test]
fn a_full_path_counts_only_when_it_was_recorded() {
    let mut host = Host::new();
    let (known, later) = (host.home.join("own/claude"), host.home.join("own/later"));
    file(&known, "native");
    file(&later, "native");
    host.chosen.programs = vec![chosen(&known)];
    let fence = on(&host, &host.path(&[]));
    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    assert!(plan.protects(&known), "before anybody starts it");
    // The next process of this host reads the list again.
    for fence in [fence, host.fence()] {
        let started = fence.unfenced_start(&known, &[], None).unwrap().unwrap();
        assert_eq!(started.program, known);
        assert!(
            fence
                .unfenced_start(Path::new("/bin/ls"), &[], None)
                .is_ok()
        );
        let refused = fence.unfenced_start(&later, &[], None).unwrap_err();
        assert!(
            matches!(refused, ProgramRefusal::NotRecorded { .. }),
            "{refused:?}"
        );
    }
}

/// The host starts again after an update, and what an agent changed before must not count then.
#[test]
fn a_program_that_agents_could_change_stays_refused_when_the_host_starts_again() {
    for by_name in [true, false] {
        let mut host = Host::new();
        let found = host.home.join(".local/bin/claude");
        file(&found, "native");
        std::fs::hard_link(&found, host.home.join("second")).unwrap();
        let folders: &[&str] = if by_name { &[".local/bin"] } else { &[] };
        if !by_name {
            host.chosen.programs = vec![chosen(&found)];
        }
        let path = host.path(folders);
        let fence = on(&host, &path);
        // Refused at once, and nothing started yet.
        fence.unfenced_start(&found, &[], Some(&path)).unwrap_err();
        drop(fence.for_session(&session("t1")));
        std::fs::remove_file(&found).unwrap();
        file(&found, "planted");
        for fence in [fence, on(&host, &path)] {
            for program in [Path::new("claude"), &found] {
                fence.unfenced_start(program, &[], Some(&path)).unwrap_err();
            }
        }
    }
}

/// It looks like a program of its own, and its settings name the one that starts.
#[test]
fn a_shim_of_a_version_manager_is_refused() {
    let host = Host::new();
    file(&host.home.join("mise/bin/mise"), "native");
    let shims = host.home.join("mise/shims");
    for name in ["claude", "node"] {
        link(&shims.join(name), &host.home.join("mise/bin/mise"));
    }
    let path = host.path(&["mise/shims"]);
    let fence = on(&host, &path);
    for name in ["claude", "node"] {
        let refused = fence
            .unfenced_start(Path::new(name), &[], Some(&path))
            .unwrap_err();
        assert!(refused.to_string().contains("version manager"), "{refused}");
    }
}
/// A version manager that nobody put on the list. An interpreter keeps its name wherever it really lies.
#[test]
fn an_interpreter_that_leads_to_a_program_with_another_name_is_refused() {
    let host = Host::new();
    file(&host.home.join("tool/bin/unknown-manager"), "native");
    let shims = host.home.join("tool/shims");
    link(
        &shims.join("node"),
        &host.home.join("tool/bin/unknown-manager"),
    );
    file(&host.home.join("python/bin/python3.13"), "native");
    link(
        &shims.join("python3"),
        &host.home.join("python/bin/python3.13"),
    );
    let path = host.path(&["tool/shims"]);
    let fence = on(&host, &path);
    let start = |name: &str| fence.unfenced_start(Path::new(name), &[], Some(&path));
    let refused = start("node").unwrap_err();
    assert!(refused.to_string().contains("version manager"), "{refused}");
    start("python3").unwrap();
}

/// Node and bun look for a module in every folder of that name above the package.
#[test]
fn the_modules_beside_a_package_cannot_be_changed() {
    let host = Host::new();
    let modules = host.home.join("global/node_modules");
    let package = modules.join("@provider/cli");
    file(&package.join("package.json"), "{}");
    file(&package.join("cli.js"), "#!/usr/bin/env node\n");
    file(&modules.join("helper/index.js"), "native");
    file(&host.home.join("node/bin/node"), "native");
    link(&host.home.join("bin/claude"), &package.join("cli.js"));
    let fence = on(&host, &host.path(&["bin", "node/bin"]));
    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    assert!(plan.protects(&package.join("cli.js")));
    assert!(plan.protects(&modules.join("helper/index.js")));
    assert!(plan.protects(&modules.join("planted/index.js")));
}
