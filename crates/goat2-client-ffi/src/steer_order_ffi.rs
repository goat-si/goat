//! The steer order of a thread feed for Swift and Kotlin (live QA #4): `goat2_client_core::steer_order`,
//! the port of `packages/contracts-rs/src/steerOrder.ts`, so both native feeds place a steer as the web and
//! React Native ones do.
//!
//! A feed keeps one [FfiFirstSeen] per thread view and marks a live row or a steer it sends the moment it
//! shows ([with_first_seen]). When a log line, a live start or a mark changes it builds a
//! [SteerOrderFactsHandle] from the thread's sources, and draws its rows in the order
//! [SteerOrderFactsHandle::order_around_steers] returns.
//!
//! Rows are named by what they are (a thread, a run, an item or input id), so a feed keeps its own row ids.
//! Synchronous and panic-contained.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use goat2_client_core::steer_order::{
    self as core, FirstSeen, SeenMark, SteerOrderFacts, SteerOrderItem, SteerOrderKeys,
    SteerOrderRow, SteerOrderSource,
};

/// Most bytes one source's `lines_json` or `running_json` may hold.
pub const MAX_STEER_ORDER_JSON_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiSteerOrderError {
    #[error("`{field}` is over {max_bytes} bytes")]
    PayloadTooLarge { field: String, max_bytes: u64 },
    #[error("invalid JSON in `{field}`: {reason}")]
    InvalidJson { field: String, reason: String },
    #[error("internal steer order error")]
    InternalError,
}

/// When one key first showed in a view.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSeenMark {
    pub key: String,
    /// Seq of the last log line the view held then.
    pub after_seq: i64,
    /// Its rank among the view's marks.
    pub tick: i64,
}

/// The marks of one thread view. Keep it with the view and drop it with the view's log.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiFirstSeen {
    pub marks: Vec<FfiSeenMark>,
    pub tick: i64,
}

impl From<FfiFirstSeen> for FirstSeen {
    fn from(seen: FfiFirstSeen) -> Self {
        let mark = |mark: FfiSeenMark| {
            let at = SeenMark {
                after_seq: mark.after_seq,
                tick: mark.tick,
            };
            (mark.key, at)
        };
        Self {
            marks: seen.marks.into_iter().map(mark).collect(),
            tick: seen.tick,
        }
    }
}

impl From<FirstSeen> for FfiFirstSeen {
    fn from(seen: FirstSeen) -> Self {
        let mark = |(key, mark): (String, SeenMark)| FfiSeenMark {
            key,
            after_seq: mark.after_seq,
            tick: mark.tick,
        };
        Self {
            marks: seen.marks.into_iter().map(mark).collect(),
            tick: seen.tick,
        }
    }
}

/// One log a timeline draws: the open thread's, or in a fork an inherited segment's.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSteerOrderSource {
    pub thread_id: String,
    /// The `LogLine`s the view holds, a JSON array in seq order. A line it cannot read is skipped.
    pub lines_json: String,
    /// This log's own active run (None for an inherited segment).
    pub active_run_id: Option<String>,
    /// The running `TurnItem`s (`item_started`), a JSON array.
    pub running_json: Option<String>,
    /// The view's marks (None for an inherited segment).
    pub first_seen: Option<FfiFirstSeen>,
}

/// What a timeline row is.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSteerOrderRowKind {
    /// A steer bubble: its input id once the host logged it, and the client request id it was sent with.
    Steer {
        input_id: Option<String>,
        client_request_id: Option<String>,
    },
    /// A row of an item, live or logged.
    Item { item_id: String },
    /// Any other row. It keeps its place.
    Other,
}

/// One timeline row, in the order the feed would draw it without steers.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSteerOrderRow {
    /// The thread whose log the row comes from; None for the open thread.
    pub thread_id: Option<String>,
    /// The run it belongs to; None for a steer bubble the host has not logged yet.
    pub run_id: Option<String>,
    pub kind: FfiSteerOrderRowKind,
}

/// The mark key of a live row: an item of a run (`item_started`, or the first `text_append` of a stream).
/// A `text_append` names no run: use the newest `run.started` the view holds.
#[uniffi::export]
pub fn item_seen_key(run_id: Option<String>, item_id: String) -> String {
    core::item_seen_key(run_id.as_deref(), &item_id)
}

/// The mark key of a steer this client sends.
#[uniffi::export]
pub fn send_seen_key(client_request_id: String) -> String {
    core::send_seen_key(&client_request_id)
}

