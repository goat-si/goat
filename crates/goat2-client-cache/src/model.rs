use crate::error::CacheError;

/// Most deltas one `AppendDeltas` may carry, ops one `Batch` may hold, and payload bytes one transaction may
/// write. They keep every writer transaction short (p99 <= 20 ms) so a drain fits the background budget.
pub const MAX_DELTAS_PER_APPEND: usize = 256;
pub const MAX_OPS_PER_BATCH: usize = 1024;
pub const MAX_PAYLOAD_BYTES_PER_WRITE: usize = 8 * 1024 * 1024;

/// Whether a write may still be admitted while the app resigns active (`Quiescing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteClass {
    /// Still admitted while quiescing (bounded; drained or interrupted by `quiesce_and_close`).
    Essential,
    /// Rejected from `pause_writes` on (cache fills, prefetch results).
    Optional,
}

/// Whether a read may still be admitted while the app resigns active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadClass {
    Required,
    /// Rejected from `pause_writes` on and interrupted at once by `quiesce_and_close`.
    Speculative,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delta {
    pub seq: u64,
    pub payload: Vec<u8>,
}

/// One cache write. Each runs in one `BEGIN IMMEDIATE` transaction: it commits whole or not at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CacheWrite {
    /// Replace the scope's baseline: deltas are dropped and the cursor becomes `seq`.
    ReplaceBaseline {
        scope: String,
        seq: u64,
        payload: Vec<u8>,
    },
    /// Append deltas `expected_cursor + 1 ..`; refused without change when the stored cursor differs or a seq skips.
    AppendDeltas {
        scope: String,
        expected_cursor: u64,
        deltas: Vec<Delta>,
    },
    RemoveScope {
        scope: String,
    },
    /// Several writes in one transaction.
    Batch(Vec<CacheWrite>),
}

impl CacheWrite {
    pub(crate) fn validate(&self) -> Result<(), CacheError> {
        let mut bytes = 0usize;
        let mut ops = 0usize;
        self.measure(&mut bytes, &mut ops, 0)?;
        if bytes > MAX_PAYLOAD_BYTES_PER_WRITE {
            return Err(CacheError::InvalidInput(format!(
                "{bytes} payload bytes in one write (max {MAX_PAYLOAD_BYTES_PER_WRITE})"
            )));
        }
        if ops > MAX_OPS_PER_BATCH {
            return Err(CacheError::InvalidInput(format!(
                "{ops} ops in one write (max {MAX_OPS_PER_BATCH})"
            )));
        }
        Ok(())
    }

    fn measure(&self, bytes: &mut usize, ops: &mut usize, depth: usize) -> Result<(), CacheError> {
        *ops += 1;
        match self {
            CacheWrite::ReplaceBaseline {
                scope,
                seq,
                payload,
            } => {
                check_scope(scope)?;
                check_seq(*seq)?;
                *bytes = bytes.saturating_add(payload.len());
            }
            CacheWrite::AppendDeltas {
                scope,
                expected_cursor,
                deltas,
            } => {
                check_scope(scope)?;
                check_seq(*expected_cursor)?;
                if deltas.len() > MAX_DELTAS_PER_APPEND {
                    return Err(CacheError::InvalidInput(format!(
                        "{} deltas in one append (max {MAX_DELTAS_PER_APPEND})",
                        deltas.len()
                    )));
                }
                for d in deltas {
                    check_seq(d.seq)?;
                    *bytes = bytes.saturating_add(d.payload.len());
                }
            }
            CacheWrite::RemoveScope { scope } => check_scope(scope)?,
            CacheWrite::Batch(items) => {
                if depth > 0 {
                    return Err(CacheError::InvalidInput("nested batch".into()));
                }
                for item in items {
                    item.measure(bytes, ops, depth + 1)?;
                }
            }
        }
        Ok(())
    }
}

fn check_scope(scope: &str) -> Result<(), CacheError> {
    if scope.is_empty() {
        return Err(CacheError::InvalidInput("empty scope".into()));
    }
    Ok(())
}

fn check_seq(seq: u64) -> Result<(), CacheError> {
    if seq > i64::MAX as u64 {
        return Err(CacheError::InvalidInput(format!(
            "seq {seq} exceeds i64::MAX"
        )));
    }
    Ok(())
}

/// A scope read in one read transaction: baseline, every delta after it, and the cursor, from one snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopeSnapshot {
    pub scope: String,
    pub baseline_seq: u64,
    pub baseline: Vec<u8>,
    pub deltas: Vec<Delta>,
    pub cursor_seq: u64,
    /// Generation of the write that last changed the scope.
    pub generation: u64,
}

/// A read result and the lifecycle generation it was admitted under. A result whose generation is older than
/// `ClientCache::generation()` is a late completion from before a resume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamped<T> {
    pub generation: u64,
    pub value: T,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteReceipt {
    pub generation: u64,
    /// Time from `BEGIN IMMEDIATE` returning to `COMMIT` returning.
    pub tx_micros: u64,
}

/// A scope whose stored cursor is not `baseline_seq + contiguous deltas` (or deltas without a scope row).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsistencyViolation {
    pub scope: String,
    pub detail: String,
}
