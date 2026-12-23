// Parity-Pair: packages/goat2-client/src/hostStore.ts
//! Where a steer's bubble sits among the rows of its run: the port of
//! `packages/contracts-rs/src/steerOrder.ts`, shared by the native iOS and Android feeds (live QA #4).
//!
//! A steer sent while a turn runs shows at the bottom the moment it is sent, below everything already on
//! screen (the text streaming at that moment included), and everything the agent produces after it shows
//! below it. An item already on screen when the steer was sent stays above it whole, also the part it
//! streams after the steer.
//!
//! The log alone cannot say which unfinished item was on screen: an item is logged when it completes, so one
//! that streamed before the steer and finished after it is logged after it. A thread view therefore notes
//! when each live row and each steer its own client sent first showed ([with_first_seen]), and
//! [order_around_steers] moves, within the steer's run only, every row that showed before the steer above it
//! and every row that showed after it below it, keeping their own order. Without marks (a reopened view) the
//! log decides: a row logged before the steer line is above it; one logged after it is above only when its
//! `item.startedAt` is before the steer line's `at` (both from the host's machine).
//!
//! Pure data in, data out. [steer_order_lines_from_json] reads only the fields the order needs and skips a
//! line it cannot read, so a newer host's lines never break the order of the others.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde::de::IgnoredAny;

use crate::domains::conversation_find::parse_iso8601_timestamp_ms;

/// Marks kept per view: a mark only matters while its run's rows are near a steer.
pub const FIRST_SEEN_CAP: usize = 512;

/// When something first showed; the order of two marks is the order they showed in (`compareSeen`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeenMark {
    /// Seq of the last log line the view held when it showed.
    pub after_seq: i64,
    /// Its rank among this view's marks (-1 for a log line: before any live mark taken after that line).
    pub tick: i64,
}

impl SeenMark {
    const fn of_line(seq: i64) -> Self {
        Self {
            after_seq: seq,
            tick: -1,
        }
    }
}

/// The marks of one thread view, in the order the view holds them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FirstSeen {
    pub marks: Vec<(String, SeenMark)>,
    pub tick: i64,
}

impl FirstSeen {
    pub fn get(&self, key: &str) -> Option<SeenMark> {
        self.marks
            .iter()
            .find_map(|(held, mark)| (held == key).then_some(*mark))
    }
}

/// The mark key of a live row: an item of a run (`item_started`, or the first `text_append` of a stream).
pub fn item_seen_key(run_id: Option<&str>, item_id: &str) -> String {
    format!("item:{}\0{item_id}", run_id.unwrap_or_default())
}

/// The mark key of a steer this client sent.
pub fn send_seen_key(client_request_id: &str) -> String {
    format!("send:{client_request_id}")
}

/// The view's marks with `key` marked as showing now; None when they stay as they are (the key was marked
/// before, or the view has not caught up). `last_line_seq` is the seq of the last log line the view holds.
pub fn with_first_seen(
    current: Option<&FirstSeen>,
    caught_up: bool,
    last_line_seq: Option<i64>,
    key: &str,
) -> Option<FirstSeen> {
    if !caught_up || current.is_some_and(|seen| seen.get(key).is_some()) {
        return None;
    }
    let mut next = current.cloned().unwrap_or_default();
    next.tick += 1;
    next.marks.push((
        key.to_owned(),
        SeenMark {
            after_seq: last_line_seq.unwrap_or(0),
            tick: next.tick,
        },
    ));
    if next.marks.len() > FIRST_SEEN_CAP {
        next.marks
            .sort_by_key(|(_, mark)| std::cmp::Reverse(mark.tick));
        next.marks.truncate(FIRST_SEEN_CAP);
    }
    Some(next)
}

/// What is known of when a row or a steer first showed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SteerBirth {
    /// The view's mark from when it showed live.
    pub seen: Option<SeenMark>,
    /// The log line it came with, as a mark.
    pub line: Option<SeenMark>,
    /// Rows: when the engine says the item started. Steers: the steer line's time.
    pub at_ms: Option<i64>,
}

/// One log line, as far as the order reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteerOrderLine {
    pub seq: i64,
    pub at: String,
    pub event: SteerOrderEvent,
}