/// The view's marks with `key` marked as showing now; None when they stay as they are (marked before, or the
/// view has not caught up). `last_line_seq` is the seq of the last log line the view holds.
#[uniffi::export]
pub fn with_first_seen(
    current: Option<FfiFirstSeen>,
    caught_up: bool,
    last_line_seq: Option<i64>,
    key: String,
) -> Option<FfiFirstSeen> {
    catch_unwind(AssertUnwindSafe(|| {
        let current = current.map(FirstSeen::from);
        core::with_first_seen(current.as_ref(), caught_up, last_line_seq, &key).map(Into::into)
    }))
    .unwrap_or(None)
}

/// When each item and each steer of a timeline first showed.
#[derive(Debug, uniffi::Object)]
pub struct SteerOrderFactsHandle {
    facts: SteerOrderFacts,
    open_thread_id: String,
    active_run_id: Option<String>,
}

#[uniffi::export]
impl SteerOrderFactsHandle {
    /// The facts of `sources`. The open thread's own source is the one named `open_thread_id`.
    #[uniffi::constructor]
    pub fn new(
        open_thread_id: String,
        sources: Vec<FfiSteerOrderSource>,
    ) -> Result<Arc<Self>, FfiSteerOrderError> {
        catch_unwind(AssertUnwindSafe(|| build(open_thread_id, sources)))
            .unwrap_or(Err(FfiSteerOrderError::InternalError))
            .map(Arc::new)
    }

    /// The order to draw `rows` in, as indexes into them: each steer below the rows of its run that showed
    /// before it and above those that showed after it. The rows' own order when nothing moves.
    pub fn order_around_steers(&self, rows: Vec<FfiSteerOrderRow>) -> Vec<u32> {
        catch_unwind(AssertUnwindSafe(|| self.order(&rows)))
            .ok()
            .flatten()
            .unwrap_or_else(|| (0..rows.len()).collect())
            .into_iter()
            .filter_map(|index| u32::try_from(index).ok())
            .collect()
    }
}

fn item_id(thread_id: &str, run_id: Option<&str>, item_id: &str) -> String {
    format!("{thread_id}\0{}\0{item_id}", run_id.unwrap_or_default())
}

fn run_key(thread_id: &str, run_id: &str) -> String {
    format!("{thread_id}\0{run_id}")
}

fn logged_steer_id(thread_id: &str, input_id: &str) -> String {
    format!("input\0{thread_id}\0{input_id}")
}

fn sent_steer_id(thread_id: &str, client_request_id: &str) -> String {
    format!("send\0{thread_id}\0{client_request_id}")
}

fn parsed<T>(
    field: &str,
    json: &str,
    parse: impl FnOnce(&str) -> Result<T, serde_json::Error>,
) -> Result<T, FfiSteerOrderError> {
    if json.len() as u64 > MAX_STEER_ORDER_JSON_BYTES {
        return Err(FfiSteerOrderError::PayloadTooLarge {
            field: field.to_owned(),
            max_bytes: MAX_STEER_ORDER_JSON_BYTES,
        });
    }
    parse(json).map_err(|error| FfiSteerOrderError::InvalidJson {
        field: field.to_owned(),
        // The place only: serde's message can quote thread text.
        reason: format!("line {} column {}", error.line(), error.column()),
    })
}

fn build(
    open_thread_id: String,
    sources: Vec<FfiSteerOrderSource>,
) -> Result<SteerOrderFactsHandle, FfiSteerOrderError> {
    let mut facts = SteerOrderFacts::default();
    let mut active_run_id = None;
    for source in sources {
        let thread_id = source.thread_id.as_str();
        let lines = parsed(
            "lines_json",
            &source.lines_json,
            core::steer_order_lines_from_json,
        )?;
        let running: Vec<SteerOrderItem> = match &source.running_json {
            Some(json) => parsed("running_json", json, |json| serde_json::from_str(json))?,
            None => Vec::new(),
        };
        let first_seen = source.first_seen.map(FirstSeen::from);
        core::add_source_facts(
            &SteerOrderSource {
                lines: &lines,
                keys: SteerOrderKeys {
                    item: &|item, run| item_id(thread_id, run, item),
                    message: &|input, request, _| {
                        let sent = (!request.is_empty()).then(|| sent_steer_id(thread_id, request));
                        [Some(logged_steer_id(thread_id, input)), sent]
                            .into_iter()
                            .flatten()
                            .collect()
                    },
                    sent: Some(&|request| sent_steer_id(thread_id, request)),
                },
                active_run_id: source.active_run_id.as_deref(),
                running: &running,
                first_seen: first_seen.as_ref(),
            },
            &mut facts,
        );
        if thread_id == open_thread_id {
            active_run_id = source
                .active_run_id
                .as_deref()
                .map(|run| run_key(thread_id, run));
        }
    }
    Ok(SteerOrderFactsHandle {
        facts,
        open_thread_id,
        active_run_id,
    })
}

