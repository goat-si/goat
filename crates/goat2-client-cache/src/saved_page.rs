//! The newest page of a thread as it is saved: the page JSON the apps already store, plus the log epoch and the range of
//! sequence numbers it holds.
//!
//! The extra fields sit at the top level of that JSON, so the SQLite schema stays as it is. An older app version ignores
//! them, and a row it wrote reads here as a page whose epoch is unknown. The range is always taken from the lines: an
//! older version can add lines to a page without updating the fields beside them.

use serde_json::{Map, Value};

use crate::model::{CacheWrite, classify_thread_baseline_scope};

/// Most bytes one saved thread page takes. A longer page loses its oldest lines, which the host can send again.
pub const MAX_THREAD_PAGE_BYTES: usize = 256 * 1024;

const SAVED_AT: &str = "savedAtMs";
const EPOCH: &str = "epoch";
const MIN_SEQ: &str = "minSeq";
const MAX_SEQ: &str = "maxSeq";
const LINES: &str = "lines";
const INHERITED: &str = "inheritedHistory";

/// What a saved page says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedPageMeta {
    /// The log the lines come from. `None` when neither the host nor the app version that saved the page named it.
    pub epoch: Option<String>,
    /// First and last sequence number among the lines. Both are `None` when the page has no numbered line.
    pub min_seq: Option<u64>,
    pub max_seq: Option<u64>,
    /// When the host last confirmed these messages, in Unix milliseconds.
    pub saved_at_ms: Option<u64>,
}

/// A decoded page row.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedPage {
    pub meta: SavedPageMeta,
    /// The page without the fields of [SavedPageMeta].
    pub page: Map<String, Value>,
}

impl SavedPage {
    /// Reads a page the apps saved. `None` for any other content of a thread row, such as a React Native baseline
    /// (`{cursor, state}`) or a fragment of streamed text.
    pub fn decode(payload: &[u8]) -> Option<Self> {
        let Value::Object(page) = serde_json::from_slice(payload).ok()? else {
            return None;
        };
        Self::from_page(page)
    }

    /// Wraps a page object, taking the metadata out of it.
    pub fn from_page(mut page: Map<String, Value>) -> Option<Self> {
        if page.get("type").is_some_and(|kind| kind != "page") {
            return None;
        }
        let (min_seq, max_seq) = seq_range(page.get(LINES)?.as_array()?);
        let epoch = match page.remove(EPOCH) {
            Some(Value::String(epoch)) if !epoch.is_empty() => Some(epoch),
            _ => None,
        };
        let saved_at_ms = page.remove(SAVED_AT).and_then(|at| at.as_u64());
        page.remove(MIN_SEQ);
        page.remove(MAX_SEQ);
        Some(SavedPage {
            meta: SavedPageMeta {
                epoch,
                min_seq,
                max_seq,
                saved_at_ms,
            },
            page,
        })
    }

    /// The row content. `savedAtMs` comes first because released Android versions look for it only there.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![b'{'];
        let mut field = |key: &str, value: &Value| {
            if out.len() > 1 {
                out.push(b',');
            }
            out.extend_from_slice(Value::from(key).to_string().as_bytes());
            out.push(b':');
            out.extend_from_slice(value.to_string().as_bytes());
        };
        if let Some(at) = self.meta.saved_at_ms {
            field(SAVED_AT, &at.into());
        }
        if let Some(epoch) = &self.meta.epoch {
            field(EPOCH, &epoch.as_str().into());
        }
        if let (Some(min), Some(max)) = (self.meta.min_seq, self.meta.max_seq) {
            field(MIN_SEQ, &min.into());
            field(MAX_SEQ, &max.into());
        }
        for (key, value) in &self.page {
            if ![SAVED_AT, EPOCH, MIN_SEQ, MAX_SEQ].contains(&key.as_str()) {
                field(key, value);
            }
        }
        out.push(b'}');
        out
    }

    /// Drops the oldest content until the page fits `max_bytes`: first what a fork took over from other threads, oldest
    /// segment first, then the thread's own oldest lines. The newest line always stays. What was dropped is marked as
    /// still to be read.
    pub fn trim_to(&mut self, max_bytes: usize) {
        let mut size = self.encode().len();
        if size <= max_bytes {
            return;
        }
        if let Some(Value::Object(inherited)) = self.page.get_mut(INHERITED)
            && let Some(Value::Array(segments)) = inherited.get_mut("segments")
            && drop_oldest(segments, size - max_bytes, 0)
        {
            // The host's cursor continues before the part that was just dropped. Without a cursor it starts at the
            // newest part again.
            inherited.remove("nextCursor");
            inherited.insert("status".into(), "pending".into());
            size = self.encode().len();
        }
        if size <= max_bytes {
            return;
        }
        // Room for the fields that change with the lines.
        const SLACK: usize = 64;
        if let Some(Value::Array(lines)) = self.page.get_mut(LINES)
            && drop_oldest(lines, size - max_bytes + SLACK, 1)
        {
            (self.meta.min_seq, self.meta.max_seq) = seq_range(lines);
            self.page.insert("hasMore".into(), true.into());
        }
        if let (Some(min), Some(Value::Array(folded))) =
            (self.meta.min_seq, self.page.get_mut("foldedTurns"))
        {
            folded.retain(|turn| turn["toSeq"].as_u64().is_none_or(|to| to >= min));
        }
    }
}

/// Removes items from the front until `excess` bytes are gone, leaving at least `keep`. True when it removed any.
fn drop_oldest(items: &mut Vec<Value>, mut excess: usize, keep: usize) -> bool {
    let mut count = 0;
    while excess > 0 && items.len() - count > keep {
        // The comma after the item goes too.
        excess = excess.saturating_sub(items[count].to_string().len() + 1);
        count += 1;
    }
    items.drain(..count);
    count > 0
}

fn seq_range(lines: &[Value]) -> (Option<u64>, Option<u64>) {
    let seqs = || {
        lines
            .iter()
            .filter_map(|line| line["seq"].as_u64())
            .filter(|seq| *seq > 0)
    };
    (seqs().min(), seqs().max())
}

/// Holds every thread page in `op` to [MAX_THREAD_PAGE_BYTES]. Runs before the write is queued, so no transaction waits
/// for JSON. Rows that are not a page stay as they are.
pub(crate) fn limit_page_sizes(op: &mut CacheWrite) {
    match op {
        CacheWrite::ReplaceBaseline { scope, payload, .. }
        | CacheWrite::ReplaceThreadPage { scope, payload, .. } => {
            if payload.len() > MAX_THREAD_PAGE_BYTES
                && classify_thread_baseline_scope(scope).is_some()
                && let Some(mut page) = SavedPage::decode(payload)
            {
                page.trim_to(MAX_THREAD_PAGE_BYTES);
                *payload = page.encode();
            }
        }
        CacheWrite::Batch(items) => items.iter_mut().for_each(limit_page_sizes),
        _ => {}
    }
}
