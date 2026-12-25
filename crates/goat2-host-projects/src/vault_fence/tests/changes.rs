//! Settings of accounts that change while the fence is on.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use goat2_engine_api::vault_fence::{AccountChange, HostFence, RefusedAccount};

use super::super::{Choice, Chosen, FenceConfig, ProgramRefusal, VaultFence};
use super::sessions::start;
use super::{Host, file, session};

/// A host whose settings a test can change, with its fence.
struct Accounts {
    host: Host,
    now: Arc<Mutex<Chosen>>,
    fence: Arc<VaultFence>,
}

fn of(account: &str, path: &Path) -> Choice {
    Choice {
        path: path.to_path_buf(),
        source: format!("the setting of {account}"),
        account: Some(account.to_owned()),
    }
}

fn refused(account: &str, reason: &str) -> RefusedAccount {
    RefusedAccount {
        account: Some(account.to_owned()),
        refusal: ProgramRefusal::Account {
            account: account.to_owned(),
            reason: reason.to_owned(),
        },
    }
}

fn programs(choices: Vec<Choice>) -> Chosen {
    Chosen {
        programs: choices,
        ..Chosen::default()
    }
}

impl Accounts {
    /// The fence goes on with `first`.
    fn on(host: Host, first: Chosen) -> Self {
        let now = Arc::new(Mutex::new(first));
        let config = Self::config(&host, &now);
        let fence = VaultFence::new(config);
        fence.prepare();
        fence.record_programs();
        Self { host, now, fence }
    }

    fn config(host: &Host, now: &Arc<Mutex<Chosen>>) -> FenceConfig {
        let now = now.clone();
        FenceConfig {
            chosen: Arc::new(move || now.lock().unwrap().clone()),
            ..host.config()
        }
    }

    /// The settings are `after` now, and `account` is the one that changed.
    fn change(&self, account: &str, after: Chosen, chosen: Option<Chosen>) -> Vec<ProgramRefusal> {
        *self.now.lock().unwrap() = after;
        self.fence.accounts_changed(&AccountChange {
            accounts: vec![account.to_owned()],
            chosen,
        })
    }

    fn starts(&self, program: &Path) -> bool {
        self.fence.unfenced_start(program, &[], None).is_ok()
    }

    /// The same list after this host started again.
    fn again(&self) -> Arc<VaultFence> {
        VaultFence::new(Self::config(&self.host, &self.now))
    }
}

#[test]
fn a_program_that_a_person_chooses_counts_at_once() {
    let host = Host::new();
    let (old, new) = (host.home.join("own/old"), host.home.join("own/new"));
    file(&old, "native");
    file(&new, "native");
    let accounts = Accounts::on(host, programs(vec![of("a", &old)]));
    assert!(accounts.starts(&old) && !accounts.starts(&new));

    let after = programs(vec![of("a", &new)]);
    // The same change without the person: nothing is trusted because of it.
    let notes = accounts.change("a", after.clone(), None);
    assert!(!accounts.starts(&new), "{notes:?}");
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].to_string().contains("own/new"), "{notes:?}");

    assert_eq!(accounts.change("a", after.clone(), Some(after)), []);
    assert!(accounts.starts(&new));
    assert!(!accounts.fence.agent_writable(&new));
    let again = accounts.again();
    assert!(again.unfenced_start(&new, &[], None).is_ok(), "it is saved");
}

/// npm leaves the link and puts the program into another folder.
#[test]
fn an_update_by_goat_reaches_an_account_that_names_the_program_by_its_full_path() {
    let host = Host::new();
    let own = host.home.join("own");
    let link = own.join("bin/agent");
    let install = |folder: &str| {
        let program = own.join(folder).join("agent");
        file(&program, "native");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&program, &link).unwrap();
    };
    install("one");
    let accounts = Accounts::on(host, programs(vec![of("a", &link)]));
    assert!(accounts.starts(&link));
    install("two");
    assert!(!accounts.starts(&link), "nobody said that GOAT wrote it");
    accounts.fence.program_updated("agent", &link).unwrap();
    assert!(accounts.starts(&link));
    // The name does not stand for it. Only the account does.
    assert!(!accounts.starts(Path::new("agent")));
}

#[test]
fn a_command_without_a_folder_counts_unless_its_name_was_lost() {
    let host = Host::new();
    // The PATH of this process, because the settings are looked up there.
    let accounts = Accounts::on(host, Chosen::default());
    let known = programs(vec![of("a", Path::new("sh"))]);
    assert_eq!(accounts.change("a", known.clone(), Some(known)), []);
    let missing = programs(vec![of("a", Path::new("no-such-agent-here"))]);
    let notes = accounts.change("a", missing.clone(), Some(missing));
    assert!(
        matches!(notes[0].cause(), ProgramRefusal::NotRecorded { .. }),
        "{notes:?}"
    );
}