impl SteerOrderFactsHandle {
    fn order(&self, rows: &[FfiSteerOrderRow]) -> Option<Vec<usize>> {
        struct Ids {
            steer: Option<String>,
            item: Option<String>,
            run: Option<String>,
        }
        let ids: Vec<Ids> = rows
            .iter()
            .map(|row| {
                let thread_id = row.thread_id.as_deref().unwrap_or(&self.open_thread_id);
                let run_id = row.run_id.as_deref();
                let (steer, item) = match &row.kind {
                    FfiSteerOrderRowKind::Steer {
                        input_id,
                        client_request_id,
                    } => (
                        Some(self.steer_id(
                            thread_id,
                            input_id.as_deref(),
                            client_request_id.as_deref(),
                        )),
                        None,
                    ),
                    FfiSteerOrderRowKind::Item { item_id: id } => {
                        (None, Some(item_id(thread_id, run_id, id)))
                    }
                    FfiSteerOrderRowKind::Other => (None, None),
                };
                Ids {
                    steer,
                    item,
                    run: run_id.map(|run| run_key(thread_id, run)),
                }
            })
            .collect();
        let rows: Vec<SteerOrderRow<'_>> = ids
            .iter()
            .map(|ids| SteerOrderRow {
                steer_id: ids.steer.as_deref(),
                item_id: ids.item.as_deref(),
                run_id: ids.run.as_deref(),
            })
            .collect();
        core::order_around_steers(&rows, &self.facts, self.active_run_id.as_deref())
    }

