//! The log of a thread folder outside the store: the copy a deleted conversation is restored from.

use std::path::Path;

use crate::contract::LogLine;
use crate::line::{self, Parsed};
use crate::{Result, StoreError, log, segment};

const LOG_FILE: &str = "goat.jsonl";

/// Every line this build can read of the log in `dir`, oldest first, with its own seq and time.
/// Nothing is changed or repaired. A line that is cut short at the end is left out, as a start would.
pub fn read_copied_log(dir: &Path) -> Result<Vec<LogLine>> {
    let corrupt = |detail: String| StoreError::CorruptLog {
        thread: "a deleted conversation's copy".into(),
        detail,
    };
    let mut lines = Vec::new();
    let take = |raw: &[u8], lines: &mut Vec<LogLine>| match line::decode(raw) {
        Ok(Parsed::Event(line)) => {
            lines.push(*line);
            Ok(true)
        }
        Ok(_) => Ok(true),
        Err(detail) => Err(corrupt(detail)),
    };
    let file = log::open_read(&dir.join(LOG_FILE))?;
    let len = file.metadata()?.len();
    let (_, header_end) = log::read_header(&file, len).map_err(|e| corrupt(format!("{e:?}")))?;
    let mut hot = Vec::new();
    let mut broken = None;
    log::scan_forward(&file, header_end, len, |_, raw| -> Result<bool> {
        // Only the last line can be cut short.
        if let Some(error) = broken.take() {
            return Err(error);
        }
        broken = take(raw, &mut hot).err();
        Ok(true)
    })?;
    let hot_first = hot.first().map_or(u64::MAX, |line| line.seq);
    for segment in segment::list(dir, false)? {
        if segment.first < hot_first {
            segment::for_each_line_bounded(&segment, None, None, corrupt, |raw| {
                take(raw, &mut lines)
            })?;
        }
    }
    lines.append(&mut hot);
    Ok(lines)
}
