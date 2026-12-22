//! Parity with `packages/contracts-rs/src/steerOrder.ts`.
//!
//! `parity_vectors.json` holds logs, marks and rows with the facts and the order the TypeScript module
//! itself returned for them. The screen tests replay the cases of
//! `apps/web/src/threads/steerBottom.test.tsx` and `apps/mobile/src/features/threads/steer-order.goat2.test.ts`
//! through the marks a view takes and the order a person sees after every step.

use serde_json::{Value, json};

use super::*;

const AT: &str = "2026-12-04T03:40:00Z";

// ---- vectors the TypeScript module produced -------------------------------------------------------

fn text(value: &Value) -> Option<&str> {
    value.as_str()
}

fn mark(value: &Value) -> Option<SeenMark> {
    Some(SeenMark {
        after_seq: value.get(0)?.as_i64()?,
        tick: value.get(1)?.as_i64()?,
    })
}

/// `[[id, seen, line, atMs], ..]`.
fn births(value: &Value) -> HashMap<String, SteerBirth> {
    let entries = value.as_array().expect("births");
    entries
        .iter()
        .map(|entry| {
            let birth = SteerBirth {
                seen: mark(&entry[1]),
                line: mark(&entry[2]),
                at_ms: entry[3].as_i64(),
            };
            (entry[0].as_str().expect("id").to_owned(), birth)
        })
        .collect()
}

fn run_vector(index: usize, case: &Value) {
    let lines = steer_order_lines_from_json(&case["lines"].to_string()).expect("lines");
    let mut seen: Option<FirstSeen> = None;
    for op in case["ops"].as_array().expect("ops") {
        let next = with_first_seen(
            seen.as_ref(),
            op[0].as_bool().expect("caught up"),
            op[1].as_i64(),
            op[2].as_str().expect("key"),
        );
        seen = next.or(seen);
    }
    let expected_seen = case["firstSeen"].as_object().map(|held| FirstSeen {
        marks: held["marks"]
            .as_array()
            .expect("marks")
            .iter()
            .map(|entry| {
                let mark = SeenMark {
                    after_seq: entry[1].as_i64().expect("seq"),
                    tick: entry[2].as_i64().expect("tick"),
                };
                (entry[0].as_str().expect("key").to_owned(), mark)
            })
            .collect(),
        tick: held["tick"].as_i64().expect("tick"),
    });
    assert_eq!(seen, expected_seen, "case {index}: marks");

    let running: Vec<SteerOrderItem> = case["running"]
        .as_object()
        .expect("running")
        .values()
        .map(|item| serde_json::from_value(item.clone()).expect("item"))
        .collect();
    let phone_item = |item: &str, run: Option<&str>| item_seen_key(run, item);
    let phone_message = |input: &str, _: &str, _: Option<&str>| vec![input.to_owned()];
    let web_item = |item: &str, run: Option<&str>| format!("{}|{item}", run.unwrap_or("-"));
    let web_message = |input: &str, request: &str, run: Option<&str>| {
        let plain = if request.is_empty() {
            input.to_owned()
        } else {
            format!("req:{request}")
        };
        let in_run = run.map(|run| format!("run:{run}:{input}"));
        [Some(plain), in_run].into_iter().flatten().collect()
    };
    let web_sent = |request: &str| format!("req:{request}");
    let keys = if case["phone"].as_bool().expect("phone") {
        SteerOrderKeys {
            item: &phone_item,
            message: &phone_message,
            sent: None,
        }
    } else {
        SteerOrderKeys {
            item: &web_item,
            message: &web_message,
            sent: Some(&web_sent),
        }
    };
    let active_run_id = text(&case["activeRunId"]);
    let facts = steer_order_facts(&[SteerOrderSource {
        lines: &lines,
        keys,
        active_run_id,
        running: &running,
        first_seen: seen.as_ref(),
    }]);
    assert_eq!(facts.items, births(&case["items"]), "case {index}: items");
    assert_eq!(
        facts.steers,
        births(&case["steers"]),
        "case {index}: steers"
    );

    let rows: Vec<SteerOrderRow<'_>> = case["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| SteerOrderRow {
            steer_id: text(&row[0]),
            item_id: text(&row[1]),
            run_id: text(&row[2]),
        })
        .collect();
    let expected: Option<Vec<usize>> =
        serde_json::from_value(case["order"].clone()).expect("order");
    assert_eq!(
        order_around_steers(&rows, &facts, active_run_id),
        expected,
        "case {index}: order"
    );
}

