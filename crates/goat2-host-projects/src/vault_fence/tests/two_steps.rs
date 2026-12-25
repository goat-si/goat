//! A host that starts with the setting on writes down what is trusted in two steps, with the login shell in between.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use goat2_engine_api::vault_fence::{FenceScope, HostFence, RefusedAccount};

use super::super::{Choice, Chosen, FenceConfig, ProgramRefusal, VaultFence};
use super::{Host, chosen, file, link, policy_of, session};

const LIST: &str = "vault-fence-programs.json";

fn first_step(host: &Host) -> Arc<VaultFence> {
    let fence = host.fence();
    fence.record_settings();
    fence
}

fn second_step(host: &Host, fence: &VaultFence, folders: &[&str]) {
    let path = host.path(folders);
    (fence.programs.record(&path, host.chosen.clone())).unwrap();
}

fn found(host: &Host, fence: &VaultFence, name: &str, folders: &[&str]) -> Option<PathBuf> {
    let path = host.path(folders);
    let start = fence.unfenced_start(Path::new(name), &[], Some(&path));
    start.ok().map(|start| start.unwrap().program)
}

#[test]
fn the_login_shell_cannot_change_what_the_settings_name() {
    let mut host = Host::new();
    let (program, home) = (host.home.join("own/claude"), host.home.join("accounts/2"));
    file(&program, "native");
    std::fs::create_dir_all(&home).unwrap();
    host.chosen.programs = vec![chosen(&program)];
    host.chosen.homes = vec![chosen(&home)];
    let fence = first_step(&host);
    drop(fence.decide(FenceScope::Startup).request().unwrap());
    let kept = fence.programs.keep();
    assert!(kept.contains(&program) && kept.contains(&home), "{kept:?}");
    assert!(!fence.agent_writable(&program));
    // Half of a list would count as a whole one after the next start.
    assert!(!host.data.join(LIST).exists());
    second_step(&host, &fence, &[]);
    assert!(host.data.join(LIST).exists());
}

#[test]
fn names_are_looked_for_on_the_path_from_the_login_shell_and_only_once() {
    let host = Host::new();
    file(&host.home.join("early/claude"), "native");
    file(&host.home.join("late/claude"), "native");
    let fence = first_step(&host);
    assert_eq!(found(&host, &fence, "claude", &["early"]), None);
    second_step(&host, &fence, &["late", "early"]);
    let claude = Some(host.home.join("late/claude"));
    assert_eq!(found(&host, &fence, "claude", &["early"]), claude);
    // The next start of the host has a list. Another PATH, an earlier program and a new one change nothing.
    file(&host.home.join("planted/claude"), "planted");
    file(&host.home.join("planted/grok"), "planted");
    let next = first_step(&host);
    second_step(&host, &next, &["planted", "early"]);
    assert_eq!(found(&host, &next, "claude", &["planted"]), claude);
    assert_eq!(found(&host, &next, "grok", &["planted"]), None);
}

/// The first step has no name for its interpreter yet.
#[test]
fn a_script_that_needs_an_interpreter_by_name_waits_for_the_second_step() {
    let mut host = Host::new();
    let script = host.home.join("own/agent/cli.js");
    file(&script, "#!/usr/bin/env goat-test-node\n");
    file(&host.home.join("bin/goat-test-node"), "native");
    host.chosen.programs = vec![chosen(&script)];
    let fence = first_step(&host);
    assert!(fence.unfenced_start(&script, &[], None).is_err());
    second_step(&host, &fence, &["bin"]);
    let start = fence.unfenced_start(&script, &[], None).unwrap().unwrap();
    assert_eq!(start.program, host.home.join("bin/goat-test-node"));
}

/// The login shell could have put something else there.
#[test]
fn what_was_lost_between_the_steps_does_not_come_back() {
    let mut host = Host::new();
    let program = host.home.join("own/claude");
    file(&program, "native");
    host.chosen.programs = vec![chosen(&program)];
    let fence = first_step(&host);
    std::fs::rename(&program, host.home.join("away")).unwrap();
    drop(fence.decide(FenceScope::Startup).request().unwrap());
    file(&program, "planted");
    second_step(&host, &fence, &[]);
    for fence in [&fence, &host.fence()] {
        assert!(fence.unfenced_start(&program, &[], None).is_err());
    }
}