#[test]
fn what_something_running_could_change_does_not_count() {
    let host = Host::new();
    let program = host.home.join("own/agent");
    file(&program, "native");
    let accounts = Accounts::on(host, Chosen::default());
    let (_, session) = start(&accounts.fence, "t1");
    let after = programs(vec![of("a", &program)]);
    let notes = accounts.change("a", after.clone(), Some(after.clone()));
    assert!(notes[0].to_string().contains("still running"), "{notes:?}");
    drop(session);
    assert!(!accounts.starts(&program), "it could have changed it");
    assert_eq!(accounts.change("a", after.clone(), Some(after)), []);
    assert!(accounts.starts(&program));
}

/// A home in the data folder that a fenced account wrote to stays refused for good.
#[test]
fn a_home_that_agents_wrote_to_stays_refused() {
    let host = Host::new();
    let (home, other) = (
        host.data.join("own-home"),
        host.home.join("accounts/claude"),
    );
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let accounts = Accounts::on(host, Chosen::default());
    let homes = [home.clone()];
    let mut input = session("t1");
    input.provider_homes = &homes;
    drop(accounts.fence.for_session(&input));

    let at = |home: &Path| Chosen {
        homes: vec![of("a", home)],
        ..Chosen::default()
    };
    let notes = accounts.change("a", at(&home), Some(at(&home)));
    assert!(
        matches!(notes[0].cause(), ProgramRefusal::WrittenByAgents { .. }),
        "{notes:?}"
    );
    assert_eq!(accounts.change("a", at(&other), Some(at(&other))), []);
    assert!(accounts.fence.agent_writable(&home) && !accounts.fence.agent_writable(&other));
}

#[test]
fn refusals_follow_the_settings() {
    let host = Host::new();
    let script = host.home.join("agent/cli.js");
    file(&script, "");
    file(&host.home.join("bin/node"), "native");
    let unsafe_now = || Chosen {
        refused: vec![refused(
            "a",
            "its arguments name a file without its full path",
        )],
        ..Chosen::default()
    };
    let accounts = Accounts::on(host, unsafe_now());
    let refusal = || accounts.fence.account_refusal("a");
    assert!(refusal().is_some());
    // The person repairs it.
    let repaired = Chosen {
        arguments: vec![of("a", &script)],
        ..Chosen::default()
    };
    assert_eq!(accounts.change("a", repaired.clone(), Some(repaired)), []);
    assert_eq!(refusal(), None);
    let arguments = [script];
    let start = (accounts.fence).unfenced_start(Path::new("/bin/sh"), &arguments, None);
    assert!(start.is_ok(), "{start:?}");
    // And makes it unsafe again. The answer says why.
    let notes = accounts.change("a", unsafe_now(), Some(Chosen::default()));
    assert!(notes[0].to_string().contains("full path"), "{notes:?}");
    assert!(refusal().is_some());
}

/// A setting names a file that is not there, and an agent makes one. Another account changes later.
#[test]
fn a_file_that_appears_does_not_lift_the_refusal_of_another_account() {
    let host = Host::new();
    let script = host.home.join("work/cli.js");
    let missing = Chosen {
        refused: vec![refused("b", "its arguments name a file that is not there")],
        ..Chosen::default()
    };
    let accounts = Accounts::on(host, missing);
    file(&script, "planted");
    let after = Chosen {
        arguments: vec![of("b", &script)],
        ..Chosen::default()
    };
    for chosen in [None, Some(Chosen::default())] {
        assert_eq!(accounts.change("a", after.clone(), chosen), []);
        assert!(accounts.fence.account_refusal("b").is_some());
    }
    // Once nothing that it names is open, a change by a person lifts it. A change by somebody else does not.
    assert_eq!(accounts.change("a", Chosen::default(), None), []);
    assert!(accounts.fence.account_refusal("b").is_some());
    accounts.change("a", Chosen::default(), Some(Chosen::default()));
    assert_eq!(accounts.fence.account_refusal("b"), None);
}

#[test]
fn a_change_after_the_setting_went_off_leaves_no_list_behind() {
    let host = Host::new();
    let program: PathBuf = host.home.join("own/agent");
    file(&program, "native");
    let accounts = Accounts::on(host, Chosen::default());
    accounts.fence.retire();
    super::super::programs::Programs::forget(&accounts.host.data);
    let after = programs(vec![of("a", &program)]);
    assert_eq!(accounts.change("a", after.clone(), Some(after)), []);
    let fence = &accounts.fence;
    fence.program_installed("claude", &program).unwrap();
    fence.program_updated("claude", &program).unwrap();
    assert!(
        !accounts
            .host
            .data
            .join("vault-fence-programs.json")
            .exists()
    );
}