#[test]
fn every_vector_of_the_typescript_module_gives_the_same_marks_facts_and_order() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("parity_vectors.json")).expect("vectors");
    assert!(cases.iter().any(|case| !case["order"].is_null()));
    for (index, case) in cases.iter().enumerate() {
        run_vector(index, case);
    }
}

// ---- the cases of the web and phone suites --------------------------------------------------------

/// One thread view: the log, the live rows and the marks, fed as the host's frames arrive.
#[derive(Default)]
struct Screen {
    lines: Vec<Value>,
    /// Live rows: (item id, text, the running item when the host sent one).
    live: Vec<(String, String, Option<Value>)>,
    /// Steers this client sent: (client request id, text).
    sent: Vec<(String, String)>,
    seen: Option<FirstSeen>,
    caught_up: bool,
    seq: i64,
}

fn turn_item(id: &str, text: &str) -> Value {
    json!({"id": id, "runId": "r-1", "type": "assistant_message", "text": text, "startedAt": AT})
}

impl Screen {
    /// A run is going: the first message started it.
    fn running() -> Self {
        let mut screen = Self::default();
        screen.accepted("i-0", "c-0", "followup", "Start the work");
        screen.started_run("r-1", "i-0");
        screen.caught_up = true;
        screen
    }

    fn line_at(&mut self, at: &str, event: Value) {
        self.seq += 1;
        let mut line = json!({"v": 1, "seq": self.seq, "at": at});
        let fields = event.as_object().expect("event").clone();
        line.as_object_mut().expect("line").extend(fields);
        self.lines.push(line);
    }

    fn line(&mut self, event: Value) {
        self.line_at(AT, event);
    }

    fn accepted(&mut self, input: &str, request: &str, mode: &str, text: &str) {
        self.line(
            json!({"type": "input.accepted", "inputId": input, "clientRequestId": request, "mode": mode, "text": text}),
        );
    }

    fn steering(&mut self, input: &str) {
        self.line(json!({"type": "input.steering", "inputId": input, "runId": "r-1"}));
    }

    fn delivered(&mut self, input: &str, outcome: &str) {
        self.line(
            json!({"type": "input.delivered", "inputId": input, "runId": "r-1", "as": "steer", "outcome": outcome}),
        );
    }

    fn started_run(&mut self, run: &str, input: &str) {
        self.line(json!({"type": "run.started", "runId": run, "inputIds": [input]}));
    }

    fn completed(&mut self, id: &str, text: &str) {
        self.live.retain(|(live, _, _)| live != id);
        self.line(json!({"type": "item.completed", "runId": "r-1", "item": turn_item(id, text)}));
    }

    fn mark(&mut self, key: &str) {
        let next = with_first_seen(
            self.seen.as_ref(),
            self.caught_up,
            (self.seq > 0).then_some(self.seq),
            key,
        );
        self.seen = next.or(self.seen.take());
    }

    /// The first delta of a stream.
    fn streams(&mut self, id: &str, text: &str) {
        self.live.push((id.to_owned(), text.to_owned(), None));
        self.mark(&item_seen_key(Some("r-1"), id));
    }

    /// `item_started`.
    fn started(&mut self, id: &str, text: &str) {
        let item = turn_item(id, text);
        self.live.push((id.to_owned(), text.to_owned(), Some(item)));
        self.mark(&item_seen_key(Some("r-1"), id));
    }

