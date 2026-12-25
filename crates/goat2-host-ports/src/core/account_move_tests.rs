use serde_json::json;

use super::*;
use crate::thread_rules::format_ms;

const NOW: i64 = 1_900_000_000_000;
const MINUTE: i64 = 60_000;

fn line(seq: usize, at: i64, event: serde_json::Value) -> LogLine {
    let mut raw = json!({"v": 1, "seq": seq + 1, "at": format_ms(at)});
    for (key, value) in event.as_object().unwrap() {
        raw[key] = value.clone();
    }
    serde_json::from_value(raw).unwrap()
}

fn log(events: &[(i64, serde_json::Value)]) -> Vec<LogLine> {
    let lines = events.iter().enumerate();
    lines
        .map(|(seq, (at, event))| line(seq, *at, event.clone()))
        .collect()
}

fn started(run: &str) -> serde_json::Value {
    json!({"type": "run.started", "runId": run, "inputIds": [], "generation": 1, "engineRef": null})
}

fn limit(run: &str, reset: Option<i64>) -> serde_json::Value {
    let prefix = super::super::usage_limit::USAGE_LIMIT_REQ_PREFIX;
    let id = goat2_contracts::RequestId::new(format!("{prefix}1:{run}"));
    let opened = super::super::usage_limit::usage_limit_request_opened(
        id,
        "Limit".into(),
        reset.map(format_ms),
        None,
    );
    serde_json::to_value(LogEvent::RequestOpened(opened)).unwrap()
}

fn switched(from: &str, to: &str) -> serde_json::Value {
    let selection = |id: &str| json!({"instanceId": id, "model": "gpt-6-luna"});
    json!({
        "type": "provider.switched", "contextHandoffId": "h", "providerInstanceId": to,
        "modelSelection": selection(to), "fromProviderInstanceId": from,
        "fromModelSelection": selection(from), "strategy": "full_thread_summary",
    })
}

fn at_limit(trail: &LimitTrail) -> Vec<&str> {
    trail.at_limit.iter().map(String::as_str).collect()
}

#[test]
fn every_account_tried_for_this_work_counts_and_each_limit_belongs_to_its_runs_account() {
    let later = Some(NOW + 60 * MINUTE);
    let mut events = vec![
        (NOW - 9 * MINUTE, started("r1")),
        (NOW - 8 * MINUTE, limit("r1", later)),
        (NOW - 8 * MINUTE, switched("a", "b")),
        // The request of the first run is opened again after the switch.
        (NOW - 7 * MINUTE, limit("r1", later)),
        (NOW - 7 * MINUTE, started("r2")),
        (NOW - 6 * MINUTE, limit("r2", later)),
    ];
    let trail = LimitTrail::read(&log(&events), "b", NOW);
    assert_eq!(at_limit(&trail), ["a", "b"]);
    assert_eq!(trail.latest.as_deref(), Some("b"));
    // A move that ended between the switch and the retry: the latest limit is not on the thread's account.
    events.push((NOW, switched("b", "c")));
    let trail = LimitTrail::read(&log(&events), "c", NOW);
    assert_eq!(trail.latest.as_deref(), Some("b"));
}

#[test]
fn an_account_is_fresh_again_after_its_reset_but_not_in_the_first_minutes() {
    let read = |limited: i64, reset: Option<i64>| {
        let events = [(limited, started("r")), (limited, limit("r", reset))];
        LimitTrail::read(&log(&events), "a", NOW).at_limit.len()
    };
    assert_eq!(read(NOW - 10 * MINUTE, Some(NOW - MINUTE)), 0);
    assert_eq!(read(NOW - 10 * MINUTE, Some(NOW + MINUTE)), 1);
    assert_eq!(
        read(NOW - MINUTE, Some(NOW - MINUTE)),
        1,
        "a reset that is already over"
    );
    assert_eq!(read(NOW - 10 * MINUTE, None), 1, "no reset is known");
}
