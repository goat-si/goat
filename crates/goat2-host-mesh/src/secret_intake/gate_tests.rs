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

fn real_now() -> i64 {
    i64::try_from(std::time::UNIX_EPOCH.elapsed().unwrap().as_millis()).unwrap()
}

/// An answer of a listed phone, taken now.
fn burn_now(host: &SecretIntake) {
    let id = BurnId {
        request_id: "req_now",
        thread_id: "thr_1",
        target_node_id: "me",
        canonical_origin: None,
    };
    let source = BurnSource {
        device: "phone",
        key: "key",
        node: None,
    };
    let ledger = host.ledger().unwrap();
    ledger
        .check_and_burn(&id, SCOPE, &source, real_now())
        .unwrap();
}

/// A start with the phone still listed.
fn start(dir: &std::path::Path) -> SecretIntake {
    let host = host(dir);
    host.compare_phones(Some(&listed(&["phone"])), NOW);
    host.compare_nodes(&listed(&[]), NOW);
    host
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

/// What can happen to a ledger while the host is stopped. The second path is a copy from before the last answer.
#[cfg(unix)]
type Change = fn(&std::path::Path, &std::path::Path);
#[cfg(unix)]
const LOSSES: [(&str, Change); 8] = [
    ("deleted", |ledger, _| std::fs::remove_file(ledger).unwrap()),
    ("empty", |ledger, _| {
        std::fs::remove_file(ledger).unwrap();
        std::fs::write(ledger, "").unwrap();
    }),
    ("older copy", |ledger, copy| {
        std::fs::remove_file(ledger).unwrap();
        std::fs::copy(copy, ledger).unwrap();
    }),
    ("older copy written over the same file", |ledger, copy| {
        std::fs::copy(copy, ledger).unwrap();
    }),
    ("folder deleted", |ledger, _| {
        std::fs::remove_dir_all(ledger.parent().unwrap()).unwrap();
    }),
    ("damaged", |ledger, _| {
        std::fs::write(ledger, [b'x'; 8192]).unwrap();
    }),
    ("a damaged page", |ledger, _| {
        use std::os::unix::fs::FileExt as _;
        let conn = rusqlite::Connection::open(ledger).unwrap();
        let number = |sql| conn.query_row(sql, [], |row| row.get::<_, u32>(0)).unwrap();
        let page = number("SELECT rootpage FROM sqlite_master WHERE name = 'burned_scope'");
        let size = number("PRAGMA page_size");
        drop(conn);
        let file = std::fs::OpenOptions::new().write(true).open(ledger);
        let junk = vec![0xff; usize::try_from(size).unwrap()];
        file.unwrap()
            .write_all_at(&junk, u64::from((page - 1) * size))
            .unwrap();
    }),
    ("unreadable marker", |ledger, _| {
        let data_dir = ledger.parent().unwrap().parent().unwrap();
        std::fs::write(data_dir.join("secret-burn.current"), [0xff, 0xfe]).unwrap();
    }),
];

#[cfg(unix)]
#[test]
fn a_ledger_that_is_lost_replaced_or_older_is_noticed_at_every_start() {
    for (what, change) in LOSSES {
        let dir = tempfile::tempdir().unwrap();
        let path = BurnLedger::path(dir.path());
        let copy = dir.path().join("copy");
        drop(start(dir.path()));
        std::fs::copy(&path, &copy).unwrap();
        burn_now(&start(dir.path()));
        for _ in 0..2 {
            let ordinary = start(dir.path()).check_scope("project:q", real_now());
            assert_eq!(ordinary, Ok(()), "{what}: an ordinary start");
        }
        change(&path, &copy);
        for nth in ["first", "second"] {
            let host = start(dir.path());
            assert!(
                host.check_scope("project:q", real_now()).is_err(),
                "{what}: {nth} start"
            );
            let later = real_now() + LIFE_MS + 60_000;
            assert_eq!(
                host.check_scope("project:q", later),
                Ok(()),
                "{what}: {nth} start"
            );
        }
    }
}

/// Nobody who never got a sealed answer is kept from using secrets.
#[cfg(unix)]
#[test]
fn without_a_sealed_answer_a_lost_ledger_blocks_nothing() {
    for (what, change) in LOSSES {
        if what == "unreadable marker" {
            continue; // It cannot say that there was none.
        }
        let dir = tempfile::tempdir().unwrap();
        let path = BurnLedger::path(dir.path());
        let copy = dir.path().join("copy");
        drop(start(dir.path()));
        std::fs::copy(&path, &copy).unwrap();
        drop(start(dir.path()));
        change(&path, &copy);
        for nth in ["first", "second"] {
            // Also before any list was compared, and without a Pen.
            let usable = host(dir.path()).check_scope(SCOPE, real_now());
            assert_eq!(usable, Ok(()), "{what}: {nth} start");
        }
    }

    // The first start ended before it wrote the marker.
    let dir = tempfile::tempdir().unwrap();
    drop(host(dir.path()));
    std::fs::remove_file(dir.path().join("secret-burn.current")).unwrap();
    assert_eq!(host(dir.path()).check_scope(SCOPE, real_now()), Ok(()));

    // The ledger does not open at all.
    let dir = tempfile::tempdir().unwrap();
    drop(host(dir.path()));
    std::fs::remove_file(BurnLedger::path(dir.path())).unwrap();
    std::fs::create_dir(BurnLedger::path(dir.path())).unwrap();
    let unopened = host(dir.path());
    assert!(unopened.ledger().is_err());
    assert_eq!(unopened.check_scope(SCOPE, real_now()), Ok(()));

    // It disappears while the host runs.
    let dir = tempfile::tempdir().unwrap();
    let running = host(dir.path());
    std::fs::remove_dir_all(BurnLedger::path(dir.path()).parent().unwrap()).unwrap();
    assert_eq!(running.check_scope(SCOPE, real_now()), Ok(()));
}

#[test]
fn a_ledger_that_never_opens_again_blocks_until_the_last_answer_expired() {
    let dir = tempfile::tempdir().unwrap();
    burn_now(&start(dir.path()));
    let answered = real_now();
    let path = BurnLedger::path(dir.path());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    for _ in 0..2 {
        let unopened = start(dir.path());
        assert!(unopened.ledger().is_err());
        assert!(unopened.check_scope(SCOPE, answered + DAY_MS).is_err());
        assert_eq!(unopened.check_scope(SCOPE, answered + LIFE_MS), Ok(()));
    }
}

#[test]
fn a_copied_data_folder_goes_on_as_before() {
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    burn_now(&start(from.path()));
    let ledger = BurnLedger::path(to.path());
    std::fs::create_dir_all(ledger.parent().unwrap()).unwrap();
    std::fs::copy(BurnLedger::path(from.path()), &ledger).unwrap();
    let marker = "secret-burn.current";
    std::fs::copy(from.path().join(marker), to.path().join(marker)).unwrap();

    let moved = start(to.path());
    assert_eq!(moved.check_scope(SCOPE, real_now()), Ok(()));
    let used = moved.ledger().unwrap().is_burned("req_now", "thr_1", "me");
    assert_eq!(used, Ok(true), "a used request stays used");
}

#[test]
fn a_loss_counts_from_the_last_answer_and_not_from_the_clock_at_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let first = start(dir.path());
    let id = BurnId {
        request_id: "req_1",
        thread_id: "thr_1",
        target_node_id: "me",
        canonical_origin: None,
    };
    let source = BurnSource {
        device: "phone",
        key: "key",
        node: None,
    };
    // The clock of the next start is ten days behind the one of the answer.
    let answered = real_now() + 10 * DAY_MS;
    let ledger = first.ledger().unwrap();
    ledger
        .check_and_burn(&id, SCOPE, &source, answered)
        .unwrap();
    drop(first);
    std::fs::remove_file(BurnLedger::path(dir.path())).unwrap();
    let host = start(dir.path());
    assert!(host.check_scope(SCOPE, answered + DAY_MS).is_err());
    assert_eq!(host.check_scope(SCOPE, answered + LIFE_MS), Ok(()));
}