    /// This client sends a steer.
    fn sends(&mut self, request: &str, text: &str) {
        self.sent.push((request.to_owned(), text.to_owned()));
        self.mark(&send_seen_key(request));
    }

    /// The rows as the log and the live state give them, in the order a person sees them.
    fn order(&self) -> Vec<String> {
        struct Row {
            steer: Option<String>,
            item: Option<String>,
            run: Option<String>,
            text: String,
        }
        let field = |line: &Value, name: &str| line[name].as_str().unwrap_or_default().to_owned();
        let of_type = |kind: &'static str| {
            self.lines
                .iter()
                .filter(move |line| line["type"].as_str() == Some(kind))
        };
        let declined: Vec<String> = of_type("input.delivered")
            .filter(|line| line["outcome"] == "declined")
            .map(|line| field(line, "inputId"))
            .collect();
        let mut rows = Vec::new();
        for line in &self.lines {
            match line["type"].as_str().expect("type") {
                // A followup and a declined steer wait for the run that takes them.
                "input.accepted"
                    if line["mode"] == "steer" && !declined.contains(&field(line, "inputId")) =>
                {
                    rows.push(Row {
                        steer: Some(format!("req:{}", field(line, "clientRequestId"))),
                        item: None,
                        run: Some("r-1".into()),
                        text: field(line, "text"),
                    });
                }
                "run.started" => {
                    let input = line["inputIds"][0].as_str().expect("input");
                    let accepted = of_type("input.accepted")
                        .find(|line| line["inputId"] == input)
                        .expect("accepted");
                    rows.push(Row {
                        steer: None,
                        item: None,
                        run: Some(field(line, "runId")),
                        text: field(accepted, "text"),
                    });
                }
                "item.completed" => {
                    let run = field(line, "runId");
                    let id = line["item"]["id"].as_str().expect("id");
                    rows.push(Row {
                        steer: None,
                        item: Some(item_seen_key(Some(&run), id)),
                        run: Some(run),
                        text: field(&line["item"], "text"),
                    });
                }
                _ => {}
            }
        }
        for (id, text, _) in &self.live {
            rows.push(Row {
                steer: None,
                item: Some(item_seen_key(Some("r-1"), id)),
                run: Some("r-1".into()),
                text: text.clone(),
            });
        }
        for (request, text) in &self.sent {
            if of_type("input.accepted").all(|line| field(line, "clientRequestId") != *request) {
                rows.push(Row {
                    steer: Some(format!("req:{request}")),
                    item: None,
                    run: None,
                    text: text.clone(),
                });
            }
        }

        let lines =
            steer_order_lines_from_json(&json!(self.lines).to_string()).expect("lines parse");
        let running: Vec<SteerOrderItem> = self
            .live
            .iter()
            .filter_map(|(_, _, item)| serde_json::from_value(item.clone()?).ok())
            .collect();
        let sent = |request: &str| format!("req:{request}");
        let facts = steer_order_facts(&[SteerOrderSource {
            lines: &lines,
            keys: SteerOrderKeys {
                item: &|item, run| item_seen_key(run, item),
                message: &|_, request, _| vec![sent(request)],
                sent: Some(&sent),
            },
            active_run_id: Some("r-1"),
            running: &running,
            first_seen: self.seen.as_ref(),
        }]);
        let refs: Vec<SteerOrderRow<'_>> = rows
            .iter()
            .map(|row| SteerOrderRow {
                steer_id: row.steer.as_deref(),
                item_id: row.item.as_deref(),
                run_id: row.run.as_deref(),
            })
            .collect();
        order_around_steers(&refs, &facts, Some("r-1"))
            .unwrap_or_else(|| (0..rows.len()).collect())
            .into_iter()
            .map(|index| rows[index].text.clone())
            .collect()
    }
}