    /// The bubble's id in the facts: by its input once logged, else by the request it was sent with.
    fn steer_id(
        &self,
        thread_id: &str,
        input_id: Option<&str>,
        client_request_id: Option<&str>,
    ) -> String {
        let logged = input_id.map(|id| logged_steer_id(thread_id, id));
        let sent = client_request_id.map(|id| sent_steer_id(thread_id, id));
        match (logged, sent) {
            (Some(logged), Some(sent)) if !self.facts.steers.contains_key(&logged) => sent,
            (Some(logged), _) => logged,
            (None, sent) => sent.unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const AT: &str = "2026-12-07T11:33:00.000Z";

    fn source(lines: Value) -> FfiSteerOrderSource {
        FfiSteerOrderSource {
            thread_id: "t".into(),
            lines_json: lines.to_string(),
            active_run_id: Some("r-1".into()),
            running_json: None,
            first_seen: None,
        }
    }

    fn row(run_id: Option<&str>, kind: FfiSteerOrderRowKind) -> FfiSteerOrderRow {
        FfiSteerOrderRow {
            thread_id: None,
            run_id: run_id.map(str::to_owned),
            kind,
        }
    }

    fn item(id: &str) -> FfiSteerOrderRow {
        let item_id = id.to_owned();
        row(Some("r-1"), FfiSteerOrderRowKind::Item { item_id })
    }

    fn steer(
        run_id: Option<&str>,
        input_id: Option<&str>,
        request: Option<&str>,
    ) -> FfiSteerOrderRow {
        row(
            run_id,
            FfiSteerOrderRowKind::Steer {
                input_id: input_id.map(str::to_owned),
                client_request_id: request.map(str::to_owned),
            },
        )
    }

    fn other() -> FfiSteerOrderRow {
        row(Some("r-1"), FfiSteerOrderRowKind::Other)
    }

    fn order(source: FfiSteerOrderSource, rows: Vec<FfiSteerOrderRow>) -> Vec<u32> {
        SteerOrderFactsHandle::new("t".into(), vec![source])
            .expect("facts")
            .order_around_steers(rows)
    }

    fn marked(seen: Option<FfiFirstSeen>, seq: i64, key: String) -> Option<FfiFirstSeen> {
        with_first_seen(seen.clone(), true, Some(seq), key).or(seen)
    }

    #[test]
    fn a_steer_stays_below_the_answer_it_interrupted_from_the_send_to_the_log() {
        // The answer streams, the steer is sent, then the agent thinks again.
        let seen = marked(None, 2, item_seen_key(Some("r-1".into()), "m-1".into()));
        let seen = marked(seen, 2, send_seen_key("c-s".into()));
        let seen = marked(seen, 2, item_seen_key(Some("r-1".into()), "rs-2".into()));
        let started = json!({"seq": 2, "at": AT, "type": "run.started", "runId": "r-1"});
        let unlogged = FfiSteerOrderSource {
            first_seen: seen.clone(),
            ..source(json!([started]))
        };
        // The unlogged bubble is drawn last; it belongs to the active run.
        assert_eq!(
            order(
                unlogged,
                vec![
                    other(),
                    item("m-1"),
                    item("rs-2"),
                    steer(None, None, Some("c-s"))
                ]
            ),
            [0, 1, 3, 2]
        );
        // Logged: the steer's lines come before the answer's completion.
        let logged = FfiSteerOrderSource {
            first_seen: seen,
            ..source(json!([
                started,
                {"seq": 3, "at": AT, "type": "input.accepted", "inputId": "i-s", "clientRequestId": "c-s", "mode": "steer"},
                {"seq": 4, "at": AT, "type": "input.steering", "inputId": "i-s", "runId": "r-1"},
                {"seq": 5, "at": AT, "type": "item.completed", "runId": "r-1", "item": {"id": "m-1", "startedAt": AT}},
            ]))
        };
        for bubble in [
            steer(Some("r-1"), Some("i-s"), None),
            steer(Some("r-1"), Some("i-s"), Some("c-s")),
            steer(None, None, Some("c-s")),
        ] {
            assert_eq!(
                order(
                    logged.clone(),
                    vec![other(), bubble, item("m-1"), item("rs-2")]
                ),
                [0, 2, 1, 3]
            );
        }
    }

    #[test]
    fn a_reopened_thread_orders_by_the_hosts_times() {
        let lines = json!([
            {"seq": 1, "at": "2026-12-07T11:33:05.000Z", "type": "input.steering", "inputId": "i-s", "runId": "r-1"},
            {"seq": 2, "at": "2026-12-07T11:33:07.000Z", "type": "item.completed", "runId": "r-1", "item": {"id": "m-1", "startedAt": AT}},
        ]);
        let with_running = FfiSteerOrderSource {
            running_json: Some(
                json!([{"id": "cmd-1", "runId": null, "startedAt": "2026-12-07T11:33:01.000Z"}])
                    .to_string(),
            ),
            ..source(lines)
        };
        assert_eq!(
            order(
                with_running,
                vec![
                    steer(Some("r-1"), Some("i-s"), None),
                    item("m-1"),
                    item("cmd-1")
                ]
            ),
            [1, 2, 0]
        );
    }

    #[test]
    fn a_fork_never_mixes_the_ids_of_its_sources() {
        let steered = |seq: i64| json!({"seq": seq, "at": AT, "type": "input.steering", "inputId": "i-s", "runId": "r-1"});
        let answered = |seq: i64| json!({"seq": seq, "at": AT, "type": "item.completed", "runId": "r-1", "item": {"id": "m-1", "startedAt": "2026-12-07T11:32:00Z"}});
        let parent = FfiSteerOrderSource {
            thread_id: "p".into(),
            active_run_id: None,
            ..source(json!([steered(1), answered(2)]))
        };
        let open = source(json!([answered(1), steered(2)]));
        let handle = SteerOrderFactsHandle::new("t".into(), vec![parent, open]).expect("facts");
        let of_parent = |row: FfiSteerOrderRow| FfiSteerOrderRow {
            thread_id: Some("p".into()),
            ..row
        };
        let bubble = || steer(Some("r-1"), Some("i-s"), None);
        assert_eq!(
            handle.order_around_steers(vec![
                of_parent(bubble()),
                of_parent(item("m-1")),
                item("m-1"),
                bubble(),
            ]),
            [1, 0, 2, 3]
        );
    }

    #[test]
    fn rows_without_a_steer_keep_their_order_and_a_bad_log_is_an_error_without_its_text() {
        assert_eq!(order(source(json!([])), vec![item("a"), item("b")]), [0, 1]);
        assert!(order(source(json!([])), Vec::new()).is_empty());
        let bad = FfiSteerOrderSource {
            lines_json: r#"{"text": "private words"}"#.into(),
            ..source(json!([]))
        };
        let error = SteerOrderFactsHandle::new("t".into(), vec![bad]).expect_err("not an array");
        assert!(matches!(error, FfiSteerOrderError::InvalidJson { .. }));
        assert!(!error.to_string().contains("private"), "{error}");
    }

    #[test]
    fn marks_round_trip_and_are_taken_once() {
        let key = item_seen_key(Some("r-1".into()), "m-1".into());
        assert_eq!(with_first_seen(None, false, Some(1), key.clone()), None);
        let seen = with_first_seen(None, true, Some(1), key.clone()).expect("marked");
        assert_eq!(seen.marks[0].key, "item:r-1\0m-1");
        assert_eq!((seen.marks[0].after_seq, seen.marks[0].tick), (1, 1));
        assert_eq!(with_first_seen(Some(seen), true, Some(2), key), None);
    }
}
