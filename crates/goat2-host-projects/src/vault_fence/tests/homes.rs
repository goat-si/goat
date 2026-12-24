//! Homes of accounts whose sessions run without the fence, and which of them agents could write to.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_engine_api::vault_fence::{FenceDecision, FenceScope, HostFence, VaultFenceSupport};

use super::super::programs::Programs;
use super::super::{ProgramRefusal, SessionFence, SessionInput, SessionRefusal, VaultFence};
use super::{Host, chosen, file, link, policy_of, session};

const LIST: &str = "vault-fence-programs.json";

/// The host starts with the setting on, or a person turns it on.
fn on(host: &Host) -> Arc<VaultFence> {
    let fence = host.fence();
    let path = host.path(&[]);
    (fence.programs.record(&path, host.chosen.clone())).unwrap();
    fence
}

fn off(host: &Host, fence: &VaultFence) {
    fence.retire();
    Programs::forget(&host.data);
}

/// Why a session of an account with its sign-in in the Keychain does not start with this home. None when it does.
fn refusal(fence: &Arc<VaultFence>, home: &Path) -> Option<ProgramRefusal> {
    let answer = fence.for_session(&SessionInput {
        support: VaultFenceSupport::KeychainSignIn,
        provider_homes: &[home.to_path_buf()],
        ..session("t1")
    });
    match answer {
        SessionFence::Unavailable(_) => None,
        SessionFence::Refuse(SessionRefusal::Program(refusal)) => Some(refusal),
        other => panic!("{other:?}"),
    }
}

fn is_written_by_agents(fence: &Arc<VaultFence>, home: &Path) -> bool {
    refusal(fence, home)
        .is_some_and(|refusal| matches!(refusal.cause(), ProgramRefusal::WrittenByAgents { .. }))
}

/// The account has a token, so its session is fenced.
fn run_fenced(fence: &Arc<VaultFence>, homes: &[PathBuf]) -> SessionFence {
    fence.for_session(&SessionInput {
        provider_homes: homes,
        ..session("t2")
    })
}

fn is_fenced(answer: &SessionFence) -> bool {
    matches!(answer, SessionFence::Request { .. })
}

/// An account runs fenced, and then its sign-in moves to the Keychain.
#[test]
fn a_home_that_a_fenced_session_could_write_to_never_counts_again() {
    let mut host = Host::new();
    let home = host.data.join("provider-homes/claude-2");
    let other = host.data.join("provider-homes/claude-3");
    host.chosen.homes = vec![chosen(&home)];
    let fence = on(&host);
    assert_eq!(refusal(&fence, &home), None, "nobody wrote there yet");
    let answer = run_fenced(&fence, std::slice::from_ref(&home));
    assert!(is_fenced(&answer) && home.is_dir());
    let check = |fence: &Arc<VaultFence>, when: &str| {
        assert!(is_written_by_agents(fence, &home), "{when}");
        assert_eq!(refusal(fence, &other), None, "{when}: no agent was there");
    };
    check(&fence, "while it runs");
    drop(answer);
    check(&fence, "after it ended");
    let next = on(&host);
    check(&next, "after a restart of the host");
    off(&host, &next);
    let again = on(&host);
    check(&again, "after off and on");
    off(&host, &again);
    off(&host, &again);
    check(
        &on(&host),
        "after off, a restart with the setting off, and on",
    );

    let refusal = refusal(&again, &home).unwrap().to_string();
    for part in [
        "another home folder",
        "claude-2",
        "the setting for claude-2",
    ] {
        assert!(refusal.contains(part), "{refusal}");
    }
}