#[test]
fn my_steer_mid_answer_stays_at_the_bottom_through_every_host_step() {
    let mut screen = Screen::running();
    screen.completed("rs-1", "Early thought");
    screen.streams("m-1", "Answer before");
    assert_eq!(
        screen.order(),
        ["Start the work", "Early thought", "Answer before"]
    );

    screen.sends("c-s", "STEER");
    assert_eq!(
        screen.order(),
        ["Start the work", "Early thought", "Answer before", "STEER"]
    );
    // The engine has not taken the steer yet and starts thinking again: that shows below the steer.
    screen.streams("rs-2", "Late thought");
    let steered = [
        "Start the work",
        "Early thought",
        "Answer before",
        "STEER",
        "Late thought",
    ];
    assert_eq!(screen.order(), steered);

    screen.accepted("i-s", "c-s", "steer", "STEER");
    assert_eq!(screen.order(), steered, "input.accepted");
    screen.steering("i-s");
    assert_eq!(screen.order(), steered, "input.steering");
    screen.delivered("i-s", "accepted");
    assert_eq!(screen.order(), steered, "input.delivered");
    // The answer in flight finishes after the steer: it stays above it, whole.
    screen.completed("m-1", "Answer before and its last words");
    assert_eq!(
        screen.order(),
        [
            "Start the work",
            "Early thought",
            "Answer before and its last words",
            "STEER",
            "Late thought",
        ]
    );
    screen.completed("rs-2", "Late thought");
    screen.streams("m-2", "Answer after");
    assert_eq!(
        screen.order(),
        [
            "Start the work",
            "Early thought",
            "Answer before and its last words",
            "STEER",
            "Late thought",
            "Answer after",
        ]
    );
}

#[test]
fn a_steer_from_another_device_goes_below_the_streaming_answer_and_above_later_rows() {
    let mut screen = Screen::running();
    screen.completed("rs-1", "Early thought");
    screen.streams("m-1", "Answer before");
    screen.accepted("i-s", "c-phone", "steer", "STEER");
    let steered = ["Start the work", "Early thought", "Answer before", "STEER"];
    assert_eq!(screen.order(), steered);
    screen.steering("i-s");
    screen.delivered("i-s", "accepted");
    assert_eq!(screen.order(), steered);
    screen.completed("m-1", "Answer before");
    screen.streams("rs-2", "Late thought");
    assert_eq!(
        screen.order(),
        [
            "Start the work",
            "Early thought",
            "Answer before",
            "STEER",
            "Late thought",
        ]
    );
}

#[test]
fn a_tool_running_before_the_steer_stays_above_it_and_one_started_after_goes_below() {
    let mut screen = Screen::running();
    screen.started("cmd-1", "earlyprobe");
    screen.sends("c-s", "STEER");
    screen.started("cmd-2", "lateprobe");
    let steered = ["Start the work", "earlyprobe", "STEER", "lateprobe"];
    assert_eq!(screen.order(), steered);
    screen.completed("cmd-1", "earlyprobe");
    assert_eq!(screen.order(), steered);
}

#[test]
fn a_reopened_thread_orders_by_when_the_engine_started_each_item() {
    let mut screen = Screen::default();
    let t0 = "2026-12-07T11:33:00.000Z";
    let steer = "2026-12-07T11:33:05.000Z";
    let late = "2026-12-07T11:33:07.000Z";
    screen.line_at(t0, json!({"type": "input.accepted", "inputId": "i-0", "clientRequestId": "c-0", "mode": "followup", "text": "Start the work"}));
    screen.line_at(
        t0,
        json!({"type": "run.started", "runId": "r-1", "inputIds": ["i-0"]}),
    );
    screen.line_at(steer, json!({"type": "input.accepted", "inputId": "i-s", "clientRequestId": "c-s", "mode": "steer", "text": "STEER"}));
    screen.line_at(
        steer,
        json!({"type": "input.steering", "inputId": "i-s", "runId": "r-1"}),
    );
    for (id, text, started) in [("m-1", "Answer before", t0), ("rs-2", "Late thought", late)] {
        let mut item = turn_item(id, text);
        item["startedAt"] = json!(started);
        screen.line_at(
            late,
            json!({"type": "item.completed", "runId": "r-1", "item": item}),
        );
    }
    screen.caught_up = true;
    assert!(screen.seen.is_none(), "a replayed log takes no marks");
    assert_eq!(
        screen.order(),
        ["Start the work", "Answer before", "STEER", "Late thought"]
    );
}

