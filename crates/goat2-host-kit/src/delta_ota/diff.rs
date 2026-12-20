//! Linear-time rolling-hash binary delta generator emitting `G2DT` patches.

use super::format::{
    CompressionKind, DELTA_FORMAT_VERSION, DELTA_HEADER_LEN, DeltaHeader, OP_ADD, OP_COPY,
    OP_INSERT, encode_varint_u64,
};
use super::fs_guard::{read_regular_file_bounded, validate_and_plan_output};
use super::{DeltaError, DeltaLimits, DeltaStats, sha256_bytes};
use crate::durable_fs;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use std::io::Write;
use std::path::Path;

/// Rolling-hash matching window size in bytes.
const WINDOW_LEN: usize = 32;
/// Odd 64-bit multiplier for polynomial rolling hash modulo `2^64`.
const ROLL_BASE: u64 = 0x9e37_79b1_85eb_ca87;
/// Maximum open-addressed hash table slots (1M slots = 16 MiB cap).
const MAX_TABLE_SLOTS: usize = 1 << 20;
/// Minimum open-addressed hash table slots.
const MIN_TABLE_SLOTS: usize = 1024;
/// Bounded probe length guaranteeing O(1) insert/lookup even on repetitive/all-zero binaries.
const MAX_PROBES: usize = 4;
/// Maximum same-displacement gap emitted as bytewise wrapping `OP_ADD`.
const MAX_ADD_GAP_BYTES: usize = 4096;

