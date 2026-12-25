use std::path::PathBuf;

use serde_json::json;

use super::super::UsageLedger;
use super::super::provider_scanners::parse_opencode_message_value;
use super::super::types::{UsageLedgerConfig, UsageProvider};
use super::*;

const NOTHING: TokenCounts = TokenCounts {
    input_tokens: 0,
    cache_read_tokens: 0,
    cache_write_tokens: 0,
    cache_write_5m_tokens: None,
    cache_write_1h_tokens: None,
    output_tokens: 0,
    reasoning_tokens: 0,
};

fn tokens(input: u64, output: u64) -> TokenCounts {
    TokenCounts {
        input_tokens: input,
        output_tokens: output,
        ..NOTHING
    }
}

fn event(key: &str, accepted: bool, tokens: TokenCounts) -> UsageEvent {
    UsageEvent {
        provider: UsageProvider::Claude,
        model: "claude-sonnet-4-5".into(),
        session_id: "s".into(),
        dedup_key: Some(key.into()),
        timestamp: None,
        tokens,
        reported_cost_usd: None,
        accepted,
        credential_header_id: None,
    }
}

#[test]
fn only_an_attempt_that_cost_nothing_is_refused() {
    let error = |status| Some(LoggedError { status });
    for (logged, counts, cost, refused) in [
        (error(None), NOTHING, None, true),
        (error(Some(429)), tokens(900, 0), None, true),
        (error(Some(429)), tokens(900, 0), Some(0.0), true),
        (error(None), tokens(50_000, 0), None, false),
        (error(Some(500)), tokens(50_000, 0), None, false),
        (error(Some(429)), tokens(900, 1), None, false),
        (error(Some(429)), NOTHING, Some(0.2), false),
        (None, NOTHING, None, false),
    ] {
        assert_eq!(
            is_refused(logged, &counts, cost),
            refused,
            "{logged:?} {counts:?} {cost:?}"
        );
    }
}

#[test]
fn an_accepted_copy_wins_in_either_order() {
    for accepted_first in [true, false] {
        let mut cursor = FileCursor::default();
        for accepted in [accepted_first, !accepted_first] {
            cursor.upsert_event(event("k", accepted, tokens(10, u64::from(accepted))));
        }
        assert_eq!(cursor.events.len(), 1);
        assert_eq!(cursor.events[0].tokens, tokens(10, 1));
        assert!(cursor.refused.is_empty());
    }
    // The same rule where two copies meet in a merge.
    let mut merged = event("k", false, tokens(900, 0));
    merged.merge_duplicate(&event("k", true, tokens(10, 1)));
    assert_eq!(merged, event("k", true, tokens(10, 1)));
    merged.merge_duplicate(&event("k", false, tokens(900, 0)));
    assert_eq!(merged, event("k", true, tokens(10, 1)));
}

#[test]
fn the_refused_list_is_bounded_and_stored_apart_from_the_events() {
    let mut cursor = FileCursor::default();
    for n in 0..MAX_REFUSED_PER_FILE + 5 {
        cursor.upsert_event(event(&n.to_string(), false, NOTHING));
    }
    assert!(cursor.events.is_empty());
    assert_eq!(cursor.refused.len(), MAX_REFUSED_PER_FILE);
    assert_eq!(cursor.refused[0].dedup_key.as_deref(), Some("5"));
    let value = serde_json::to_value(&cursor).unwrap();
    assert_eq!(value["refused"][0]["accepted"], json!(false));
    assert_eq!(value["events"], json!([]));
    // Rows without the new fields (every row of an older host) are accepted ones.
    let mut old = serde_json::to_value(event("k", true, tokens(1, 1))).unwrap();
    assert!(old.get("accepted").is_none() && old.get("credentialHeaderId").is_none());
    old["later"] = json!(1);
    assert!(serde_json::from_value::<UsageEvent>(old).unwrap().accepted);
}

#[test]
fn the_pin_names_an_account_and_shows_neither_id_nor_secret() {
    let pin = credential_header_id("fx", "fx-work").unwrap();
    assert_eq!(pin.len(), 16);
    assert_eq!(credential_header_id("fx", "fx-work"), Some(pin.clone()));
    assert_ne!(credential_header_id("fx", "fx-home"), Some(pin.clone()));
    assert_ne!(credential_header_id("fxf", "x-work"), Some(pin));
    assert_eq!(credential_header_id("fx", " "), None);
}

fn claude_line(id: &str, extra: serde_json::Value, input: u64, output: u64) -> String {
    let mut line = json!({
        "type": "assistant", "sessionId": "s1", "requestId": format!("r-{id}"),
        "timestamp": "2026-12-24T10:00:00Z",
        "message": {"id": id, "model": "claude-sonnet-4-5", "usage": {"input_tokens": input, "output_tokens": output}},
    });
    for (key, value) in extra.as_object().unwrap() {
        line[key] = value.clone();
    }
    line.to_string()
}