#[test]
fn a_steer_sent_at_item_26_never_lands_above_item_1() {
    // Live QA #4: the long answer completes after the steer, so its log line comes after the steer's.
    let mut screen = Screen::running();
    screen.streams("m-1", "1. ... 26.");
    screen.sends("c-s", "STEER");
    screen.accepted("i-s", "c-s", "steer", "STEER");
    screen.steering("i-s");
    screen.delivered("i-s", "accepted");
    screen.completed("m-1", "1. ... 40.");
    screen.streams("m-2", "Answer after");
    assert_eq!(
        screen.order(),
        ["Start the work", "1. ... 40.", "STEER", "Answer after"]
    );
}

#[test]
fn a_steer_the_engine_declines_starts_the_next_turn_below_the_one_it_missed() {
    let mut screen = Screen::running();
    screen.streams("m-1", "Answer before");
    screen.accepted("i-s", "c-s", "steer", "STEER");
    screen.steering("i-s");
    assert_eq!(screen.order(), ["Start the work", "Answer before", "STEER"]);
    screen.delivered("i-s", "declined");
    assert_eq!(screen.order(), ["Start the work", "Answer before"]);
    screen.completed("m-1", "Answer before");
    screen.started_run("r-2", "i-s");
    screen.line(json!({"type": "item.completed", "runId": "r-2", "item": {"id": "m-3", "text": "Next turn answer", "startedAt": AT}}));
    assert_eq!(
        screen.order(),
        [
            "Start the work",
            "Answer before",
            "STEER",
            "Next turn answer"
        ]
    );
}

#[test]
fn a_fork_orders_each_source_by_its_own_marks_and_runs() {
    // Both logs name a run and an item alike; the timeline qualifies them per thread.
    let parent = steer_order_lines_from_json(
        &json!([
            {"seq": 1, "at": AT, "type": "input.steering", "inputId": "i-s", "runId": "r-1"},
            {"seq": 2, "at": AT, "type": "item.completed", "runId": "r-1", "item": {"id": "m-1", "startedAt": "2026-12-04T03:39:00Z"}},
        ])
        .to_string(),
    )
    .expect("parent");
    let open = steer_order_lines_from_json(
        &json!([
            {"seq": 1, "at": AT, "type": "item.completed", "runId": "r-1", "item": {"id": "m-1", "startedAt": AT}},
            {"seq": 2, "at": AT, "type": "input.steering", "inputId": "i-s", "runId": "r-1"},
        ])
        .to_string(),
    )
    .expect("open");
    let source = |lines, keys| SteerOrderSource {
        lines,
        keys,
        active_run_id: None,
        running: &[],
        first_seen: None,
    };
    let facts = steer_order_facts(&[
        source(
            &parent,
            SteerOrderKeys {
                item: &|item, _| format!("p/{item}"),
                message: &|input, _, _| vec![format!("p/{input}")],
                sent: None,
            },
        ),
        source(
            &open,
            SteerOrderKeys {
                item: &|item, _| format!("o/{item}"),
                message: &|input, _, _| vec![format!("o/{input}")],
                sent: None,
            },
        ),
    ]);
    let steer = |id, run| SteerOrderRow {
        steer_id: Some(id),
        item_id: None,
        run_id: Some(run),
    };
    let item = |id, run| SteerOrderRow {
        steer_id: None,
        item_id: Some(id),
        run_id: Some(run),
    };
    let rows = [
        steer("p/i-s", "p/r-1"),
        item("p/m-1", "p/r-1"),
        item("o/m-1", "o/r-1"),
        steer("o/i-s", "o/r-1"),
    ];
    assert_eq!(
        order_around_steers(&rows, &facts, None),
        Some(vec![1, 0, 2, 3])
    );
}