/// The log events the order reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerOrderEvent {
    /// `checkpoint`: the fold's `steeredInputs` ids and `activeRunId`.
    Checkpoint {
        steered_input_ids: Vec<String>,
        active_run_id: Option<String>,
    },
    /// `input.accepted`.
    InputAccepted {
        input_id: String,
        client_request_id: String,
        steer: bool,
    },
    /// `input.changed`; `steer` when it changes the mode to steer.
    InputChanged { input_id: String, steer: bool },
    /// `input.steering`.
    InputSteering {
        input_id: String,
        run_id: Option<String>,
    },
    /// `input.delivered` accepted as a steer.
    SteerDelivered {
        input_id: String,
        run_id: Option<String>,
    },
    /// `item.completed`.
    ItemCompleted {
        run_id: Option<String>,
        item: SteerOrderItem,
    },
    /// Any other line. It places nothing.
    Other,
}

/// An item, as far as the order reads it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerOrderItem {
    pub id: String,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
}

/// A line of a log array: one the order can read, or anything else.
#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeLine {
    Line(Box<WireLine>),
    Unreadable(IgnoredAny),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireLine {
    seq: i64,
    #[serde(default)]
    at: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    input_id: Option<String>,
    #[serde(default)]
    client_request_id: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default, rename = "as")]
    delivered_as: Option<String>,
    #[serde(default)]
    outcome: Option<serde_json::Value>,
    #[serde(default)]
    item: Option<SteerOrderItem>,
    #[serde(default)]
    fold: Option<WireFold>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireFold {
    #[serde(default)]
    steered_inputs: Option<Vec<WireInput>>,
    #[serde(default)]
    active_run_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireInput {
    input_id: String,
}

impl WireLine {
    fn into_line(self) -> Option<SteerOrderLine> {
        let steer = self.mode.as_deref() == Some("steer");
        let event = match self.kind.as_str() {
            "checkpoint" => {
                let fold = self.fold?;
                SteerOrderEvent::Checkpoint {
                    steered_input_ids: fold
                        .steered_inputs
                        .unwrap_or_default()
                        .into_iter()
                        .map(|input| input.input_id)
                        .collect(),
                    active_run_id: fold.active_run_id,
                }
            }
            "input.accepted" => SteerOrderEvent::InputAccepted {
                input_id: self.input_id?,
                client_request_id: self.client_request_id.unwrap_or_default(),
                steer,
            },
            "input.changed" => SteerOrderEvent::InputChanged {
                input_id: self.input_id?,
                steer,
            },
            "input.steering" => SteerOrderEvent::InputSteering {
                input_id: self.input_id?,
                run_id: self.run_id,
            },
            "input.delivered"
                if self.delivered_as.as_deref() == Some("steer")
                    && self.outcome.as_ref().and_then(|o| o.as_str()) == Some("accepted") =>
            {
                SteerOrderEvent::SteerDelivered {
                    input_id: self.input_id?,
                    run_id: self.run_id,
                }
            }
            "item.completed" => SteerOrderEvent::ItemCompleted {
                run_id: self.run_id,
                item: self.item?,
            },
            _ => SteerOrderEvent::Other,
        };
        Some(SteerOrderLine {
            seq: self.seq,
            at: self.at,
            event,
        })
    }
}

/// The lines of a JSON array of `LogLine`s. An element the order cannot read is left out.
pub fn steer_order_lines_from_json(lines: &str) -> Result<Vec<SteerOrderLine>, serde_json::Error> {
    let lines: Vec<MaybeLine> = serde_json::from_str(lines)?;
    Ok(lines
        .into_iter()
        .filter_map(|line| match line {
            MaybeLine::Line(line) => line.into_line(),
            MaybeLine::Unreadable(_) => None,
        })
        .collect())
}

/// The bubble ids of (input id, client request id, run id).
pub type SteerMessageIds<'a> = dyn Fn(&str, &str, Option<&str>) -> Vec<String> + 'a;

/// How one log's rows are named where they are drawn.
pub struct SteerOrderKeys<'a> {
    /// The row id of (item id, run id).
    pub item: &'a dyn Fn(&str, Option<&str>) -> String,
    /// The ids a steer bubble of this log can have (input id, the sender's client request id or "", the run
    /// it went into).
    pub message: &'a SteerMessageIds<'a>,
    /// The id of this client's still unlogged bubble for a send mark, when the surface draws one.
    pub sent: Option<&'a dyn Fn(&str) -> String>,
}