/// Configuration for generating a binary delta patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffOptions {
    pub compression: CompressionKind,
    pub compression_level: u32,
    pub limits: DeltaLimits,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self {
            compression: CompressionKind::Zlib,
            compression_level: 6,
            limits: DeltaLimits::default(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct MatchSpan {
    target_start: usize,
    base_start: usize,
    len: usize,
}

impl MatchSpan {
    fn target_end(self) -> usize {
        self.target_start + self.len
    }

    fn base_end(self) -> usize {
        self.base_start + self.len
    }

    fn displacement(self) -> i128 {
        i128::from(self.base_start as u64) - i128::from(self.target_start as u64)
    }
}

/// Bounded open-addressed index mapping 32-byte window rolling hashes to offsets in `base`.
struct BaseIndex {
    slots: Vec<(u64, u64)>,
    mask: usize,
}

impl BaseIndex {
    fn build(base: &[u8]) -> Self {
        let windows = base.len().saturating_sub(WINDOW_LEN - 1);
        let desired_entries = (windows / 16).max(1);
        let raw_slots = desired_entries
            .saturating_mul(2)
            .clamp(MIN_TABLE_SLOTS, MAX_TABLE_SLOTS);
        let slot_count = raw_slots.next_power_of_two().min(MAX_TABLE_SLOTS);
        let mask = slot_count - 1;
        // Dynamically scale stride for very large bases so load factor stays <= 0.5.
        let max_entries = (slot_count / 2).max(1);
        let stride = (windows / max_entries).max(16);

        let mut slots = vec![(0u64, u64::MAX); slot_count];
        let mut pos = 0usize;
        while pos + WINDOW_LEN <= base.len() {
            let h = compute_window_hash(&base[pos..pos + WINDOW_LEN]);
            let start = mix_slot(h) & mask;
            for probe in 0..MAX_PROBES {
                let idx = (start + probe) & mask;
                let entry = slots[idx];
                if entry.1 == u64::MAX {
                    slots[idx] = (h, pos as u64);
                    break;
                }
                if entry.0 == h {
                    // Stop on duplicate hash to avoid saturating slots on repetitive/zero runs.
                    break;
                }
            }
            pos = pos.saturating_add(stride);
        }
        Self { slots, mask }
    }

    fn find_match(&self, base: &[u8], target_window: &[u8], hash: u64) -> Option<usize> {
        let start = mix_slot(hash) & self.mask;
        for probe in 0..MAX_PROBES {
            let idx = (start + probe) & self.mask;
            let (entry_hash, offset_u64) = self.slots[idx];
            if offset_u64 == u64::MAX {
                return None;
            }
            if entry_hash == hash {
                let offset = usize::try_from(offset_u64).ok()?;
                if offset + WINDOW_LEN <= base.len()
                    && &base[offset..offset + WINDOW_LEN] == target_window
                {
                    return Some(offset);
                }
            }
        }
        None
    }
}

/// Generates a compact `G2DT` binary delta patch transforming `base` into `target`.
pub fn generate_delta_bytes(
    base: &[u8],
    target: &[u8],
    options: &DiffOptions,
) -> Result<(Vec<u8>, DeltaStats), DeltaError> {
    let base_size = base.len() as u64;
    let target_size = target.len() as u64;
    if base_size > options.limits.max_base_bytes {
        return Err(DeltaError::LimitExceeded(format!(
            "base size {base_size} exceeds max_base_bytes {}",
            options.limits.max_base_bytes
        )));
    }
    if target_size > options.limits.max_output_bytes {
        return Err(DeltaError::LimitExceeded(format!(
            "target size {target_size} exceeds max_output_bytes {}",
            options.limits.max_output_bytes
        )));
    }

    let base_sha256 = sha256_bytes(base);
    let target_sha256 = sha256_bytes(target);

    let mut raw_ops = Vec::new();
    let mut copy_ops: u64 = 0;
    let mut add_ops: u64 = 0;
    let mut insert_ops: u64 = 0;

    if target.is_empty() {
        // Empty target: 0 ops.
    } else if base == target {
        emit_copy(&mut raw_ops, 0, target_size);
        copy_ops = 1;
    } else if base.len() < WINDOW_LEN || target.len() < WINDOW_LEN {
        emit_insert(&mut raw_ops, target);
        insert_ops = 1;
    } else {
        let matches = collect_matches(base, target);
        emit_ops_from_matches(
            base,
            target,
            &matches,
            &mut raw_ops,
            &mut copy_ops,
            &mut add_ops,
            &mut insert_ops,
        );
    }

    let op_count = copy_ops
        .checked_add(add_ops)
        .and_then(|n| n.checked_add(insert_ops))
        .ok_or_else(|| DeltaError::LimitExceeded("delta op_count overflow".into()))?;
    if op_count > options.limits.max_ops {
        return Err(DeltaError::LimitExceeded(format!(
            "generated op_count {op_count} exceeds max_ops {}",
            options.limits.max_ops
        )));
    }
    if raw_ops.len() as u64 > options.limits.max_decompressed_bytes {
        return Err(DeltaError::LimitExceeded(format!(
            "uncompressed op stream {} exceeds max_decompressed_bytes {}",
            raw_ops.len(),
            options.limits.max_decompressed_bytes
        )));
    }

    let payload = match options.compression {
        CompressionKind::None => raw_ops,
        CompressionKind::Zlib => {
            let level = Compression::new(options.compression_level.min(9));
            let mut encoder = ZlibEncoder::new(Vec::new(), level);
            encoder.write_all(&raw_ops)?;
            encoder.finish()?
        }
    };

    let patch_size = (DELTA_HEADER_LEN as u64)
        .checked_add(payload.len() as u64)
        .ok_or_else(|| DeltaError::LimitExceeded("patch size overflow".into()))?;
    if patch_size > options.limits.max_patch_bytes {
        return Err(DeltaError::LimitExceeded(format!(
            "generated patch size {patch_size} exceeds max_patch_bytes {}",
            options.limits.max_patch_bytes
        )));
    }

    let header = DeltaHeader {
        format_version: DELTA_FORMAT_VERSION,
        compression: options.compression,
        flags: 0,
        base_sha256,
        base_size,
        target_sha256,
        target_size,
        op_count,
        payload_len: payload.len() as u64,
    };

    let mut patch = Vec::with_capacity(DELTA_HEADER_LEN + payload.len());
    patch.extend_from_slice(&header.encode());
    patch.extend_from_slice(&payload);

    let stats = DeltaStats {
        base_size,
        target_size,
        patch_size,
        op_count,
        copy_ops,
        add_ops,
        insert_ops,
    };
    Ok((patch, stats))
}

/// Generates a binary delta patch from regular files `base_path` and `target_path`, writing
/// `patch_path` atomically with `0o600` permissions on Unix.
pub fn generate_delta_files(
    base_path: &Path,
    target_path: &Path,
    patch_path: &Path,
    options: &DiffOptions,
) -> Result<DeltaStats, DeltaError> {
    let _ = validate_and_plan_output(patch_path)?;
    let base = read_regular_file_bounded(base_path, options.limits.max_base_bytes, "base file")?;
    let target =
        read_regular_file_bounded(target_path, options.limits.max_output_bytes, "target file")?;
    let (patch, stats) = generate_delta_bytes(&base, &target, options)?;
    durable_fs::write_file_atomic_with_mode(patch_path, &patch, 0o600)?;
    Ok(stats)
}

fn collect_matches(base: &[u8], target: &[u8]) -> Vec<MatchSpan> {
    let index = BaseIndex::build(base);
    let pow_highest = pow_wrapping(ROLL_BASE, (WINDOW_LEN - 1) as u32);

    let mut matches: Vec<MatchSpan> = Vec::new();
    let mut last_emitted_t = 0usize;
    let mut t_pos = 0usize;
    let mut hash = compute_window_hash(&target[0..WINDOW_LEN]);

    while t_pos + WINDOW_LEN <= target.len() {
        let window = &target[t_pos..t_pos + WINDOW_LEN];
        if let Some(b_pos) = index.find_match(base, window, hash) {
            // Extend backward without overlapping previously emitted target bytes.
            let mut t_start = t_pos;
            let mut b_start = b_pos;
            while t_start > last_emitted_t
                && b_start > 0
                && target[t_start - 1] == base[b_start - 1]
            {
                t_start -= 1;
                b_start -= 1;
            }

            // Extend forward as far as bytes match.
            let mut t_end = t_pos + WINDOW_LEN;
            let mut b_end = b_pos + WINDOW_LEN;
            while t_end < target.len() && b_end < base.len() && target[t_end] == base[b_end] {
                t_end += 1;
                b_end += 1;
            }

            let span = MatchSpan {
                target_start: t_start,
                base_start: b_start,
                len: t_end - t_start,
            };
            if let Some(prev) = matches.last_mut()
                && prev.target_end() == span.target_start
                && prev.base_end() == span.base_start
            {
                prev.len += span.len;
            } else {
                matches.push(span);
            }

            last_emitted_t = t_end;
            t_pos = t_end;
            if t_pos + WINDOW_LEN <= target.len() {
                hash = compute_window_hash(&target[t_pos..t_pos + WINDOW_LEN]);
            }
            continue;
        }

        if t_pos + WINDOW_LEN < target.len() {
            let out_byte = u64::from(target[t_pos]);
            let in_byte = u64::from(target[t_pos + WINDOW_LEN]);
            hash = hash
                .wrapping_sub(out_byte.wrapping_mul(pow_highest))
                .wrapping_mul(ROLL_BASE)
                .wrapping_add(in_byte);
        }
        t_pos += 1;
    }

    matches
}

fn emit_ops_from_matches(
    base: &[u8],
    target: &[u8],
    matches: &[MatchSpan],
    raw_ops: &mut Vec<u8>,
    copy_ops: &mut u64,
    add_ops: &mut u64,
    insert_ops: &mut u64,
) {
    let mut cursor = 0usize;
    let mut prev_match: Option<MatchSpan> = None;

    for &m in matches {
        if m.target_start > cursor {
            let gap_len = m.target_start - cursor;
            let emitted_add = prev_match.is_some_and(|prev| {
                gap_len <= MAX_ADD_GAP_BYTES
                    && prev.displacement() == m.displacement()
                    && prev.base_end().checked_add(gap_len) == Some(m.base_start)
                    && m.base_start <= base.len()
            });
            if emitted_add && let Some(prev) = prev_match {
                let base_slice = &base[prev.base_end()..m.base_start];
                let target_slice = &target[cursor..m.target_start];
                emit_add(raw_ops, prev.base_end() as u64, base_slice, target_slice);
                *add_ops += 1;
            } else {
                emit_insert(raw_ops, &target[cursor..m.target_start]);
                *insert_ops += 1;
            }
        }
        emit_copy(raw_ops, m.base_start as u64, m.len as u64);
        *copy_ops += 1;
        cursor = m.target_end();
        prev_match = Some(m);
    }

    if cursor < target.len() {
        emit_insert(raw_ops, &target[cursor..]);
        *insert_ops += 1;
    }
}

fn emit_copy(out: &mut Vec<u8>, base_offset: u64, len: u64) {
    out.push(OP_COPY);
    encode_varint_u64(base_offset, out);
    encode_varint_u64(len, out);
}

fn emit_insert(out: &mut Vec<u8>, literal: &[u8]) {
    out.push(OP_INSERT);
    encode_varint_u64(literal.len() as u64, out);
    out.extend_from_slice(literal);
}

fn emit_add(out: &mut Vec<u8>, base_offset: u64, base_slice: &[u8], target_slice: &[u8]) {
    out.push(OP_ADD);
    encode_varint_u64(base_offset, out);
    encode_varint_u64(target_slice.len() as u64, out);
    for (&b, &t) in base_slice.iter().zip(target_slice.iter()) {
        out.push(t.wrapping_sub(b));
    }
}

fn compute_window_hash(window: &[u8]) -> u64 {
    let mut h = 0u64;
    for &b in window {
        h = h.wrapping_mul(ROLL_BASE).wrapping_add(u64::from(b));
    }
    h
}

fn pow_wrapping(mut base: u64, mut exp: u32) -> u64 {
    let mut acc = 1u64;
    while exp > 0 {
        if (exp & 1) != 0 {
            acc = acc.wrapping_mul(base);
        }
        base = base.wrapping_mul(base);
        exp >>= 1;
    }
    acc
}

fn mix_slot(hash: u64) -> usize {
    let mixed = (hash ^ (hash >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
    (mixed ^ (mixed >> 33)) as usize
}
