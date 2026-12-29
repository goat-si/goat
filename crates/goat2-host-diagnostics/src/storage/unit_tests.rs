use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{SecondsFormat, TimeZone, Utc};

use super::scan::is_trash_name;
use super::tickets::{CONSENT_TICKETS_SCHEMA_VERSION, PersistedTicketStore};
use super::*;

#[cfg(unix)]
fn make_removable_data_dir(dir: &Path) {
    fs::create_dir_all(dir.join("logs")).unwrap();
    fs::write(dir.join("logs/host.jsonl"), "{\"ok\":true}\n").unwrap();
    fs::write(dir.join("logs/host.jsonl.1"), "rotated-data\n").unwrap();
}

// Rotated logs are removable on Unix only (FileIdentity::read).
#[cfg(unix)]
#[test]
fn pending_tickets_stay_bounded_within_ttl_by_evicting_oldest() {
    let dir = tempfile::tempdir().unwrap();
    make_removable_data_dir(dir.path());

    let base_time = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
    let clock = Arc::new(Mutex::new(base_time));
    let clock_ref = clock.clone();
    let guard = StorageConsentGuard::with_ttl_and_clock(
        dir.path().to_path_buf(),
        "env-bound".to_owned(),
        Duration::from_secs(DEFAULT_TICKET_TTL_SECS),
        Arc::new(move || *clock_ref.lock().unwrap()),
    );

    let report = guard.scan();
    let rotated = report
        .items
        .iter()
        .find(|i| i.id == "rotated_logs:logs/host.jsonl.1")
        .unwrap()
        .clone();
    let sel = vec![StorageCleanSelection {
        id: rotated.id.clone(),
        token: rotated.token.clone(),
    }];

    let cap = MAX_PENDING_TICKETS;
    let total_issued = cap + 5;
    let mut issued_ids = Vec::with_capacity(total_issued);
    for i in 0..total_issued {
        *clock.lock().unwrap() = base_time + chrono::Duration::seconds(i as i64);
        match guard.request_or_execute(false, Some(sel.clone()), None, "agent", None) {
            StorageCompactionOutcome::NeedsConsent { ticket } => {
                issued_ids.push(ticket.approval_id);
            }
            other => panic!("expected NeedsConsent on issue {i}, got {other:?}"),
        }
    }

    let in_mem_count = guard.inner.tickets.lock().unwrap().len();
    assert!(
        in_mem_count <= cap,
        "pending tickets in memory must stay <= {cap}, got {in_mem_count}"
    );

    let raw = fs::read(guard.tickets_path()).unwrap();
    let persisted: PersistedTicketStore = serde_json::from_slice(&raw).unwrap();
    assert!(
        persisted.tickets.len() <= cap,
        "persisted pending tickets must stay <= {cap}, got {}",
        persisted.tickets.len()
    );

    // Oldest 5 tickets must have been evicted; newest `cap` tickets must still exist.
    for evicted_id in &issued_ids[..5] {
        assert!(
            guard.get_ticket(evicted_id).is_none(),
            "oldest ticket {evicted_id} should have been evicted"
        );
    }
    for retained_id in &issued_ids[5..] {
        assert!(
            guard.get_ticket(retained_id).is_some(),
            "recent ticket {retained_id} should still be retained"
        );
    }

    // An approved pending ticket must survive an unapproved ticket burst within TTL.
    let approved_id = issued_ids[5].clone();
    guard.approve_ticket(&approved_id).unwrap();
    for i in 0..10 {
        *clock.lock().unwrap() = base_time + chrono::Duration::seconds((total_issued + i) as i64);
        assert!(matches!(
            guard.request_or_execute(false, Some(sel.clone()), None, "agent", None),
            StorageCompactionOutcome::NeedsConsent { .. }
        ));
    }
    assert!(
        guard.get_ticket(&approved_id).is_some(),
        "approved pending ticket should be retained over older unapproved tickets"
    );
    assert!(guard.inner.tickets.lock().unwrap().len() <= cap);
}

#[cfg(unix)]
#[test]
fn load_persisted_tickets_rejects_symlink_ticket_file() {
    use std::os::unix::fs::symlink;

    let outer = tempfile::tempdir().unwrap();
    let data_dir = outer.path().join("data");
    fs::create_dir_all(&data_dir).unwrap();

    let outside_file = outer.path().join("outside-tickets.json");
    let now = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
    let payload = PersistedTicketStore {
        version: CONSENT_TICKETS_SCHEMA_VERSION,
        tickets: vec![StorageConsentTicket {
            approval_id: "stg_symlink_target".to_owned(),
            binding_digest: "0".repeat(64),
            environment_id: "env-sym".to_owned(),
            items: Vec::new(),
            total_bytes: 0,
            summary: "symlink test".to_owned(),
            created_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
            expires_at: (now + chrono::Duration::hours(1))
                .to_rfc3339_opts(SecondsFormat::Millis, true),
            approved: true,
            consumed: false,
            revoked: false,
        }],
    };
    fs::write(&outside_file, serde_json::to_vec(&payload).unwrap()).unwrap();
    symlink(&outside_file, data_dir.join(CONSENT_TICKETS_FILENAME)).unwrap();

    let guard = StorageConsentGuard::new(data_dir, "env-sym".to_owned());
    assert!(
        guard.get_ticket("stg_symlink_target").is_none(),
        "symlinked consent ticket file must be rejected"
    );
}

#[test]
fn load_persisted_tickets_rejects_oversized_file_above_2mib() {
    let dir = tempfile::tempdir().unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 1, 12, 0, 0).unwrap();
    let padding = "x".repeat(2 * 1024 * 1024 + 4096);
    let payload = PersistedTicketStore {
        version: CONSENT_TICKETS_SCHEMA_VERSION,
        tickets: vec![StorageConsentTicket {
            approval_id: "stg_oversized".to_owned(),
            binding_digest: "0".repeat(64),
            environment_id: "env-big".to_owned(),
            items: Vec::new(),
            total_bytes: 0,
            summary: padding,
            created_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
            expires_at: (now + chrono::Duration::hours(1))
                .to_rfc3339_opts(SecondsFormat::Millis, true),
            approved: true,
            consumed: false,
            revoked: false,
        }],
    };
    let encoded = serde_json::to_vec(&payload).unwrap();
    assert!(encoded.len() > 2 * 1024 * 1024);
    fs::write(dir.path().join(CONSENT_TICKETS_FILENAME), encoded).unwrap();

    let guard = StorageConsentGuard::new(dir.path().to_path_buf(), "env-big".to_owned());
    assert!(
        guard.get_ticket("stg_oversized").is_none(),
        "ticket file exceeding 2 MiB must be refused/ignored"
    );
}

/// The trash holds the cleanup's own dot names beside what a person may empty.
#[test]
fn a_trash_name_is_one_visible_plain_name() {
    for name in ["demo", "demo-1a2b", "with space", "a.b", "작업"] {
        assert!(is_trash_name(name), "{name:?}");
    }
    for name in [
        "",
        ".",
        "..",
        ".goat-reclaim-1",
        ".hidden",
        "a/b",
        "a/",
        "a/.",
        "/a",
        "./a",
        "a//b",
        "a\\b",
        "\\",
        "a\0b",
        "\0",
    ] {
        assert!(!is_trash_name(name), "{name:?}");
    }
}