fn ledger(root: &std::path::Path) -> UsageLedger {
    UsageLedger::open(UsageLedgerConfig::new(
        root.join("home"),
        Some(root.join("data")),
    ))
}

fn all_refused(ledger: &UsageLedger) -> Vec<UsageEvent> {
    ledger
        .cursor_store()
        .files
        .values()
        .flat_map(|cursor| cursor.refused.clone())
        .collect()
}

#[test]
fn a_refused_attempt_is_kept_and_counts_in_no_total_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let project: PathBuf = dir.path().join("home/.claude/projects/p");
    std::fs::create_dir_all(&project).unwrap();
    let log = project.join("s1.jsonl");
    let error = json!({"isApiErrorMessage": true, "apiErrorStatus": 429});
    let lines = [
        claude_line("ok", json!({}), 100, 20),
        claude_line("limited", error.clone(), 900, 0),
        claude_line("empty", json!({"isApiErrorMessage": true}), 0, 0),
        claude_line("stopped", json!({"isApiErrorMessage": true}), 50, 0),
        claude_line("zero", json!({}), 0, 0),
    ];
    std::fs::write(&log, lines.join("\n") + "\n").unwrap();
    for round in 0..2 {
        let mut ledger = ledger(dir.path());
        ledger.scan().unwrap();
        let total = ledger.snapshot().all.totals;
        assert_eq!((total.event_count, total.total_tokens), (2, 170), "{round}");
        let refused = all_refused(&ledger);
        assert_eq!(refused.len(), 2, "{refused:?}");
        assert!(refused.iter().all(|event| !event.accepted));
    }
    // The same request then goes through.
    let mut text = std::fs::read_to_string(&log).unwrap();
    text.push_str(&(claude_line("limited", json!({}), 900, 5) + "\n"));
    std::fs::write(&log, text).unwrap();
    let mut ledger = ledger(dir.path());
    ledger.scan().unwrap();
    let total = ledger.snapshot().all.totals;
    assert_eq!((total.event_count, total.total_tokens), (3, 1075));
    assert_eq!(all_refused(&ledger).len(), 1);
}

#[test]
fn an_opencode_message_that_failed_before_any_cost_is_refused() {
    let message = |error: serde_json::Value, input: u64| {
        let value = json!({
            "id": "m1", "role": "assistant", "modelID": "claude-sonnet-4-5", "providerID": "anthropic",
            "cost": 0, "error": error,
            "tokens": {"input": input, "output": 0, "reasoning": 0, "cache": {"read": 0, "write": 0}},
        });
        parse_opencode_message_value(&value, None, None, None, None).map(|event| event.accepted)
    };
    let limited = json!({"name": "APIError", "data": {"statusCode": 429}});
    let aborted = json!({"name": "MessageAbortedError", "data": {}});
    assert_eq!(message(limited, 900), Some(false));
    assert_eq!(message(aborted.clone(), 0), Some(false));
    assert_eq!(
        message(aborted, 900),
        Some(true),
        "a stopped run still pays"
    );
    assert_eq!(message(json!(null), 0), None);
    assert_eq!(message(json!(null), 900), Some(true));
}

#[test]
fn a_database_from_an_older_host_gets_the_pin_column_and_keeps_its_rows() {
    let dir = tempfile::tempdir().unwrap();
    let direct = |key: &str, pin: Option<String>| UsageEvent {
        provider: UsageProvider::Other,
        credential_header_id: pin,
        ..event(key, true, tokens(10, 5))
    };
    let mut first = ledger(dir.path());
    assert!(first.uses_database());
    first.scan().unwrap();
    first.record_event(direct("old", None));
    // Refused attempts reach no store through this way either.
    first.record_event(event("refused", false, tokens(900, 0)));
    drop(first);
    let path = std::fs::read_dir(dir.path().join("data"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            path.extension()
                .is_some_and(|ext| ext == "db" || ext == "sqlite" || ext == "sqlite3")
        })
        .expect("a database file");
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch("ALTER TABLE events DROP COLUMN credential_header_id")
        .unwrap();
    drop(conn);

    let pin = credential_header_id("fx", "fx-work");
    let mut second = ledger(dir.path());
    second.scan().unwrap();
    second.record_event(direct("new", pin.clone()));
    second.record_event(direct("new", None));
    let totals = second.snapshot().all.totals;
    assert_eq!((totals.event_count, totals.total_tokens), (2, 30));
    drop(second);
    let third = ledger(dir.path());
    let mut pins: Vec<_> = third
        .events()
        .iter()
        .map(|event| {
            (
                event.dedup_key.clone().unwrap(),
                event.credential_header_id.clone(),
            )
        })
        .collect();
    pins.sort();
    assert_eq!(pins, [("new".to_owned(), pin), ("old".to_owned(), None)]);
}