#[test]
fn a_home_is_refused_under_every_name_it_has() {
    let host = Host::new();
    let home = host.data.join("claude-home");
    let fence = on(&host);
    drop(run_fenced(&fence, std::slice::from_ref(&home)));
    file(&home.join("settings.json"), "{}");
    let alias = host.home.join("alias");
    link(&alias, &home);
    let mut names = vec![
        alias,
        home.join("settings.json"),
        home.join("not-there-yet"),
        host.data.clone(),
        host.data.join("threads/../claude-home"),
    ];
    // Where the file system does not tell them apart.
    let other_case = host.data.join("Claude-Home");
    if other_case.exists() {
        names.push(other_case);
    }
    for name in names {
        assert!(is_written_by_agents(&fence, &name), "{name:?}");
    }
}

/// A version or sign-in check of the account writes to its home as well.
#[test]
fn a_home_that_a_fenced_check_could_write_to_does_not_count() {
    let host = Host::new();
    let home = host.data.join("provider-homes/claude-2");
    std::fs::create_dir_all(&home).unwrap();
    let fence = on(&host);
    let decision = fence.decide(FenceScope::Provider {
        home: Some(&home),
        folder: None,
    });
    assert!(matches!(decision, FenceDecision::Fenced(_)));
    for fence in [fence, on(&host)] {
        assert!(is_written_by_agents(&fence, &home));
    }
}

/// The host before this one, or its own older fence, wrote a home down after this fence read the list.
#[test]
fn a_home_that_an_earlier_fence_writes_down_late_counts_at_once() {
    let host = Host::new();
    let home = host.data.join("provider-homes/claude-2");
    let old = on(&host);
    off(&host, &old);
    let new = on(&host);
    assert_eq!(refusal(&new, &home), None);
    drop(run_fenced(&old, std::slice::from_ref(&home)));
    assert!(is_written_by_agents(&new, &home));
    // Nor does the new one save over it.
    let program = host.home.join("own/claude");
    file(&program, "native");
    new.program_installed("claude", &program).unwrap();
    assert!(is_written_by_agents(&host.fence(), &home));
}