#[test]
fn a_bare_name_from_a_setting_stands_for_the_program_that_was_found_first() {
    let mut host = Host::new();
    file(&host.home.join("bin/my-agent"), "native");
    let of = |name: &str, setting: &str| Choice {
        path: name.into(),
        source: setting.to_owned(),
        account: None,
    };
    host.chosen.programs = vec![
        of("my-agent", "the command of Work"),
        of("missing", "the command of Home"),
    ];
    let fence = host.fence();
    second_step(&host, &fence, &["bin"]);
    file(&host.home.join("planted/my-agent"), "planted");
    file(&host.home.join("planted/missing"), "planted");
    let path = ["planted", "bin"];
    let program = host.home.join("bin/my-agent");
    assert_eq!(
        found(&host, &fence, "my-agent", &path),
        Some(program.clone())
    );
    let plan = policy_of(&fence, &session("t1")).plan().unwrap();
    assert!(plan.protects(&program));
    let refused = fence.unfenced_start(Path::new("missing"), &[], Some(&host.path(&path)));
    let text = refused.unwrap_err().to_string();
    assert!(text.contains("the command of Home"), "{text}");
}

/// Settings can name one path twice, and each of the two steps sees all of them.
#[test]
fn a_setting_is_named_once() {
    let mut host = Host::new();
    let program = host.home.join("own/claude");
    let of = |setting: &str| Choice {
        path: program.clone(),
        source: setting.to_owned(),
        account: None,
    };
    host.chosen.programs = vec![of("the path of Work"), of("the path of Home")];
    let fence = first_step(&host);
    second_step(&host, &fence, &[]);
    let text = fence
        .unfenced_start(&program, &[], None)
        .unwrap_err()
        .to_string();
    assert!(
        text.contains("from the path of Work and the path of Home."),
        "{text}"
    );
}

#[test]
fn an_account_stays_refused_for_as_long_as_the_host_runs() {
    let mut host = Host::new();
    let refused = |account: Option<&str>, reason: &str| RefusedAccount {
        account: account.map(str::to_owned),
        refusal: ProgramRefusal::Account {
            account: "Work".to_owned(),
            reason: reason.to_owned(),
        },
    };
    host.chosen.refused = vec![refused(Some("codex-2"), "its command is not a full path")];
    let fence = first_step(&host);
    let is_refused = |fence: &VaultFence, account: &str| fence.account_refusal(account).is_some();
    assert!(is_refused(&fence, "codex-2") && !is_refused(&fence, "codex"));
    // GOAT puts a damaged file aside between the steps, so the second one no longer sees it.
    host.chosen.refused.clear();
    second_step(&host, &fence, &[]);
    assert!(is_refused(&fence, "codex-2"));
    // The next start reads the settings again, also when it has a list.
    let next = first_step(&host);
    assert!(!is_refused(&next, "codex-2"));
    host.chosen.refused = vec![refused(None, "nobody knows the accounts")];
    let next = first_step(&host);
    assert!(is_refused(&next, "codex-2") && is_refused(&next, "codex"));
}

/// The names of GOAT's own tools and of interpreters come from this module, the others from the providers.
#[test]
fn a_provider_that_nobody_named_is_not_written_down() {
    let mut host = Host::new();
    host.chosen.names = vec!["claude".to_owned()];
    for name in ["claude", "grok", "node"] {
        file(&host.home.join("bin").join(name), "native");
    }
    link(&host.home.join("bin/python3"), Path::new("/bin/sh"));
    let fence = host.fence();
    second_step(&host, &fence, &["bin"]);
    let is_found = |name| found(&host, &fence, name, &["bin"]).is_some();
    assert!(is_found("claude") && is_found("node") && !is_found("grok"));
}

/// The settings page, for example, changes other settings all the time.
#[test]
fn the_accounts_are_read_once_for_each_step() {
    let host = Host::new();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let fence = VaultFence::new(FenceConfig {
        chosen: Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            Chosen::default()
        }),
        ..host.config()
    });
    fence.record_settings();
    for _ in 0..3 {
        fence.record_programs();
    }
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

#[test]
fn a_machine_that_cannot_fence_refuses_no_account() {
    let mut host = Host::new();
    host.chosen.refused = vec![RefusedAccount {
        account: None,
        refusal: ProgramRefusal::NotRecorded {
            name: "claude".to_owned(),
        },
    }];
    host.answers(Err("user_namespace_blocked"));
    let fence = first_step(&host);
    fence.prepare();
    assert_eq!(fence.account_refusal("claude"), None);
}