/// One log and what the view holds beside it.
pub struct SteerOrderSource<'a> {
    pub lines: &'a [SteerOrderLine],
    pub keys: SteerOrderKeys<'a>,
    /// This log's own active run id (live streams belong to it).
    pub active_run_id: Option<&'a str>,
    /// The items running now.
    pub running: &'a [SteerOrderItem],
    pub first_seen: Option<&'a FirstSeen>,
}

/// When each row and each steer bubble first showed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SteerOrderFacts {
    /// By row id ([SteerOrderKeys::item]).
    pub items: HashMap<String, SteerBirth>,
    /// By steer bubble id ([SteerOrderKeys::message], [SteerOrderKeys::sent]).
    pub steers: HashMap<String, SteerBirth>,
}

/// The facts of every log a timeline draws (the open thread's, and in a fork its inherited segments).
pub fn steer_order_facts(sources: &[SteerOrderSource<'_>]) -> SteerOrderFacts {
    let mut facts = SteerOrderFacts::default();
    for source in sources {
        add_source_facts(source, &mut facts);
    }
    facts
}

/// The steers of one log, in the order their first steer line came.
#[derive(Default)]
struct LoggedSteers<'a> {
    births: Vec<(&'a str, SteerBirth)>,
    known: HashSet<&'a str>,
    runs: HashMap<&'a str, &'a str>,
}

impl<'a> LoggedSteers<'a> {
    /// A steer shows from its first steer line: `input.accepted` mode steer, `input.changed` to steer,
    /// `input.steering`, a checkpoint's steered inputs, or `input.delivered` as steer.
    fn steer_line(&mut self, input_id: &'a str, line: &SteerOrderLine, run_id: Option<&'a str>) {
        if self.known.insert(input_id) {
            self.births.push((
                input_id,
                SteerBirth {
                    seen: None,
                    line: Some(SeenMark::of_line(line.seq)),
                    at_ms: parse_iso8601_timestamp_ms(&line.at),
                },
            ));
        }
        if let Some(run_id) = run_id.filter(|id| !id.is_empty()) {
            self.runs.entry(input_id).or_insert(run_id);
        }
    }
}

/// Add the facts of one log to those of the logs before it ([steer_order_facts], one source at a time).
pub fn add_source_facts(source: &SteerOrderSource<'_>, facts: &mut SteerOrderFacts) {
    let keys = &source.keys;
    let mut request_of: HashMap<&str, &str> = HashMap::new();
    let mut logged = LoggedSteers::default();
    for line in source.lines {
        match &line.event {
            SteerOrderEvent::Checkpoint {
                steered_input_ids,
                active_run_id,
            } => {
                for input_id in steered_input_ids {
                    logged.steer_line(input_id, line, active_run_id.as_deref());
                }
            }
            SteerOrderEvent::InputAccepted {
                input_id,
                client_request_id,
                steer,
            } => {
                request_of.insert(input_id, client_request_id);
                if *steer {
                    logged.steer_line(input_id, line, None);
                }
            }
            SteerOrderEvent::InputChanged { input_id, steer } => {
                if *steer {
                    logged.steer_line(input_id, line, None);
                }
            }
            SteerOrderEvent::InputSteering { input_id, run_id }
            | SteerOrderEvent::SteerDelivered { input_id, run_id } => {
                logged.steer_line(input_id, line, run_id.as_deref());
            }
            SteerOrderEvent::ItemCompleted { run_id, item } => {
                let Some(run_id) = run_id.as_deref().filter(|id| !id.is_empty()) else {
                    continue;
                };
                facts
                    .items
                    .entry((keys.item)(&item.id, Some(run_id)))
                    .or_insert_with(|| SteerBirth {
                        seen: None,
                        line: Some(SeenMark::of_line(line.seq)),
                        at_ms: started_ms(item),
                    });
            }
            SteerOrderEvent::Other => {}
        }
    }
    let marks = source.first_seen.map_or(&[][..], |seen| &seen.marks);
    let sent_marks: HashMap<&str, SeenMark> = marks
        .iter()
        .filter_map(|(key, mark)| Some((key.strip_prefix("send:")?, *mark)))
        .collect();
    for (input_id, birth) in &logged.births {
        let request = request_of.get(input_id).copied().unwrap_or_default();
        let sent = (!request.is_empty())
            .then(|| sent_marks.get(request).copied())
            .flatten();
        let shown = SteerBirth {
            seen: sent.or(birth.seen),
            ..*birth
        };
        for key in (keys.message)(input_id, request, logged.runs.get(input_id).copied()) {
            facts.steers.insert(key, shown);
        }
    }
    for item in source.running {
        let run_id = item.run_id.as_deref().or(source.active_run_id);
        facts
            .items
            .entry((keys.item)(&item.id, run_id))
            .or_insert_with(|| SteerBirth {
                at_ms: started_ms(item),
                ..SteerBirth::default()
            });
    }
    for (key, mark) in marks {
        if let Some(client_request_id) = key.strip_prefix("send:") {
            // This client's bubble before the host logged it (the logged one took the mark above).
            if let Some(sent) = keys.sent {
                facts
                    .steers
                    .entry(sent(client_request_id))
                    .or_insert(SteerBirth {
                        seen: Some(*mark),
                        ..SteerBirth::default()
                    });
            }
        } else if let Some((run_id, item_id)) = key
            .strip_prefix("item:")
            .and_then(|rest| rest.split_once('\0'))
        {
            let run_id = Some(run_id).filter(|id| !id.is_empty());
            facts
                .items
                .entry((keys.item)(item_id, run_id))
                .or_default()
                .seen = Some(*mark);
        }
    }
}

fn started_ms(item: &SteerOrderItem) -> Option<i64> {
    parse_iso8601_timestamp_ms(item.started_at.as_deref()?)
}

/// Whether `row` showed before `steer`: None when unknown (the row stays where it is).
pub fn showed_before(row: &SteerBirth, steer: &SteerBirth) -> Option<bool> {
    let steer_at = steer.seen.or(steer.line)?;
    if let Some(seen) = row.seen {
        return Some(seen < steer_at);
    }
    if row.line.is_some_and(|line| line < steer_at) {
        return Some(true);
    }
    if let (Some(row_ms), Some(steer_ms)) = (row.at_ms, steer.at_ms) {
        return Some(row_ms < steer_ms);
    }
    row.line.map(|_| false)
}

/// A timeline row, as far as the order reads it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SteerOrderRow<'a> {
    /// A steer bubble: its id in [SteerOrderFacts::steers], else None.
    pub steer_id: Option<&'a str>,
    /// Any other row: its id in [SteerOrderFacts::items], else None.
    pub item_id: Option<&'a str>,
    /// The run the row belongs to, as the rows name runs; None for an unlogged bubble (it goes into the
    /// active run).
    pub run_id: Option<&'a str>,
}

