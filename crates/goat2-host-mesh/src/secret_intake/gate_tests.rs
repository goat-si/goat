use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::tests::{Keys, NOW, answer_from_phone_3};
use super::*;

const SCOPE: &str = "project:p";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// After this no stored value is left.
const LIFE_MS: i64 = 25 * 60 * 60 * 1000;

fn host(dir: &std::path::Path) -> SecretIntake {
    SecretIntake::open_in(dir, Box::new(Keys))
}

fn listed(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

fn burn(host: &SecretIntake, request_id: &str, device: &str, node: Option<&str>) {
    let id = BurnId {
        request_id,
        thread_id: "thr_1",
        target_node_id: "me",
        canonical_origin: None,
    };
    let source = BurnSource {
        device,
        key: "key",
        node,
    };
    host.ledger()
        .unwrap()
        .check_and_burn(&id, SCOPE, &source, NOW)
        .unwrap();
}

fn blocked(host: &SecretIntake) -> bool {
    host.check_scope(SCOPE, NOW).is_err()
}

#[test]
fn after_a_start_a_value_waits_for_the_list_of_its_source() {
    let dir = tempfile::tempdir().unwrap();
    let first = host(dir.path());
    assert!(!blocked(&first), "nothing sealed yet");
    burn(&first, "req_1", "phone", None);
    assert!(blocked(&first));
    first.compare_phones(Some(&listed(&["phone"])), NOW);
    assert!(!blocked(&first));

    burn(&first, "req_2", "hub_phone", Some("hub"));
    assert!(blocked(&first), "no snapshot yet");
    first.compare_nodes(&listed(&["hub"]), NOW);
    assert!(!blocked(&first));
    drop(first);

    let second = host(dir.path());
    second.compare_nodes(&listed(&["hub"]), NOW);
    assert!(
        blocked(&second),
        "the phone list was not compared since the start"
    );
    second.compare_phones(None, NOW);
    assert!(blocked(&second), "an unreadable list opens nothing");
    second.compare_phones(Some(&listed(&["phone"])), NOW);
    assert!(!blocked(&second), "and revokes nobody");
    // The stored values have expired by then, so a machine whose Pen never answers is not blocked for good.
    drop(second);
    assert!(host(dir.path()).check_scope(SCOPE, NOW + DAY_MS).is_err());
    assert_eq!(host(dir.path()).check_scope(SCOPE, NOW + LIFE_MS), Ok(()));
}

#[test]
fn a_revoked_value_is_blocked_until_it_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let first = host(dir.path());
    burn(&first, "req_1", "phone", None);
    burn(&first, "req_2", "phone", Some("hub"));
    first.compare_nodes(&listed(&["hub"]), NOW);
    first.compare_phones(Some(&listed(&[])), NOW);
    assert!(blocked(&first));
    assert_eq!(first.check_scope("project:q", NOW), Ok(()));
    assert!(first.check_scope(SCOPE, NOW + DAY_MS).is_err());
    assert_eq!(
        first.check_scope(SCOPE, NOW + LIFE_MS),
        Ok(()),
        "a project is not blocked for good when nothing can remove the value"
    );
    drop(first);

    let second = host(dir.path());
    let works = Arc::new(AtomicUsize::new(0));
    let calls = works.clone();
    assert!(second.set_remove_answer(Box::new(move |answer| {
        assert_eq!(
            answer.request_id, "req_1",
            "the hub's phone is not this machine's phone"
        );
        calls.fetch_add(1, Ordering::SeqCst) > 0
    })));
    second.compare_nodes(&listed(&["hub"]), NOW);
    second.compare_phones(Some(&listed(&[])), NOW);
    assert!(!blocked(&second), "the second attempt removed it");
    second.compare_phones(Some(&listed(&[])), NOW);
    assert_eq!(works.load(Ordering::SeqCst), 2, "and it is not tried again");
}

#[test]
fn a_revoked_machine_blocks_what_it_passed_on() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    host.compare_phones(Some(&listed(&[])), NOW);
    host.compare_nodes(&listed(&["hub"]), NOW);
    burn(&host, "req_1", "phone", Some("hub"));
    assert!(!blocked(&host));
    host.forget_nodes();
    assert!(
        blocked(&host),
        "without a Pen session nobody hears of a revoke"
    );
    host.compare_nodes(&listed(&["hub"]), NOW);
    assert!(!blocked(&host));
    host.compare_nodes(&listed(&["another mesh"]), NOW);
    assert!(blocked(&host));
}

#[test]
fn a_failed_revoke_closes_the_gate_until_it_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let host = host(dir.path());
    burn(&host, "req_1", "phone", None);
    host.compare_phones(Some(&listed(&["phone"])), NOW);
    let pragma = |sql| host.ledger().unwrap().lock().execute_batch(sql).unwrap();
    pragma("PRAGMA query_only=ON");
    host.compare_phones(Some(&listed(&[])), NOW);
    assert!(blocked(&host));
    pragma("PRAGMA query_only=OFF");
    assert!(blocked(&host));
    host.compare_phones(Some(&listed(&[])), NOW);
    assert_eq!(host.ledger().unwrap().awaiting_removal().unwrap().len(), 1);
}

