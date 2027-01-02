// Parity-Pair: packages/goat2-client/src/threadSync.ts
//! UTF-16 addressed text and the thread cursor.
//!
//! Wire offsets of a `text_append` count UTF-16 code units (JavaScript `string.length`,
//! `goat2_contracts::text::utf16_len`), while Rust holds UTF-8. [Utf16Text] keeps a stream slice
//! `{ base, text }` like `StreamBuffer` in `packages/goat2-client/src/threadSync.ts`, plus sparse
//! marks from UTF-16 offsets to byte offsets, so finding an offset in a 64K-unit command tail scans
//! at most [MARK_STRIDE] units instead of the whole text.
//!
//! Inputs are Rust strings, so text is always well formed: an offset may still land between the two
//! halves of a surrogate pair, and every lookup reports that instead of slicing through a character.

/// UTF-16 units between two marks.
pub const MARK_STRIDE: u64 = 512;
/// Dropped front bytes kept in the buffer before it is compacted (amortizes tail trimming).
const COMPACT_MIN_BYTES: usize = 16 * 1024;

/// The UTF-16 length of `text` (JavaScript `text.length`).
pub fn utf16_len(text: &str) -> u64 {
    text.encode_utf16().count() as u64
}

/// The byte index where UTF-16 unit `unit` of `text` starts, or `None` when it falls between the two
/// halves of a surrogate pair or past the end. `unit == utf16_len(text)` gives `text.len()`.
pub fn byte_at_unit(text: &str, unit: u64) -> Option<usize> {
    let mut at = 0u64;
    for (byte, c) in text.char_indices() {
        if at == unit {
            return Some(byte);
        }
        at += c.len_utf16() as u64;
        if at > unit {
            return None;
        }
    }
    (at == unit).then_some(text.len())
}

/// Where a UTF-16 offset falls in a [Utf16Text].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Located {
    /// Byte index in [Utf16Text::as_str] of the character that starts at, or contains, the offset.
    pub byte: usize,
    /// True when the offset is the second half of a surrogate pair (`byte` is the pair's start).
    pub mid_pair: bool,
}

#[derive(Clone, Copy, Debug)]
struct Mark {
    /// Stream offset (UTF-16 units from the start of the whole stream).
    unit: u64,
    /// Byte index in `Utf16Text::buf`.
    byte: usize,
}

/// A stream slice that starts at UTF-16 offset `base`, held as UTF-8 with sparse offset marks.
#[derive(Clone, Debug, Default)]
pub struct Utf16Text {
    buf: String,
    /// Bytes of `buf` dropped from the front and not yet compacted away.
    start: usize,
    base: u64,
    units: u64,
    /// Ascending; every mark is at a character boundary at or after `start`.
    marks: Vec<Mark>,
    /// Units pushed since the last mark.
    since_mark: u64,
}

impl Utf16Text {
    /// A slice holding `text` from stream offset `base`.
    pub fn new(base: u64, text: &str) -> Self {
        let mut held = Self {
            base,
            ..Self::default()
        };
        held.push_str(text);
        held
    }

    /// UTF-16 units dropped before the held text.
    pub fn base(&self) -> u64 {
        self.base
    }

    /// UTF-16 length of the held text.
    pub fn len_utf16(&self) -> u64 {
        self.units
    }

    /// Stream offset just past the held text (`base + len`), saturating on `u64` overflow.
    pub fn end(&self) -> u64 {
        self.base.saturating_add(self.units)
    }

    /// Checked stream offset just past the held text (`None` on `u64` overflow).
    pub fn checked_end(&self) -> Option<u64> {
        self.base.checked_add(self.units)
    }

    /// True when no text is held.
    pub fn is_empty(&self) -> bool {
        self.units == 0
    }

    /// The held text.
    pub fn as_str(&self) -> &str {
        &self.buf[self.start..]
    }

    /// Append `text` at the end.
    pub fn push_str(&mut self, text: &str) {
        let mut unit = self.end();
        let mut since = self.since_mark;
        let offset = self.buf.len();
        let mut added = 0u64;
        for (byte, c) in text.char_indices() {
            if since >= MARK_STRIDE {
                self.marks.push(Mark {
                    unit,
                    byte: offset + byte,
                });
                since = 0;
            }
            let n = c.len_utf16() as u64;
            unit = unit.saturating_add(n);
            added = added.saturating_add(n);
            since = since.saturating_add(n);
        }
        self.buf.push_str(text);
        self.units = self.units.saturating_add(added);
        self.since_mark = since;
    }

    /// Where stream offset `unit` falls, for `base <= unit <= end`; `None` outside the held slice.
    pub fn locate(&self, unit: u64) -> Option<Located> {
        self.locate_in_buf(unit).map(|at| Located {
            byte: at.byte - self.start,
            mid_pair: at.mid_pair,
        })
    }

