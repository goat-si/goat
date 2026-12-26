use std::sync::Mutex as StdMutex;

use goat2_engine_api::vault_fence::{FenceDecision, FenceScope, HostFence};

use super::super::tests::{Host, file};
use super::*;

/// A place of this test's own, and what is installed there.
#[derive(Clone, Default)]
struct Shelf(Arc<StdMutex<Option<Arc<VaultFence>>>>);

impl Shelf {
    fn place(&self) -> Place {
        let shelf = self.0.clone();
        Arc::new(move |change| {
            let mut now = shelf.lock().unwrap();
            match change {
                Change::Install(fence) => *now = Some(fence.clone()),
                Change::Clear(fence) => {
                    now.take_if(|now| Arc::ptr_eq(now, fence));
                }
            }
        })
    }

    fn fence(&self) -> Option<Arc<VaultFence>> {
        self.0.lock().unwrap().clone()
    }

    /// Wait for the task that follows the setting.
    async fn until(&self, installed: bool) {
        let wait = async {
            while self.fence().is_some() != installed {
                tokio::task::yield_now().await;
            }
        };
        let limit = std::time::Duration::from_secs(10);
        tokio::time::timeout(limit, wait)
            .await
            .expect("the setting was not followed");
    }
}

fn setting(host: &Host, on: bool) -> SettingsStore {
    let text = format!(r#"{{"version":1,"settings":{{"vaultFenceEnabled":{on}}}}}"#);
    file(&host.data.join("settings.json"), &text);
    SettingsStore::open(&host.data)
}

fn entries(host: &Host) -> Vec<std::ffi::OsString> {
    let mut names: Vec<_> = (std::fs::read_dir(&host.home).unwrap())
        .chain(std::fs::read_dir(&host.data).unwrap())
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn off_makes_no_folder_and_starts_no_launcher() {
    let host = Host::new();
    let settings = setting(&host, false);
    let before = entries(&host);
    let shelf = Shelf::default();
    assert!(start_early_in(&shelf.place(), host.config(), 0).is_none());
    let (listener, _guard) = serve_in(shelf.place(), host.config(), None, 0, &settings).unwrap();
    assert_ne!(listener.local_addr().unwrap().port(), 0);
    // The product's own switch is off as well, whatever the setting says.
    setting(&host, true);
    let never: AskChosen = Arc::new(|| panic!("nobody may read the accounts"));
    start_early(&host.data, 0, never.clone());
    let (_listener, _guard) = serve(0, &host.data, &settings, never).unwrap();
    assert!(EARLY.lock().unwrap().is_none() && current().is_none());
    tokio::task::yield_now().await;
    assert!(shelf.fence().is_none());
    assert_eq!(host.asked(), 0);
    assert_eq!(entries(&host), before);
}

#[tokio::test]
async fn the_fence_follows_the_setting() {
    let host = Host::new();
    file(&host.home.join(".zshrc"), "");
    let settings = setting(&host, false);
    let shelf = Shelf::default();
    let (listener, _guard) = serve_in(shelf.place(), host.config(), None, 0, &settings).unwrap();
    settings.update(|s| s.vault_fence_enabled = true).unwrap();
    shelf.until(true).await;
    let first = shelf.fence().unwrap();
    assert_eq!(
        first.denied_ports(),
        [listener.local_addr().unwrap().port()]
    );
    assert!(matches!(
        first.decide(FenceScope::Startup),
        FenceDecision::Fenced(_)
    ));
    let list = host.data.join("vault-fence-programs.json");
    assert!(list.exists());

    settings.update(|s| s.vault_fence_enabled = false).unwrap();
    shelf.until(false).await;
    assert!(
        !list.exists(),
        "a person who turns it on again gets a new list"
    );
    settings.update(|s| s.vault_fence_enabled = true).unwrap();
    shelf.until(true).await;
    assert!(!Arc::ptr_eq(&first, &shelf.fence().unwrap()));
    // The host is gone.
    drop(settings);
    shelf.until(false).await;
}

#[tokio::test]
async fn a_host_that_starts_with_the_setting_on_is_fenced_when_serving_begins() {
    let host = Host::new();
    let settings = setting(&host, true);
    let shelf = Shelf::default();
    let (_listener, _guard) = serve_in(shelf.place(), host.config(), None, 0, &settings).unwrap();
    // No await in between: recovery may start agents right after this.
    assert!(shelf.fence().is_some());
    assert!(host.data.join("vault-fence-programs.json").exists());
}

/// In `main` there is no runtime.
#[test]
fn an_early_fence_denies_a_port_that_is_bound_already_and_is_kept() {
    let host = Host::new();
    setting(&host, true);
    let shelf = Shelf::default();
    let early = start_early_in(&shelf.place(), host.config(), 0).unwrap();
    let fence = shelf.fence().unwrap();
    assert_eq!(host.asked(), 1);
    let [port] = fence.denied_ports()[..] else {
        panic!("the login shell must not reach the main port");
    };
    std::net::TcpListener::bind(("127.0.0.1", port)).unwrap_err();

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    runtime.unwrap().block_on(async {
        let settings = SettingsStore::open(&host.data);
        let served = serve_in(shelf.place(), host.config(), Some(early), 0, &settings).unwrap();
        assert_eq!(served.0.local_addr().unwrap().port(), port);
        assert!(Arc::ptr_eq(&fence, &shelf.fence().unwrap()));
        let connect = tokio::net::TcpStream::connect(("127.0.0.1", port));
        let (accepted, connected) = tokio::join!(served.0.accept(), connect);
        accepted.unwrap();
        connected.unwrap();
    });
    assert_eq!(
        host.asked(),
        1,
        "the machine is asked once for one start of the host"
    );
}

#[test]
fn an_early_fence_protects_what_the_settings_name_and_the_names_follow_when_it_serves() {
    let mut host = Host::new();
    let program = host.home.join("own/claude");
    file(&program, "native");
    host.chosen.programs = vec![super::super::tests::chosen(&program)];
    setting(&host, true);
    let shelf = Shelf::default();
    let early = start_early_in(&shelf.place(), host.config(), 4100).unwrap();
    // This is where the login shell runs.
    let kept = early.fence.programs.keep();
    assert_eq!(kept, std::slice::from_ref(&program));
    let list = host.data.join("vault-fence-programs.json");
    assert!(!list.exists());
    let mut switch = Switch {
        place: shelf.place(),
        config: host.config(),
        port: 4100,
        fence: Some(early.fence),
    };
    switch.set(true);
    let text = std::fs::read_to_string(list).unwrap();
    assert!(text.contains(program.to_str().unwrap()), "{text}");
}

/// A second host must be refused by the lock of the data folder. The port of the first one is no reason of its own.
#[test]
fn an_early_start_leaves_a_port_that_was_set_by_hand_alone() {
    let host = Host::new();
    setting(&host, true);
    let first = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = first.local_addr().unwrap().port();
    let shelf = Shelf::default();
    let early = start_early_in(&shelf.place(), host.config(), port).unwrap();
    assert!(early.listener.is_none());
    assert_eq!(early.fence.denied_ports(), [port]);
    // Under the spawn lock: a child that another test starts at this moment holds the first listener until its exec.
    let again = goat2_engine_api::spawn_guard::create_locked(|| {
        drop(first);
        std::net::TcpListener::bind(("127.0.0.1", port))
    });
    again.expect("nobody holds it");
}

#[tokio::test]
async fn a_setting_changed_between_the_two_steps_counts() {
    let host = Host::new();
    setting(&host, true);
    let shelf = Shelf::default();
    let config = host.config();
    let early = std::thread::scope(|scope| {
        let start = scope.spawn(|| start_early_in(&shelf.place(), config, 0));
        start.join().unwrap()
    });
    let settings = setting(&host, false);
    let (listener, _guard) = serve_in(shelf.place(), host.config(), early, 0, &settings).unwrap();
    assert!(shelf.fence().is_none());
    assert_ne!(listener.local_addr().unwrap().port(), 0);
}

#[test]
fn a_fence_that_cannot_work_is_installed_and_refuses() {
    let mut host = Host::new();
    setting(&host, true);
    host.env.terminal_socket = Some(host.home.join("elsewhere.sock"));
    let shelf = Shelf::default();
    start_early_in(&shelf.place(), host.config(), 4100).unwrap();
    let decision = shelf.fence().unwrap().decide(FenceScope::Startup);
    assert!(matches!(decision, FenceDecision::Refuse(_)), "{decision:?}");
}

/// The settings of a newer GOAT are not used, but a person's yes to the fence must not turn into a no.
#[test]
fn a_file_that_cannot_be_used_whole_still_turns_the_fence_on() {
    for (text, on) in [
        (
            r#"{"version":2,"settings":{"vaultFenceEnabled":true}}"#,
            true,
        ),
        (
            r#"{"version":2,"settings":{"vaultFenceEnabled":false}}"#,
            false,
        ),
        (
            r#"{"version":1,"settings":{"vaultFenceEnabled":true,"goatBotAlerts":5}}"#,
            true,
        ),
        ("not json", false),
    ] {
        let host = Host::new();
        file(&host.data.join("settings.json"), text);
        let shelf = Shelf::default();
        start_early_in(&shelf.place(), host.config(), 4100);
        assert_eq!(shelf.fence().is_some(), on, "{text}");
    }
}

#[test]
fn a_session_does_not_stay_enforced_when_the_setting_goes_off() {
    use goat2_sandbox::{FenceStatus, FenceUnavailable};

    use super::super::{SessionFence, ended_by, session_status};
    let host = Host::new();
    let mut switch = Switch {
        place: Arc::new(|_| {}),
        config: host.config(),
        port: 1,
        fence: None,
    };
    switch.set(true);
    let fence = switch.fence.clone().unwrap();
    let answer = fence.for_session(&super::super::tests::session("t1"));
    let state = answer.state(7).unwrap();
    let SessionFence::Request { request, .. } = answer else {
        panic!("{answer:?}");
    };
    let started = goat2_engine_api::vault_fence::FencedCommand::new(request.clone(), "/bin/sh");
    let mut child = started.spawn_std().unwrap().confirm_blocking().unwrap();
    child.wait().unwrap();
    request.record_confirmed().unwrap();
    let enforced = session_status(&state, 7) == FenceStatus::Enforced;
    assert_eq!(enforced, !cfg!(target_os = "linux"));
    switch.set(false);
    // On again makes another fence, and the mark stays on the one that started this session.
    switch.set(true);
    let reason = FenceUnavailable::ModeChanged;
    assert_eq!(ended_by(&state), Some(reason));
    assert_eq!(
        session_status(&state, 7),
        FenceStatus::Unavailable { reason }
    );
}

/// A host that crashed leaves private folders behind. The next one removes them, and keeps what it made itself meanwhile.
#[tokio::test]
async fn private_folders_of_an_earlier_run_go_when_the_host_serves() {
    let host = Host::new();
    let settings = setting(&host, true);
    let parent = host.data.join(PRIVATE_STARTS);
    let left = parent.join("0011223344556677");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("kept"), "x").unwrap();
    let long_ago = SystemTime::now() - std::time::Duration::from_secs(3600);
    std::fs::File::open(&left)
        .unwrap()
        .set_modified(long_ago)
        .unwrap();

    let shelf = Shelf::default();
    let config = host.config();
    let early = std::thread::scope(|scope| {
        let start = scope.spawn(|| start_early_in(&shelf.place(), config, 0));
        start.join().unwrap()
    });
    let fence = shelf.fence().unwrap();
    let own = HostFence::private_folder(&*fence).unwrap().unwrap();
    let _served = serve_in(shelf.place(), host.config(), early, 0, &settings).unwrap();
    assert!(!left.exists());
    assert!(own.path().is_dir());
}