// ---- marks and wire reading -----------------------------------------------------------------------

#[test]
fn marks_are_taken_once_after_catching_up_and_a_steer_after_a_delta_ranks_after_it() {
    let item = item_seen_key(Some("r1"), "m1");
    assert_eq!(item, "item:r1\0m1");
    assert_eq!(item_seen_key(None, "m1"), "item:\0m1");
    assert_eq!(with_first_seen(None, false, Some(1), &item), None);
    let first = with_first_seen(None, true, Some(1), &item).expect("marked");
    assert_eq!(with_first_seen(Some(&first), true, Some(9), &item), None);
    // The steer is sent while the first delta is still buffered on the same line (core.test.ts).
    let send = send_seen_key("c-1");
    let both = with_first_seen(Some(&first), true, Some(1), &send).expect("marked");
    assert!(both.get(&item) < both.get(&send));
    // A view with no line yet marks after line 0.
    let empty = with_first_seen(None, true, None, &item).expect("marked");
    assert_eq!(empty.get(&item).map(|mark| mark.after_seq), Some(0));
}

#[test]
fn the_newest_marks_are_kept_over_the_cap() {
    let mut seen = None;
    for index in 0..=FIRST_SEEN_CAP {
        seen = with_first_seen(
            seen.as_ref(),
            true,
            Some(1),
            &item_seen_key(Some("r"), &index.to_string()),
        )
        .or(seen);
    }
    let seen = seen.expect("marks");
    assert_eq!(seen.marks.len(), FIRST_SEEN_CAP);
    assert_eq!(seen.tick, 513);
    assert_eq!(
        seen.get(&item_seen_key(Some("r"), "0")),
        None,
        "the oldest went"
    );
    assert!(seen.get(&item_seen_key(Some("r"), "512")).is_some());
}

#[test]
fn a_line_the_order_cannot_read_never_hides_the_others() {
    let lines = steer_order_lines_from_json(
        &json!([
            null,
            {"seq": "x", "type": "input.steering"},
            {"seq": 1, "at": AT, "type": "some.future.event", "outcome": {"any": "shape"}},
            {"seq": 2, "at": AT, "type": "input.steering", "runId": "r-1"},
            {"seq": 3, "at": AT, "type": "input.steering", "inputId": "i-s", "runId": "r-1"},
        ])
        .to_string(),
    )
    .expect("an array");
    assert_eq!(
        lines.iter().map(|line| line.seq).collect::<Vec<_>>(),
        [1, 3]
    );
    assert_eq!(lines[0].event, SteerOrderEvent::Other);
    assert!(steer_order_lines_from_json("{}").is_err());
}

#[test]
fn the_contracts_log_lines_read_as_the_order_expects() {
    use goat2_contracts::{InputDelivered, InputSteering, LogEvent, LogLine};
    let steering = InputSteering {
        input_id: "i-s".into(),
        run_id: "r-1".into(),
    };
    let delivered: InputDelivered = serde_json::from_value(
        json!({"inputId": "i-s", "runId": "r-1", "as": "steer", "outcome": "accepted"}),
    )
    .expect("delivered");
    let written = [
        LogLine::new(4, AT, LogEvent::InputSteering(steering)),
        LogLine::new(5, AT, LogEvent::InputDelivered(delivered)),
    ];
    let lines = steer_order_lines_from_json(&serde_json::to_string(&written).expect("json"))
        .expect("lines");
    let (input_id, run_id) = ("i-s".to_owned(), Some("r-1".to_owned()));
    assert_eq!(
        lines[0].event,
        SteerOrderEvent::InputSteering {
            input_id: input_id.clone(),
            run_id: run_id.clone()
        }
    );
    assert_eq!(
        lines[1].event,
        SteerOrderEvent::SteerDelivered { input_id, run_id }
    );
}