/// Otherwise a later host would trust a home that this session wrote to.
#[test]
fn a_fenced_start_is_refused_when_its_home_cannot_be_written_down() {
    let host = Host::new();
    let home = host.data.join("provider-homes/claude-2");
    let fence = on(&host);
    drop(run_fenced(&fence, &[]));
    let allow = |mode| {
        std::fs::set_permissions(&host.data, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(0o500);
    let without_home = run_fenced(&fence, &[]);
    let session = run_fenced(&fence, std::slice::from_ref(&home));
    let check = fence.decide(FenceScope::Provider {
        home: Some(&home),
        folder: None,
    });
    allow(0o700);
    assert!(is_fenced(&without_home), "{without_home:?}");
    let SessionFence::Refuse(SessionRefusal::Fence(error)) = session else {
        panic!("{session:?}");
    };
    assert_eq!(error.failure.code(), "homes_not_saved");
    assert!(matches!(check, FenceDecision::Refuse(_)), "{check:?}");
    assert!(!home.exists());
    assert_eq!(refusal(&fence, &home), None, "no agent was there");
    assert!(is_fenced(&run_fenced(&fence, std::slice::from_ref(&home))));
}

/// The same for a program that no longer counts: after a restart it would count again.
#[test]
fn a_fenced_start_is_refused_when_a_lost_program_cannot_be_saved() {
    let mut host = Host::new();
    let program = host.home.join("own/claude");
    file(&program, "native");
    host.chosen.programs = vec![chosen(&program)];
    let fence = on(&host);
    drop(run_fenced(&fence, &[]));
    std::fs::remove_file(&program).unwrap();
    let allow = |mode| {
        std::fs::set_permissions(&host.data, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(0o500);
    // Also the second time, when nothing new is lost.
    let answers = [(); 2].map(|()| run_fenced(&fence, &[]));
    allow(0o700);
    for answer in answers {
        let SessionFence::Refuse(SessionRefusal::Fence(error)) = answer else {
            panic!("{answer:?}");
        };
        assert_eq!(error.failure.code(), "programs_not_saved");
    }
    assert!(is_fenced(&run_fenced(&fence, &[])));
    file(&program, "planted");
    host.fence()
        .unfenced_start(&program, &[], None)
        .unwrap_err();
}

#[test]
fn a_list_that_is_broken_or_older_trusts_no_home_in_the_data_folder() {
    let older = r#"{"names":{"claude":"CLAUDE"},"programs":["CLAUDE"],"homes":["OUTSIDE"]}"#;
    let nothing = r#""names":{},"programs":{},"arguments":{},"homes":{},"sources":{}"#;
    for text in [
        "",
        "not json",
        older,
        r#"{"version":2,"recorded":null}"#,
        &*format!(r#"{{"version":2,"recorded":{{{nothing}}},"fenced_homes":null}}"#),
        &*format!(r#"{{"version":3,"recorded":{{{nothing}}},"fenced_homes":[]}}"#),
        &*format!(r#"{{"version":2,"recorded":{{{nothing}}},"fenced_homes":[],"more":1}}"#),
    ] {
        let mut host = Host::new();
        let program = host.home.join("own/claude");
        file(&program, "native");
        let inside = host.data.join("provider-homes/claude-2");
        let outside = host.home.join("accounts/claude-3");
        std::fs::create_dir_all(&outside).unwrap();
        host.chosen.homes = vec![chosen(&outside)];
        let text = text
            .replace("CLAUDE", program.to_str().unwrap())
            .replace("OUTSIDE", outside.to_str().unwrap());
        file(&host.data.join(LIST), &text);
        let fence = on(&host);
        assert!(is_written_by_agents(&fence, &inside), "{text}");
        assert!(refusal(&fence, &outside).is_some(), "{text}");
        assert!(fence.unfenced_start(&program, &[], None).is_err(), "{text}");
        assert!(fence.agent_writable(&host.data.join("tools")), "{text}");
        let answer = run_fenced(&fence, std::slice::from_ref(&inside));
        assert!(is_fenced(&answer), "{text}: {answer:?}");
        drop(answer);
        off(&host, &fence);
        let fence = on(&host);
        assert!(is_written_by_agents(&fence, &inside), "{text}: again");
        assert_eq!(refusal(&fence, &outside), None, "{text}: a person's yes");
    }
}

#[test]
fn what_the_list_looks_like() {
    let mut host = Host::new();
    let program = host.home.join("own/claude");
    file(&program, "native");
    let account = host.home.join("accounts/claude-2");
    std::fs::create_dir_all(&account).unwrap();
    let inside = host.data.join("provider-homes/claude-3");
    host.chosen.programs = vec![chosen(&program)];
    host.chosen.homes = vec![chosen(&account), chosen(&inside)];
    let fence = on(&host);
    drop(run_fenced(&fence, std::slice::from_ref(&inside)));
    let read = || -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(host.data.join(LIST)).unwrap()).unwrap()
    };
    assert_eq!(
        read()["recorded"]["programs"],
        serde_json::json!({ (program.to_str().unwrap()): [program] })
    );
    let list = serde_json::json!({
        "version": 2,
        "recorded": {
            "names": read()["recorded"]["names"],
            "programs": { (program.to_str().unwrap()): [program] },
            "arguments": {},
            "homes": { (account.to_str().unwrap()): [account] },
            "settings": {},
            "sources": {
                (program.to_str().unwrap()): "the setting for claude",
                (account.to_str().unwrap()): "the setting for claude-2",
                (inside.to_str().unwrap()): "the setting for claude-3",
            },
        },
        "fenced_homes": [inside],
    });
    assert_eq!(read(), list);
    off(&host, &fence);
    let list = serde_json::json!({ "version": 2, "recorded": null, "fenced_homes": [inside] });
    assert_eq!(read(), list);
}

#[test]
fn a_home_where_every_agent_can_write_or_that_leads_out_of_the_data_folder_does_not_count() {
    let mut host = Host::new();
    let elsewhere = host.home.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    link(&host.data.join("provider-homes/moved"), &elsewhere);
    let homes = [
        "worktrees/p/w",
        "projects/p",
        "repos/r",
        "agent-downloads",
        "threads/t1/artifacts",
        "checkpoints/a.git",
        "cache/mcp-lazy/t1",
        "cache",
        "provider-homes/moved",
    ]
    .map(|name| host.data.join(name));
    for home in &homes {
        std::fs::create_dir_all(home).unwrap();
    }
    let fence = on(&host);
    for home in &homes {
        assert!(refusal(&fence, home).is_some(), "{home:?}");
    }
    off(&host, &fence);
    host.chosen.homes = homes.iter().map(|home| chosen(home)).collect();
    let fence = on(&host);
    let (moved, open) = homes.split_last().unwrap();
    for home in &open[..7] {
        assert!(refusal(&fence, home).is_some(), "{home:?} was chosen");
    }
    // A person chose this one, and it is protected where it is.
    assert_eq!(refusal(&fence, moved), None);
    let plan = policy_of(&fence, &session("t2")).plan().unwrap();
    assert!(plan.protects(&elsewhere.join("settings.json")));
}

/// Claude keeps settings in a file beside its home.
#[test]
fn a_file_can_be_a_home() {
    let mut host = Host::new();
    let settings = host.home.join(".claude.json");
    let linked = host.home.join("linked.json");
    for file_home in [&settings, &linked] {
        file(file_home, "{}");
    }
    std::fs::hard_link(&linked, host.home.join("second")).unwrap();
    host.chosen.homes = vec![chosen(&settings), chosen(&linked)];
    let fence = on(&host);
    assert_eq!(refusal(&fence, &settings), None);
    let plan = policy_of(&fence, &session("t2")).plan().unwrap();
    assert!(plan.protects(&settings));
    let refused = refusal(&fence, &linked).unwrap();
    assert!(refused.to_string().contains("second name"), "{refused}");
    // A second name that is made later counts too.
    std::fs::hard_link(&settings, host.home.join("third")).unwrap();
    let refused = refusal(&fence, &settings).unwrap();
    assert!(refused.to_string().contains("second name"), "{refused}");

    let hidden = host.data.join("claude-home/settings.json");
    file(&hidden, "{}");
    assert_eq!(refusal(&fence, &hidden), None);
    std::fs::hard_link(&hidden, host.home.join("fourth")).unwrap();
    let refused = refusal(&fence, &hidden).unwrap();
    assert!(refused.to_string().contains("second name"), "{refused}");
}

#[test]
fn a_fenced_session_writes_to_its_homes_in_this_data_folder_only() {
    let host = Host::new();
    let fence = on(&host);
    let homes = [
        host.data.join("provider-homes/claude-2"),
        host.data.join("provider-homes/claude-2/settings.json"),
        host.data.join("provider-homes/shared"),
        host.home.join("accounts/claude-2"),
    ];
    file(&homes[1], "{}");
    let input = SessionInput {
        provider_homes: &homes,
        ..session("t2")
    };
    let policy = policy_of(&fence, &input);
    for (home, is_open) in homes.iter().zip([true, false, true, false]) {
        assert_eq!(policy.visible_subdirs.contains(home), is_open, "{home:?}");
    }
    assert!(!policy.plan().unwrap().protects(&homes[1]));
    for home in &homes[..3] {
        assert!(is_written_by_agents(&fence, home), "{home:?}");
    }
    // A policy cannot open a single file, and another GOAT does not know what this one writes.
    let alone = host.data.join("settings-of-an-account.json");
    file(&alone, "{}");
    for home in [alone, host.home.join(".goat2-dev/claude-home")] {
        let answer = run_fenced(&fence, std::slice::from_ref(&home));
        assert!(matches!(answer, SessionFence::Refuse(_)), "{home:?}");
        assert!(refusal(&fence, &home).is_some(), "{home:?}");
    }
}