    /// [Self::locate] with `byte` indexing the whole buffer (dropped front included).
    fn locate_in_buf(&self, unit: u64) -> Option<Located> {
        if unit < self.base || unit > self.end() {
            return None;
        }
        let idx = self.marks.partition_point(|m| m.unit <= unit);
        let (mut at, from) = match idx.checked_sub(1).map(|i| self.marks[i]) {
            Some(mark) => (mark.unit, mark.byte),
            None => (self.base, self.start),
        };
        for (byte, c) in self.buf[from..].char_indices() {
            if at == unit {
                return Some(Located {
                    byte: from + byte,
                    mid_pair: false,
                });
            }
            let n = c.len_utf16() as u64;
            if at.saturating_add(n) > unit {
                return Some(Located {
                    byte: from + byte,
                    mid_pair: true,
                });
            }
            at = at.saturating_add(n);
        }
        Some(Located {
            byte: self.buf.len(),
            mid_pair: false,
        })
    }

    /// The UTF-16 units of the held text from stream offset `unit` on (empty outside the slice).
    pub(crate) fn units_from(&self, unit: u64) -> impl Iterator<Item = u16> + '_ {
        let (byte, skip) = match self.locate_in_buf(unit) {
            Some(at) => (at.byte, usize::from(at.mid_pair)),
            None => (self.buf.len(), 0),
        };
        self.buf[byte..].encode_utf16().skip(skip)
    }

    /// Keep the last `max` UTF-16 units without splitting a surrogate pair (`keepTail` in
    /// threadSync.ts: a cut on a low surrogate moves one unit later). Returns true when text was dropped.
    ///
    /// Computes the drop count relative to `self.units` (never subtracting from a saturated `end()`)
    /// so trimming stays exact even if `base + units` would exceed `u64::MAX`.
    pub fn keep_tail(&mut self, max: u64) -> bool {
        if self.units <= max {
            return false;
        }
        let drop_units = self.units - max;
        let Some(at) = self.locate_relative_in_buf(drop_units) else {
            return false;
        };
        let (byte, actual_drop) = if at.mid_pair {
            let width = self.buf[at.byte..].chars().next().map_or(0, char::len_utf8);
            (at.byte + width, drop_units.saturating_add(1))
        } else {
            (at.byte, drop_units)
        };
        self.drop_front_relative(byte, actual_drop);
        true
    }

    fn locate_relative_in_buf(&self, rel_unit: u64) -> Option<Located> {
        if rel_unit > self.units {
            return None;
        }
        if let Some(target) = self.base.checked_add(rel_unit)
            && self.checked_end().is_some()
        {
            return self.locate_in_buf(target);
        }
        let mut at = 0u64;
        for (byte, c) in self.buf[self.start..].char_indices() {
            if at == rel_unit {
                return Some(Located {
                    byte: self.start + byte,
                    mid_pair: false,
                });
            }
            let n = c.len_utf16() as u64;
            if at.saturating_add(n) > rel_unit {
                return Some(Located {
                    byte: self.start + byte,
                    mid_pair: true,
                });
            }
            at = at.saturating_add(n);
        }
        Some(Located {
            byte: self.buf.len(),
            mid_pair: false,
        })
    }

    fn drop_front_relative(&mut self, byte: usize, dropped_units: u64) {
        self.units = self.units.saturating_sub(dropped_units);
        self.base = self.base.saturating_add(dropped_units);
        self.start = byte;
        let keep = self.marks.partition_point(|m| m.byte < byte);
        self.marks.drain(..keep);
        if self.start >= COMPACT_MIN_BYTES && self.start * 2 >= self.buf.len() {
            self.buf.drain(..self.start);
            for mark in &mut self.marks {
                mark.byte -= self.start;
            }
            self.start = 0;
        }
    }

    /// Memory pressure: drops the bytes already cut from the front (normally kept until they are at least
    /// `COMPACT_MIN_BYTES` and half the buffer) and releases spare capacity. The text and its offsets do not change.
    pub(crate) fn shrink_to_fit(&mut self) {
        if self.start > 0 {
            self.buf.drain(..self.start);
            for mark in &mut self.marks {
                mark.byte -= self.start;
            }
            self.start = 0;
        }
        self.buf.shrink_to_fit();
        self.marks.shrink_to_fit();
    }
}

impl PartialEq for Utf16Text {
    fn eq(&self, other: &Self) -> bool {
        self.base == other.base && self.as_str() == other.as_str()
    }
}

impl Eq for Utf16Text {}

/// A thread's log position (`ThreadCursor` in the contracts): a new `epoch` means the host's log was
/// rewritten, so everything held for that thread is stale.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ThreadCursor {
    pub epoch: String,
    pub seq: u64,
}

/// Persisted `(sequence, eventLogId)` resume cursor for backup-restore-safe WS and HTTP snapshot
/// resumption.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventLogCursor {
    pub sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_log_id: Option<String>,
}

