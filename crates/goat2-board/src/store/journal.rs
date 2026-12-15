//! Journal framing and recovery for board records.

use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{BoardError, BoardResult, ReadOnlyReason};

/// The first line of a journal identifies its history and compaction generation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalHeader {
    pub v: u64,
    pub kind: String,
    pub journal_id: String,
    pub epoch: goat2_contracts::BoardEpoch,
    pub base_pos: u64,
    pub retained_from_seq: u64,
    /// The owner's trust partition, fixed when the board is created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition: Option<goat2_contracts::BoardTrustPartition>,
    /// When board events wake the owner (internal; not the parent link's wire policy).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake: Option<crate::wake::BoardEffectiveWakePolicy>,
}

/// A verified record and its byte location in the journal.
#[derive(Debug)]
pub struct JournalRecord {
    pub value: Value,
    pub offset: u64,
    pub end_offset: u64,
}

/// The valid prefix of a journal, including any read-only failure.
#[derive(Debug)]
pub struct Recovery {
    pub header: JournalHeader,
    pub records: Vec<JournalRecord>,
    pub read_only: Option<ReadOnlyReason>,
}

fn parse_record(bytes: &[u8], expected_pos: u64) -> Result<Value, ReadOnlyReason> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| ReadOnlyReason::CorruptJournal { pos: expected_pos })?;
    match value.get("v").and_then(Value::as_u64) {
        Some(v) if v > 1 => return Err(ReadOnlyReason::FutureFormat),
        Some(1) => {}
        _ => return Err(ReadOnlyReason::CorruptJournal { pos: expected_pos }),
    }
    if value.get("pos").and_then(Value::as_u64) != Some(expected_pos) {
        return Err(ReadOnlyReason::CorruptJournal { pos: expected_pos });
    }
    Ok(value)
}

/// Append a fully serialized line and sync it before returning.
pub fn append(file: &mut File, value: &impl Serialize) -> BoardResult<u64> {
    let bytes = serde_json::to_vec(value).map_err(|e| BoardError::Io(e.to_string()))?;
    file.seek(SeekFrom::End(0))?;
    file.write_all(&bytes)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(file.stream_position()?)
}

/// Sync a directory after changing its entries, where supported.
pub fn sync_dir(path: &Path) -> BoardResult<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Open a journal, retaining a valid prefix and repairing only an incomplete final fragment.
pub fn recover(path: &Path) -> BoardResult<Recovery> {
    recover_after(path, None, true)
}

/// Read the valid prefix without changing the file: an unterminated final line is read if it is a
/// complete record and ignored otherwise. Used when the board opens read-only.
pub fn recover_without_repair(path: &Path) -> BoardResult<Recovery> {
    recover_after(path, None, false)
}

/// Recover from a verified snapshot's byte offset and next journal position.
///
/// The caller must verify the snapshot digest before using its offset. The
/// journal identity is checked before any repair is attempted.
pub fn recover_tail(
    path: &Path,
    journal_id: &str,
    offset: u64,
    next_pos: u64,
) -> BoardResult<Recovery> {
    recover_after(path, Some((journal_id, offset, next_pos)), true)
}

fn recover_after(
    path: &Path,
    tail: Option<(&str, u64, u64)>,
    repair: bool,
) -> BoardResult<Recovery> {
    let mut file = OpenOptions::new().read(true).write(repair).open(path)?;
    let mut reader = BufReader::new(file.try_clone()?);
    let mut line = Vec::new();
    if reader.read_until(b'\n', &mut line)? == 0 || !line.ends_with(b"\n") {
        return Err(BoardError::ReadOnly(ReadOnlyReason::CorruptJournal {
            pos: 0,
        }));
    }
    let raw_header: Value = serde_json::from_slice(&line)
        .map_err(|_| BoardError::ReadOnly(ReadOnlyReason::CorruptJournal { pos: 0 }))?;
    if raw_header
        .get("v")
        .and_then(Value::as_u64)
        .is_some_and(|v| v > 1)
    {
        return Err(BoardError::ReadOnly(ReadOnlyReason::FutureFormat));
    }
    let header: JournalHeader = serde_json::from_value(raw_header)
        .map_err(|_| BoardError::ReadOnly(ReadOnlyReason::CorruptJournal { pos: 0 }))?;
    if header.v != 1 || header.kind != "header" {
        return Err(BoardError::ReadOnly(ReadOnlyReason::CorruptJournal {
            pos: 0,
        }));
    }
    let header_end = line.len() as u64;
    let (mut offset, mut expected) = if let Some((journal_id, offset, next_pos)) = tail {
        if journal_id != header.journal_id
            || offset < header_end
            || offset > file.metadata()?.len()
            || next_pos < header.base_pos
        {
            return Err(BoardError::ReadOnly(ReadOnlyReason::SnapshotCorrupt));
        }
        reader.seek(SeekFrom::Start(offset - 1))?;
        let mut previous = [0];
        reader.read_exact(&mut previous)?;
        if previous[0] != b'\n' {
            return Err(BoardError::ReadOnly(ReadOnlyReason::SnapshotCorrupt));
        }
        reader.seek(SeekFrom::Start(offset))?;
        (offset, next_pos)
    } else {
        (header_end, header.base_pos)
    };
    let mut records = Vec::new();
    let mut read_only = None;
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let terminated = line.ends_with(b"\n");
        let parsed = parse_record(&line, expected);
        if !terminated && !repair {
            if parsed.is_err() {
                if matches!(parsed, Err(ReadOnlyReason::FutureFormat)) {
                    read_only = Some(ReadOnlyReason::FutureFormat);
                }
                break;
            }
        } else if !terminated {
            match &parsed {
                Ok(_) => {
                    file.seek(SeekFrom::End(0))?;
                    file.write_all(b"\n")?;
                    file.sync_all()?;
                    line.push(b'\n');
                }
                Err(ReadOnlyReason::FutureFormat) => {
                    read_only = Some(ReadOnlyReason::FutureFormat);
                    break;
                }
                Err(_) if serde_json::from_slice::<Value>(&line).is_err() => {
                    let digest = format!("{:x}", Sha256::digest(&line));
                    let backup = path.with_file_name(format!("board.jsonl.torn-{}", &digest[..16]));
                    if !backup.exists() {
                        let mut out = OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .open(&backup)?;
                        out.write_all(&line)?;
                        out.sync_all()?;
                        sync_dir(
                            path.parent()
                                .ok_or_else(|| BoardError::Io("journal has no parent".into()))?,
                        )?;
                    } else {
                        let mut existing = Vec::new();
                        File::open(&backup)?.read_to_end(&mut existing)?;
                        if existing != line {
                            return Err(BoardError::Io("torn backup differs".into()));
                        }
                    }
                    file.set_len(offset)?;
                    file.sync_all()?;
                    break;
                }
                Err(reason) => {
                    read_only = Some(reason.clone());
                    break;
                }
            }
        }
        match parsed {
            Ok(value) => {
                let end_offset = offset + line.len() as u64;
                records.push(JournalRecord {
                    value,
                    offset,
                    end_offset,
                });
                offset = end_offset;
                expected += 1;
            }
            Err(reason) => {
                read_only = Some(reason);
                break;
            }
        }
    }
    Ok(Recovery {
        header,
        records,
        read_only,
    })
}

/// Replace a derived file after syncing its contents and parent directory.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> BoardResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| BoardError::Io("file has no parent".into()))?;
    let tmp = path.with_extension("json.next");
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(tmp, path)?;
    sync_dir(parent)
}