#[cfg(unix)]
#[test]
fn a_loss_that_cannot_be_written_down_is_found_at_the_next_start() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let path = BurnLedger::path(dir.path());
    burn_now(&start(dir.path()));
    std::fs::remove_file(&path).unwrap();
    // The new file is made, and the marker cannot be replaced.
    let mode = |mode| std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode));
    mode(0o500).unwrap();
    let real_now = real_now();
    let first = host(dir.path());
    mode(0o700).unwrap();
    assert!(first.check_scope("project:q", real_now).is_err());
    drop(first);
    let second = host(dir.path());
    second.compare_phones(Some(&listed(&[])), NOW);
    second.compare_nodes(&listed(&[]), NOW);
    assert!(second.check_scope("project:q", real_now).is_err());
}

#[cfg(unix)]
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
    assert!(blocked(&host));
}

/// Windows does not delete or move a file SQLite holds open, so the ledger cannot be lost that way while the host runs.
#[cfg(windows)]
#[test]
fn a_ledger_in_use_cannot_be_deleted_or_moved_away() {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let dir = tempfile::tempdir().unwrap();
    let path = BurnLedger::path(dir.path());
    let host = host(dir.path());
    host.compare_phones(Some(&listed(&["phone"])), NOW);
    host.compare_nodes(&listed(&[]), NOW);
    burn(&host, "req_1", "phone", None);
    for refused in [
        std::fs::remove_file(&path),
        std::fs::rename(&path, path.with_extension("moved")),
    ] {
        assert_eq!(
            refused.unwrap_err().raw_os_error(),
            Some(ERROR_SHARING_VIOLATION)
        );
    }
    // The record goes on: this phone's values are known, and its removal still blocks them.
    assert!(!blocked(&host));
    host.compare_phones(Some(&listed(&[])), NOW);
    assert!(blocked(&host));
}