impl EventLogCursor {
    pub fn new(sequence: u64, event_log_id: Option<String>) -> Self {
        let event_log_id = event_log_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty());
        Self {
            sequence,
            event_log_id,
        }
    }

    /// Encode query parameters (`resumeFrom` and optional `eventLogId`) for HTTP snapshot resume.
    pub fn to_http_query_params(&self) -> Vec<(&'static str, String)> {
        let mut params = vec![("resumeFrom", self.sequence.to_string())];
        if let Some(id) = self.event_log_id.as_deref() {
            params.push(("eventLogId", id.to_owned()));
        }
        params
    }

    /// Attach `eventLogId` to a WS subscribe JSON frame object when present.
    pub fn apply_to_subscribe_object(&self, obj: &mut serde_json::Map<String, serde_json::Value>) {
        if let Some(id) = self.event_log_id.as_deref() {
            obj.insert(
                "eventLogId".to_owned(),
                serde_json::Value::String(id.to_owned()),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrink_to_fit_drops_cut_bytes_and_keeps_every_offset() {
        let mut text = Utf16Text::new(0, &"ab😀c".repeat(2_000));
        for _ in 0..50 {
            text.push_str("tail😀");
        }
        // A small cut stays below the compaction threshold, so its bytes are still held.
        assert!(text.keep_tail(text.len_utf16() - 300));
        assert!(text.start > 0);
        let (base, units, as_str) = (text.base(), text.len_utf16(), text.as_str().to_owned());
        let probes: Vec<Option<Located>> = (base..base + units)
            .step_by(7)
            .map(|u| text.locate(u))
            .collect();
        text.shrink_to_fit();
        assert_eq!(text.start, 0);
        assert_eq!(text.buf.len(), text.buf.capacity());
        assert_eq!(
            (text.base(), text.len_utf16(), text.as_str()),
            (base, units, as_str.as_str())
        );
        let after: Vec<Option<Located>> = (base..base + units)
            .step_by(7)
            .map(|u| text.locate(u))
            .collect();
        assert_eq!(after, probes);
        text.push_str("more");
        assert!(text.as_str().ends_with("tail😀more"));
    }

    #[test]
    fn byte_at_unit_refuses_mid_pair_and_past_end() {
        let s = "a😀b";
        assert_eq!(byte_at_unit(s, 0), Some(0));
        assert_eq!(byte_at_unit(s, 1), Some(1));
        assert_eq!(byte_at_unit(s, 2), None);
        assert_eq!(byte_at_unit(s, 3), Some(5));
        assert_eq!(byte_at_unit(s, 4), Some(6));
        assert_eq!(byte_at_unit(s, 5), None);
    }

    #[test]
    fn keep_tail_moves_past_a_split_pair() {
        let mut t = Utf16Text::new(0, "a😀bc");
        assert!(t.keep_tail(3));
        assert_eq!((t.base(), t.as_str()), (3, "bc"));
        assert!(!t.keep_tail(3));
    }

    #[test]
    fn cards_event_log_cursor_persists_across_reconnect_and_clears_on_reset() {
        use crate::rpc::{RpcMultiplexer as Mux, StreamTopic};
        let (mut m, id) = (Mux::with_defaults(), "0123456789abcdef");
        let q = EventLogCursor::new(12, Some(id.into())).to_http_query_params();
        assert_eq!(q, [("resumeFrom", "12".into()), ("eventLogId", id.into())]);
        let a1 = m.attach_socket("e", "s1").unwrap().attachment_epoch;
        let st = StreamTopic {
            environment_id: "e".into(),
            topic: "subscribe_cards".into(),
            cursor: None,
        };
        let sub = m.subscribe("sc", "s1", a1, st, None).unwrap();
        let cid = sub.subscription_id.unwrap();
        let cu = format!(
            r#"{{"type":"cards_caught_up","subId":"{cid}","cursor":{{"epoch":"e1","cardSeq":12}},"eventLogId":"{id}"}}"#
        );
        m.handle_ingress_frame("e", "s1", a1, &cu).unwrap();
        m.on_socket_closed("e", "s1", a1, None).unwrap();
        let re = |m: &mut Mux, s, a| {
            let mut v = m.replay_subscriptions_for_environment("e", s, a).unwrap();
            v.pop().unwrap()
        };
        let a2 = m.attach_socket("e", "s2").unwrap().attachment_epoch;
        let f = re(&mut m, "s2", a2);
        let v: serde_json::Value = serde_json::from_str(&f.payload_json).unwrap();
        assert_eq!(v["eventLogId"], id);
        assert_eq!(v["after"]["cardSeq"], 12);
        let c2 = f.subscription_id.unwrap();
        let rs = format!(r#"{{"type":"cards_reset","subId":"{c2}","reason":"epoch_changed"}}"#);
        m.handle_ingress_frame("e", "s2", a2, &rs).unwrap();
        m.on_socket_closed("e", "s2", a2, None).unwrap();
        let a3 = m.attach_socket("e", "s3").unwrap().attachment_epoch;
        let f2 = re(&mut m, "s3", a3);
        let v2: serde_json::Value = serde_json::from_str(&f2.payload_json).unwrap();
        assert!(v2["after"].is_null() && v2.get("eventLogId").is_none());
    }
}
