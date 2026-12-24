use std::sync::{Arc, Barrier};

use super::*;

const NOW: i64 = 1_797_900_000_000;

fn id(request_id: &str) -> BurnId<'_> {
    BurnId {
        request_id,
        thread_id: "thr_1",
        target_node_id: "node_1",
        canonical_origin: Some("https://example.com"),
    }
}

const PHONE: BurnSource<'static> = BurnSource {
    device: "phone_1",
    key: "key_1",
    node: None,
};

fn burn(ledger: &BurnLedger, request_id: &str) -> Result<(), IntakeError> {
    ledger.check_and_burn(&id(request_id), "project:p", &PHONE, NOW)
}

#[test]
fn a_request_burns_once_also_after_a_restart_and_a_clock_change() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = BurnLedger::open(dir.path()).unwrap();
    assert_eq!(burn(&ledger, "req_1"), Ok(()));
    assert_eq!(burn(&ledger, "req_1"), Err(IntakeError::AlreadyUsed));
    drop(ledger);
    let ledger = BurnLedger::open(dir.path()).unwrap();
    for now_ms in [0, NOW, i64::MAX] {
        let again = ledger.check_and_burn(&id("req_1"), "project:p", &PHONE, now_ms);
        assert_eq!(again, Err(IntakeError::AlreadyUsed));
    }
    let other_origin = BurnId {
        canonical_origin: None,
        ..id("req_1")
    };
    assert_eq!(
        ledger.check_and_burn(&other_origin, "project:q", &PHONE, NOW),
        Err(IntakeError::AlreadyUsed)
    );
    assert_eq!(burn(&ledger, "req_2"), Ok(()));
}

#[test]
fn one_of_many_concurrent_callers_wins() {
    let dir = tempfile::tempdir().unwrap();
    // Two connections, as two processes would have.
    let ledgers = [0, 1].map(|_| Arc::new(BurnLedger::open(dir.path()).unwrap()));
    let barrier = Arc::new(Barrier::new(32));
    let callers: Vec<_> = (0..32)
        .map(|n| {
            let (ledger, barrier) = (ledgers[n % 2].clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                burn(&ledger, "req_1")
            })
        })
        .collect();
    let results: Vec<_> = callers.into_iter().map(|c| c.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| **r == Err(IntakeError::AlreadyUsed))
            .count(),
        31
    );
}

#[test]
fn a_ledger_that_cannot_be_written_or_read_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = BurnLedger::open(dir.path()).unwrap();
    burn(&ledger, "req_0").unwrap();
    ledger.lock().execute_batch("PRAGMA query_only=ON").unwrap();
    assert_eq!(burn(&ledger, "req_1"), Err(IntakeError::LedgerUnavailable));
    let revoked = ledger.revoke(RevokedSource::Device("phone_1"), NOW);
    assert_eq!(revoked, Err(IntakeError::LedgerUnavailable));
    ledger
        .lock()
        .execute_batch("PRAGMA query_only=OFF; DROP TABLE burned")
        .unwrap();
    assert_eq!(
        ledger.is_blocked("project:p", true, true, NOW),
        Err(IntakeError::LedgerUnavailable)
    );
    drop(ledger);

    // A damaged one is set aside, and the new one blocks what may still be stored.
    let path = BurnLedger::path(dir.path());
    std::fs::write(&path, [b'x'; 8192]).unwrap();
    let new = BurnLedger::open(dir.path()).unwrap();
    assert_eq!(
        std::fs::read(path.with_extension("damaged")).unwrap(),
        [b'x'; 8192]
    );
    assert_eq!(new.is_blocked("project:p", true, true, NOW), Ok(true));
}

#[cfg(unix)]
#[test]
fn the_file_is_owner_only_and_never_a_link() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = BurnLedger::path(dir.path());
    let ledger = BurnLedger::open(dir.path()).unwrap();
    burn(&ledger, "req_1").unwrap();
    for entry in std::fs::read_dir(path.parent().unwrap()).unwrap() {
        let mode = entry.unwrap().metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }
    drop(ledger);

    let elsewhere = dir.path().join("elsewhere");
    std::fs::rename(&path, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
    assert_eq!(
        BurnLedger::open(dir.path()).err(),
        Some(IntakeError::LedgerUnavailable)
    );
}

#[test]
fn a_revoked_value_blocks_its_scope_until_it_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = BurnLedger::open(dir.path()).unwrap();
    burn(&ledger, "req_1").unwrap();
    let other = BurnSource {
        device: "phone_2",
        key: "key_2",
        node: None,
    };
    ledger
        .check_and_burn(&id("req_2"), "project:q", &other, NOW)
        .unwrap();

    ledger.mark_discarded("req_1", "thr_1", NOW).unwrap();
    assert_eq!(
        ledger.revoke(RevokedSource::Device("phone_1"), NOW),
        Ok(1),
        "not revoked before"
    );
    assert_eq!(ledger.revoke(RevokedSource::Device("phone_1"), NOW), Ok(0));
    drop(ledger);

    let ledger = BurnLedger::open(dir.path()).unwrap();
    assert_eq!(ledger.is_blocked("project:p", true, true, NOW), Ok(true));
    assert_eq!(ledger.is_blocked("project:q", true, true, NOW), Ok(false));
    let waiting = ledger.awaiting_removal().unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].request_id, "req_1");
    ledger.mark_discarded("req_1", "thr_1", NOW).unwrap();
    assert_eq!(ledger.is_blocked("project:p", true, true, NOW), Ok(false));
    assert_eq!(burn(&ledger, "req_1"), Err(IntakeError::AlreadyUsed));
}

#[test]
fn a_revoked_node_blocks_what_it_passed_on() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = BurnLedger::open(dir.path()).unwrap();
    let through_hub = BurnSource {
        node: Some("hub_1"),
        ..PHONE
    };
    ledger
        .check_and_burn(&id("req_1"), "project:p", &through_hub, NOW)
        .unwrap();
    assert_eq!(ledger.revoke(RevokedSource::Device("phone_1"), NOW), Ok(0));
    assert_eq!(ledger.revoke(RevokedSource::Node("hub_1"), NOW), Ok(1));
    assert_eq!(ledger.is_blocked("project:p", true, true, NOW), Ok(true));
}

#[cfg(unix)]
#[test]
fn a_data_folder_may_be_reached_through_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let (real, link) = (dir.path().join("real"), dir.path().join("link"));
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    burn(&BurnLedger::open(&link).unwrap(), "req_1").unwrap();
    let same = BurnLedger::open(&real).unwrap();
    assert_eq!(burn(&same, "req_1"), Err(IntakeError::AlreadyUsed));
}

#[test]
fn a_shared_folder_gets_a_rollback_journal() {
    let dir = tempfile::tempdir().unwrap();
    goat2_host_kit::sqlite_journal::testing::share(dir.path());
    let ledger = BurnLedger::open(dir.path()).unwrap();
    let found = goat2_host_kit::sqlite_journal::testing::on_disk(&BurnLedger::path(dir.path()));
    assert_eq!(found, Ok(("delete".to_owned(), false)));
    drop(ledger);
}