/// Lets the paused clock run on.
async fn pass(ms: u64) {
    // discipline-allow: test-fixed-sleep start_paused virtual clock, no real child or wall time
    tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
}

/// No phone list and no snapshot arrives after the failed attempt. Only time passes.
#[tokio::test(start_paused = true)]
async fn a_failed_removal_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let intake = Arc::new(host(dir.path()));
    let attempts = Arc::new(AtomicUsize::new(0));
    let calls = attempts.clone();
    intake.set_remove_answer(Box::new(move |_| calls.fetch_add(1, Ordering::SeqCst) >= 3));
    let worker = tokio::spawn(retry_removals(Arc::downgrade(&intake), || NOW));
    burn(&intake, "req_1", "phone", None);
    intake.compare_nodes(&listed(&[]), NOW);
    let started = tokio::time::Instant::now();
    intake.compare_phones(Some(&listed(&[])), NOW);
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        1,
        "the first try is at once"
    );
    assert!(blocked(&intake));
    while blocked(&intake) {
        assert!(started.elapsed().as_secs() < 600, "it was not tried again");
        pass(500).await;
    }
    assert_eq!(attempts.load(Ordering::SeqCst), 4);
    assert!(
        started.elapsed().as_secs() >= 36,
        "after 1, 5 and 30 seconds"
    );
    pass(3_600_000).await;
    assert_eq!(attempts.load(Ordering::SeqCst), 4, "nothing is left to try");
    drop(intake);
    worker.await.unwrap();
}

/// The ledger could not take the revoke itself. No list and no snapshot arrives after that. Only time passes.
#[tokio::test(start_paused = true)]
async fn a_revoke_that_could_not_be_written_down_is_tried_again() {
    for of_node in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let intake = Arc::new(host(dir.path()));
        intake.set_remove_answer(Box::new(|_| true));
        let worker = tokio::spawn(retry_removals(Arc::downgrade(&intake), || NOW));
        burn(&intake, "req_1", "phone", of_node.then_some("node"));
        intake.compare_phones(Some(&listed(&[])), NOW);
        intake.compare_nodes(&listed(&["node"]), NOW);
        burn(&intake, "req_2", "other", of_node.then_some("node"));
        let pragma = |sql| intake.ledger().unwrap().lock().execute_batch(sql).unwrap();
        pragma("PRAGMA query_only=ON");
        if of_node {
            intake.compare_nodes(&listed(&[]), NOW);
        } else {
            intake.compare_phones(Some(&listed(&[])), NOW);
        }
        assert!(blocked(&intake));
        pass(120_000).await;
        assert!(blocked(&intake));
        pragma("PRAGMA query_only=OFF");
        for _ in 0..700 {
            pass(500).await;
        }
        assert!(!blocked(&intake), "of_node {of_node}");
        drop(intake);
        worker.await.unwrap();
    }
}

