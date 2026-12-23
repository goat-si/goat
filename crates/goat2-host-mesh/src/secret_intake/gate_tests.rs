use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::tests::{Keys, NOW};
use super::*;

const SCOPE: &str = "project:p";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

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
    first.compare_nodes(["someone else"], NOW);
    assert!(!blocked(&first));
    drop(first);

    let second = host(dir.path());
    second.compare_nodes([], NOW);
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
    assert_eq!(host(dir.path()).check_scope(SCOPE, NOW + DAY_MS), Ok(()));
}

#[test]
fn a_revoked_value_is_blocked_until_it_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let first = host(dir.path());
    burn(&first, "req_1", "phone", None);
    burn(&first, "req_2", "phone", Some("hub"));
    first.compare_nodes([], NOW);
    first.compare_phones(Some(&listed(&[])), NOW);
    assert!(blocked(&first));
    assert_eq!(first.check_scope("project:q", NOW), Ok(()));
    assert!(
        first.check_scope(SCOPE, NOW + 10 * DAY_MS).is_err(),
        "time does not unblock it"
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
    second.compare_nodes([], NOW);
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
    host.compare_nodes([], NOW);
    burn(&host, "req_1", "phone", Some("hub"));
    assert!(!blocked(&host));
    host.compare_nodes(["hub"], NOW);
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

#[test]
fn a_ledger_that_is_lost_blocks_everything_for_the_life_of_a_value() {
    let dir = tempfile::tempdir().unwrap();
    let path = BurnLedger::path(dir.path());
    let first = host(dir.path());
    let both = |host: &SecretIntake| {
        host.compare_phones(Some(&listed(&["phone"])), NOW);
        host.compare_nodes([], NOW);
    };
    both(&first);
    burn(&first, "req_1", "phone", None);
    assert!(!blocked(&first));

    // Deleted while the host runs, and then replaced by another file.
    std::fs::remove_file(&path).unwrap();
    assert!(blocked(&first));
    std::fs::write(&path, "").unwrap();
    #[cfg(unix)]
    assert!(blocked(&first));
    drop(first);
    std::fs::remove_file(&path).unwrap();

    let second = host(dir.path());
    both(&second);
    let real_now = i64::try_from(std::time::UNIX_EPOCH.elapsed().unwrap().as_millis()).unwrap();
    assert!(second.check_scope("project:q", real_now).is_err());
    assert_eq!(
        second.check_scope("project:q", real_now + DAY_MS + 60_000),
        Ok(())
    );
    drop(second);

    for file in ["secret-burn.sqlite-wal", "secret-burn.sqlite-shm"] {
        let _ = std::fs::remove_file(path.with_file_name(file));
    }
    std::fs::write(&path, [b'x'; 8192]).unwrap();
    let third = host(dir.path());
    both(&third);
    assert!(blocked(&third), "unreadable");
}
