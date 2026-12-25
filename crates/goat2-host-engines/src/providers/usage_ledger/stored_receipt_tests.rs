use super::super::{TokenCounts, UsageLedger, UsageProvider};
use super::*;

fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .unwrap()
        .with_timezone(&Utc)
}

fn event(model: &str, session: &str, when: &str, input: u64) -> UsageEvent {
    UsageEvent {
        provider: UsageProvider::Claude,
        model: model.into(),
        session_id: session.into(),
        dedup_key: Some(format!("{session}-{input}")),
        timestamp: Some(at(when)),
        tokens: TokenCounts {
            input_tokens: input,
            output_tokens: 5,
            ..Default::default()
        },
        reported_cost_usd: Some(0.25),
        accepted: true,
        credential_header_id: None,
    }
}

/// A ledger written by the host's own code, closed again.
fn ledger(events: &[UsageEvent]) -> tempfile::TempDir {
    let data = tempfile::tempdir().unwrap();
    let home = data.path().join("no-provider-logs");
    let config = UsageLedgerConfig::new(home, Some(data.path().to_owned()));
    let mut ledger = UsageLedger::open(config);
    assert!(ledger.uses_database());
    for event in events {
        ledger.record_event(event.clone());
    }
    data
}

const NOW: &str = "2026-12-24T12:00:00Z";

fn read(data: &Path, window: UsageWindow) -> Result<StoredUsage, StoredUsageError> {
    read_in(data, window, at(NOW), &Utc)
}

fn events() -> [UsageEvent; 3] {
    [
        event("claude-opus-4-6", "s1", "2026-12-24T01:00:00Z", 100),
        event("claude-opus-4-6", "s2", "2026-12-20T01:00:00Z", 30),
        event("claude-sonnet-4-6", "s3", "2026-06-01T01:00:00Z", 7),
    ]
}

#[test]
fn counts_the_window_and_nothing_else() {
    let data = ledger(&events());
    let count = |window| read(data.path(), window).unwrap().bucket.totals;
    assert_eq!(count(UsageWindow::Today).input_tokens, 100);
    assert_eq!(count(UsageWindow::Week7d).input_tokens, 130);
    let all = count(UsageWindow::All);
    assert_eq!((all.event_count, all.input_tokens), (3, 137));
    let today = read(data.path(), UsageWindow::Today).unwrap();
    assert_eq!(today.from, Some(at("2026-12-24T00:00:00Z")));
    assert_eq!(read(data.path(), UsageWindow::All).unwrap().from, None);
}

#[test]
fn the_events_digest_depends_on_the_events_and_not_on_their_order() {
    let [a, b, c] = events();
    let digest = |events: &[UsageEvent]| {
        read(ledger(events).path(), UsageWindow::All)
            .unwrap()
            .events_sha256
    };
    let first = digest(&[a.clone(), b.clone(), c.clone()]);
    assert_eq!(first, digest(&[c.clone(), a.clone(), b.clone()]));
    let mut changed = c;
    changed.tokens.output_tokens += 1;
    assert_ne!(first, digest(&[a.clone(), b.clone(), changed]));
    // The two cache write lifetimes have different prices.
    let mut write = b;
    write.tokens.cache_write_tokens = 10;
    write.tokens.cache_write_5m_tokens = Some(10);
    let mut longer = write.clone();
    longer.tokens.cache_write_5m_tokens = None;
    longer.tokens.cache_write_1h_tokens = Some(10);
    assert_ne!(digest(&[a.clone(), write]), digest(&[a, longer]));
}

#[test]
fn reading_leaves_the_stored_ledger_as_it_was() {
    let data = ledger(&events());
    let path = data.path().join("usage-ledger-cursor.sqlite3");
    let before = std::fs::read(&path).unwrap();
    read(data.path(), UsageWindow::All).unwrap();
    assert!(before == std::fs::read(&path).unwrap());
    // Also while the host has it open.
    let config = UsageLedgerConfig::new(data.path().join("none"), Some(data.path().to_owned()));
    let open = UsageLedger::open(config);
    assert_eq!(
        read(data.path(), UsageWindow::All)
            .unwrap()
            .bucket
            .totals
            .event_count,
        3
    );
    drop(open);
}

#[test]
fn a_ledger_from_before_the_account_column_reads_the_same() {
    let data = ledger(&events());
    let now = read(data.path(), UsageWindow::All).unwrap();
    let path = data.path().join("usage-ledger-cursor.sqlite3");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("ALTER TABLE events DROP COLUMN credential_header_id")
        .unwrap();
    drop(conn);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(read(data.path(), UsageWindow::All).unwrap(), now);
    assert!(before == std::fs::read(&path).unwrap());
}

#[test]
fn a_missing_foreign_or_damaged_ledger_is_named() {
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(
        read(empty.path(), UsageWindow::All),
        Err(StoredUsageError::Missing)
    );
    assert_eq!(
        read(&empty.path().join("none"), UsageWindow::All),
        Err(StoredUsageError::Missing)
    );
    assert_eq!(
        std::fs::read_dir(empty.path()).unwrap().count(),
        0,
        "nothing is created"
    );
    let path = empty.path().join("usage-ledger-cursor.sqlite3");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA user_version = 99").unwrap();
    drop(conn);
    assert_eq!(
        read(empty.path(), UsageWindow::All),
        Err(StoredUsageError::OtherVersion)
    );
    std::fs::write(
        &path,
        b"not a database, but long enough to look like a file",
    )
    .unwrap();
    assert_eq!(
        read(empty.path(), UsageWindow::All),
        Err(StoredUsageError::Unreadable)
    );
}

#[test]
#[cfg(unix)]
fn a_linked_ledger_is_not_followed() {
    let real = ledger(&events());
    let data = tempfile::tempdir().unwrap();
    let name = "usage-ledger-cursor.sqlite3";
    std::os::unix::fs::symlink(real.path().join(name), data.path().join(name)).unwrap();
    assert_eq!(
        read(data.path(), UsageWindow::All),
        Err(StoredUsageError::Unreadable)
    );
}