/// The session with Pen ended after a failed comparison. Its old list says nothing any more.
#[tokio::test(start_paused = true)]
async fn an_outdated_machine_list_is_not_compared_again() {
    let dir = tempfile::tempdir().unwrap();
    let intake = Arc::new(host(dir.path()));
    intake.set_remove_answer(Box::new(|_| true));
    let worker = tokio::spawn(retry_removals(Arc::downgrade(&intake), || NOW));
    burn(&intake, "req_1", "phone", Some("node"));
    intake.compare_phones(Some(&listed(&[])), NOW);
    let pragma = |sql| intake.ledger().unwrap().lock().execute_batch(sql).unwrap();
    pragma("PRAGMA query_only=ON");
    intake.compare_nodes(&listed(&[]), NOW);
    intake.forget_nodes();
    pragma("PRAGMA query_only=OFF");
    pass(900_000).await;
    assert!(blocked(&intake));
    drop(intake);
    worker.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn the_retry_ends_with_the_intake_also_while_something_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let intake = Arc::new(host(dir.path()));
    intake.set_remove_answer(Box::new(|_| false));
    let worker = tokio::spawn(retry_removals(Arc::downgrade(&intake), || NOW));
    burn(&intake, "req_1", "phone", None);
    intake.compare_phones(Some(&listed(&[])), NOW);
    pass(20_000).await;
    assert!(blocked(&intake));
    drop(intake);
    worker.await.unwrap();
}

fn record(
    host: &SecretIntake,
    request: &str,
    sender: &plain::PlainSender,
) -> Result<(), IntakeError> {
    host.record_plain((&"thr_1".into(), &request.into()), SCOPE, sender, NOW)
}

/// The removal was compared while the plain answer was on its way, and nothing would compare it again.
#[test]
fn a_plain_answer_that_comes_after_the_removal_of_its_sender_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let host = start(dir.path());
    let phone = plain::PlainSender::Phone("phone".into());
    let hub = plain::PlainSender::Node("hub".into());
    assert_eq!(record(&host, "req_1", &phone), Ok(()));
    let refused = Err(IntakeError::UnknownDevice);
    assert_eq!(record(&host, "req_2", &hub), refused);
    host.compare_phones(Some(&listed(&[])), NOW);
    assert_eq!(record(&host, "req_3", &phone), refused);
    assert!(blocked(&host), "the first answer is still there");
}

/// A plain answer uses no envelope up, and a second try does not free a value that waits for its removal.
#[test]
fn the_record_of_a_plain_answer_keeps_its_removal() {
    let dir = tempfile::tempdir().unwrap();
    let host = start(dir.path());
    let phone = plain::PlainSender::Phone("phone".into());
    record(&host, "req_1", &phone).unwrap();
    assert_eq!(
        host.ledger().unwrap().is_burned("req_1", "thr_1", "me"),
        Ok(false)
    );
    assert!(!blocked(&host));

    host.compare_phones(Some(&listed(&[])), NOW);
    let ledger = host.ledger().unwrap();
    let record_again = |ledger: &BurnLedger| {
        ledger.record_plain((&"thr_1".into(), &"req_1".into()), SCOPE, &phone, NOW)
    };
    record_again(ledger).unwrap();
    assert_eq!(ledger.awaiting_removal().unwrap().len(), 1);
    ledger.mark_discarded("req_1", "thr_1", NOW).unwrap();
    record_again(ledger).unwrap();
    assert!(ledger.awaiting_removal().unwrap().is_empty());
}