/// The order of the rows, as indexes into `rows`, with each steer below the rows of its run that showed
/// before it and above those that showed after it; None when nothing moves.
pub fn order_around_steers(
    rows: &[SteerOrderRow<'_>],
    facts: &SteerOrderFacts,
    active_run_id: Option<&str>,
) -> Option<Vec<usize>> {
    if facts.steers.is_empty() {
        return None;
    }
    let births: Vec<Option<&SteerBirth>> = rows
        .iter()
        .map(|row| match row.steer_id {
            Some(steer) => facts.steers.get(steer),
            None => facts.items.get(row.item_id?),
        })
        .collect();
    let mut order: Vec<usize> = (0..rows.len()).collect();
    let mut any_moved = false;
    for (steer, row) in rows.iter().enumerate() {
        if row.steer_id.is_none() {
            continue;
        }
        let (Some(birth), Some(run_id)) = (births[steer], row.run_id.or(active_run_id)) else {
            continue;
        };
        let Some(at) = order.iter().position(|&index| index == steer) else {
            continue;
        };
        // The rows on the wrong side of the steer, each side in its own order.
        let misplaced = |side: &[usize], shown_before: bool| -> Vec<usize> {
            side.iter()
                .copied()
                .filter(|&index| {
                    rows[index].run_id == Some(run_id)
                        && births[index].and_then(|row| showed_before(row, birth))
                            == Some(shown_before)
                })
                .collect()
        };
        let below = misplaced(&order[..at], false);
        let above = misplaced(&order[at + 1..], true);
        if above.is_empty() && below.is_empty() {
            continue;
        }
        any_moved = true;
        let moved: HashSet<usize> = above.iter().chain(&below).copied().collect();
        let stays = |index: &&usize| !moved.contains(*index);
        let mut next = Vec::with_capacity(order.len());
        next.extend(order[..at].iter().filter(stays));
        next.extend(&above);
        next.push(steer);
        next.extend(&below);
        next.extend(order[at + 1..].iter().filter(stays));
        order = next;
    }
    any_moved.then_some(order)
}

#[cfg(test)]
mod tests;