/// Real keys, but the lookup of the phone's key takes as long as the test wants.
struct SlowKeys {
    asked: std::sync::mpsc::Sender<()>,
    go_on: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl IntakeKeys for SlowKeys {
    fn host_identity(&self) -> Option<goat2_pen_proto::identity::PenIdentity> {
        Keys.host_identity()
    }
    fn device_sign_pub(&self, id: &str, noise_pub: &str) -> Option<String> {
        let found = Keys.device_sign_pub(id, noise_pub);
        self.asked.send(()).unwrap();
        self.go_on.lock().unwrap().recv().unwrap();
        found
    }
}

#[test]
fn a_phone_that_is_removed_during_its_answer_leaves_nothing_usable() {
    use std::sync::mpsc::channel;
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let (asked_tx, asked) = channel();
    let (go_on, go_on_rx) = channel();
    let host = SecretIntake::open_in(
        dir.path(),
        Box::new(SlowKeys {
            asked: asked_tx,
            go_on: std::sync::Mutex::new(go_on_rx),
        }),
    );
    host.compare_nodes(&listed(&[]), NOW);
    let (removed_tx, removed) = channel();
    std::thread::scope(|threads| {
        threads.spawn(|| {
            go_on.send(()).unwrap();
            answer_from_phone_3(&host);
        });
        // The offer, and then the answer, which now holds its checked sender.
        asked.recv().unwrap();
        asked.recv().unwrap();
        threads.spawn(|| {
            host.compare_phones(Some(&listed(&[])), NOW);
            removed_tx.send(()).unwrap();
        });
        assert!(
            removed.recv_timeout(Duration::from_millis(200)).is_err(),
            "it waits"
        );
        go_on.send(()).unwrap();
        removed.recv_timeout(Duration::from_secs(10)).unwrap();
    });
    assert!(blocked(&host));
}

#[test]
fn a_ledger_that_is_lost_replaced_or_older_is_noticed_at_every_start() {
    type Change = fn(&std::path::Path, &std::path::Path);
    let changes: [(&str, Change); 5] = [
        ("deleted", |ledger, _| std::fs::remove_file(ledger).unwrap()),
        ("empty", |ledger, _| {
            std::fs::remove_file(ledger).unwrap();
            std::fs::write(ledger, "").unwrap();
        }),
        ("older copy", |ledger, copy| {
            std::fs::remove_file(ledger).unwrap();
            std::fs::copy(copy, ledger).unwrap();
        }),
        ("folder deleted", |ledger, _| {
            std::fs::remove_dir_all(ledger.parent().unwrap()).unwrap();
        }),
        ("damaged", |ledger, _| {
            std::fs::write(ledger, [b'x'; 8192]).unwrap();
        }),
    ];
    let real_now = i64::try_from(std::time::UNIX_EPOCH.elapsed().unwrap().as_millis()).unwrap();
    for (what, change) in changes {
        let dir = tempfile::tempdir().unwrap();
        let path = BurnLedger::path(dir.path());
        let copy = dir.path().join("copy");
        let open = || {
            let host = host(dir.path());
            host.compare_phones(Some(&listed(&["phone"])), NOW);
            host.compare_nodes(&listed(&[]), NOW);
            host
        };
        drop(open());
        std::fs::copy(&path, &copy).unwrap();
        for _ in 0..2 {
            let host = open();
            assert_eq!(
                host.check_scope("project:q", real_now),
                Ok(()),
                "{what}: an ordinary start"
            );
        }
        change(&path, &copy);
        for start in ["first", "second"] {
            let host = open();
            assert!(
                host.check_scope("project:q", real_now).is_err(),
                "{what}: {start} start"
            );
            let later = real_now + LIFE_MS + 60_000;
            assert_eq!(
                host.check_scope("project:q", later),
                Ok(()),
                "{what}: {start} start"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn a_loss_that_cannot_be_written_down_is_found_at_the_next_start() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = BurnLedger::path(dir.path());
    drop(host(dir.path()));
    std::fs::remove_file(&path).unwrap();
    // The new file is made, and the marker cannot be replaced.
    let mode = |mode| std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode));
    mode(0o500).unwrap();
    let real_now = i64::try_from(std::time::UNIX_EPOCH.elapsed().unwrap().as_millis()).unwrap();
    let first = host(dir.path());
    mode(0o700).unwrap();
    assert!(first.check_scope("project:q", real_now).is_err());
    drop(first);
    let second = host(dir.path());
    second.compare_phones(Some(&listed(&[])), NOW);
    second.compare_nodes(&listed(&[]), NOW);
    assert!(second.check_scope("project:q", real_now).is_err());
}

#[test]
fn a_ledger_that_is_lost_while_the_host_runs_blocks_everything() {
    let dir = tempfile::tempdir().unwrap();
    let path = BurnLedger::path(dir.path());
    let host = host(dir.path());
    host.compare_phones(Some(&listed(&["phone"])), NOW);
    host.compare_nodes(&listed(&[]), NOW);
    burn(&host, "req_1", "phone", None);
    assert!(!blocked(&host));
    std::fs::remove_file(&path).unwrap();
    assert!(blocked(&host));
    std::fs::write(&path, "").unwrap();
    #[cfg(unix)]
    assert!(blocked(&host));
}
