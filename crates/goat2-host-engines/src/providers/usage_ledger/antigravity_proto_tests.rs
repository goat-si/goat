//! Antigravity scanning: `gen_metadata` is read in pages (not one query per row) from borrowed
//! blobs, and the wanted-field decoder decides exactly what the full decoder decided.

use std::cell::Cell;

use rusqlite::Connection;

use super::*;

thread_local! {
    static PAGE_QUERIES: Cell<usize> = const { Cell::new(0) };
}

/// Counts one page query of `read_metadata_table` (test builds only).
pub(super) fn note_page_query() {
    PAGE_QUERIES.with(|count| count.set(count.get() + 1));
}

fn take_page_queries() -> usize {
    PAGE_QUERIES.with(|count| count.replace(0))
}

fn varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn varint_field(field: u32, value: u64, out: &mut Vec<u8>) {
    varint(u64::from(field) << 3, out);
    varint(value, out);
}

fn bytes_field(field: u32, payload: &[u8], out: &mut Vec<u8>) {
    varint((u64::from(field) << 3) | 2, out);
    varint(payload.len() as u64, out);
    out.extend_from_slice(payload);
}

fn fixed64_field(field: u32, out: &mut Vec<u8>) {
    varint((u64::from(field) << 3) | 1, out);
    out.extend_from_slice(&[7; 8]);
}

fn usage(model_enum: u64, input: u64, response_id: &str) -> Vec<u8> {
    let mut u = Vec::new();
    varint_field(1, model_enum, &mut u);
    varint_field(2, input, &mut u);
    varint_field(3, input / 2, &mut u);
    varint_field(5, 3, &mut u);
    bytes_field(7, response_id.as_bytes(), &mut u);
    varint_field(9, 4, &mut u);
    bytes_field(11, format!("k11-{response_id}").as_bytes(), &mut u);
    varint_field(13, 99, &mut u);
    u
}

fn timestamp(secs: u64) -> Vec<u8> {
    let mut t = Vec::new();
    varint_field(1, secs, &mut t);
    varint_field(2, 500, &mut t);
    t
}

/// A `gen_metadata` row with a large unused context field next to the fields the scanner reads.
fn gen_row(n: u64) -> Vec<u8> {
    let mut inner = Vec::new();
    bytes_field(2, &vec![b'c'; 4096], &mut inner);
    varint_field(3, 1018, &mut inner);
    bytes_field(4, &usage(1018, 100 + n, &format!("resp-{n}")), &mut inner);
    let mut f9 = Vec::new();
    bytes_field(4, &timestamp(1_765_000_000 + n), &mut f9);
    bytes_field(9, &f9, &mut inner);
    let mut retry = Vec::new();
    bytes_field(2, &usage(1018, 7, &format!("retry-{n}")), &mut retry);
    bytes_field(17, &retry, &mut inner);
    bytes_field(19, b"Gemini 3 Pro (High)", &mut inner);
    fixed64_field(30, &mut inner);
    let mut root = Vec::new();
    bytes_field(1, &inner, &mut root);
    bytes_field(5, &vec![b'x'; 2048], &mut root);
    root
}

/// A `steps` row with the fields the scanner reads and some it does not.
fn step_row(n: u64) -> Vec<u8> {
    let mut meta = Vec::new();
    bytes_field(1, &timestamp(1_765_000_000 + n), &mut meta);
    bytes_field(3, &vec![b's'; 512], &mut meta);
    bytes_field(8, &timestamp(1_765_000_100 + n), &mut meta);
    bytes_field(9, &usage(1026, 50 + n, &format!("step-{n}")), &mut meta);
    let mut model = Vec::new();
    varint_field(1, 1026, &mut model);
    bytes_field(4, b"unused", &mut model);
    bytes_field(12, b"claude-opus-4-6-thinking", &mut model);
    bytes_field(24, &model, &mut meta);
    let mut retry = Vec::new();
    bytes_field(2, &usage(1026, 9, &format!("step-retry-{n}")), &mut retry);
    bytes_field(28, &retry, &mut meta);
    meta
}

#[test]
fn generation_rows_are_read_in_pages_from_borrowed_blobs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("conv-paged.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE gen_metadata (idx INTEGER, data BLOB);")
            .unwrap();
        for n in 0..150u64 {
            conn.execute(
                "INSERT INTO gen_metadata (idx, data) VALUES (?1, ?2)",
                rusqlite::params![n as i64, gen_row(n)],
            )
            .unwrap();
        }
        // Rows without a usable blob are skipped, as before.
        conn.execute_batch(
            "INSERT INTO gen_metadata (idx, data) VALUES (200, NULL);
             INSERT INTO gen_metadata (idx, data) VALUES (201, 'text');
             INSERT INTO gen_metadata (idx, data) VALUES (202, x'');
             INSERT INTO gen_metadata (idx, data) VALUES (203, 42);",
        )
        .unwrap();
    }
    take_page_queries();
    let events = scan_antigravity_sqlite_db(&path, None).unwrap();
    let queries = take_page_queries();
    // Every row's primary usage and its retry.
    assert_eq!(events.len(), 300);
    assert!(
        events.iter().all(|e| e.model == "gemini-3-pro-high"),
        "{:?}",
        events[0].model
    );
    // 154 rows in pages of 64: three queries, not one per row.
    assert_eq!(queries, 3, "page queries");
}

/// The reference: the scanner's row decoder before wanted-field decoding (every field collected,
/// `gen_metadata` fields cloned for the model lookup).
fn reference_decode_row_metadata(buf: &[u8], is_step: bool) -> Option<DecodedRowMetadata> {
    let root = decode_message_fields(buf, 0)?;
    let data = if is_step {
        root
    } else {
        let inner = first_bytes(&root, 1)?;
        decode_message_fields(inner, 1)?
    };
    let model_fields = if is_step {
        first_bytes(&data, 24)
            .and_then(|b| decode_message_fields(b, 2))
            .unwrap_or_default()
    } else {
        data.clone()
    };
    let full_usage = |b: &[u8], depth: usize| -> Option<DecodedModelUsage> {
        let fields = decode_message_fields(b, depth + 1)?;
        let wanted: Vec<(u32, ProtoValue<'_>)> = fields
            .into_iter()
            .filter(|(num, _)| USAGE_FIELDS.contains(num))
            .collect();
        // Same per-field mapping as `decode_model_usage_stats`.
        let mut encoded = Vec::new();
        for (num, val) in wanted {
            match val {
                ProtoValue::Varint(v) => varint_field(num, v, &mut encoded),
                ProtoValue::Bytes(bytes) => bytes_field(num, bytes, &mut encoded),
            }
        }
        decode_model_usage_stats(&encoded, depth)
    };
    let full_timestamp = |b: &[u8], depth: usize| -> Option<DateTime<Utc>> {
        let fields = decode_message_fields(b, depth + 1)?;
        let seconds = first_varint(&fields, 1) as i64;
        if seconds <= 0 {
            return None;
        }
        let nanos = u32::try_from(first_varint(&fields, 2)).ok()?;
        if nanos >= 1_000_000_000 {
            return None;
        }
        DateTime::from_timestamp(seconds, nanos)
    };
    let primary_usage =
        first_bytes(&data, if is_step { 9 } else { 4 }).and_then(|b| full_usage(b, 2));
    let mut usages = Vec::new();
    if let Some(u) = primary_usage.clone() {
        usages.push(u);
    }
    let retry_field_num = if is_step { 28 } else { 17 };
    for (num, val) in &data {
        if *num == retry_field_num
            && let ProtoValue::Bytes(retry_bytes) = val
            && let Some(retry_fields) = decode_message_fields(retry_bytes, 2)
            && let Some(retry_usage_bytes) = first_bytes(&retry_fields, 2)
            && let Some(retry_usage) = full_usage(retry_usage_bytes, 3)
        {
            usages.push(retry_usage);
        }
    }
    let (name_a, name_b) = if is_step {
        (
            first_string(&model_fields, 12),
            first_string(&model_fields, 8),
        )
    } else {
        (
            first_string(&model_fields, 19),
            first_string(&model_fields, 21),
        )
    };
    let model = pick_best_model_name(name_a, name_b);
    let model_id_from_meta = first_varint(&model_fields, if is_step { 1 } else { 3 });
    let model_id = if model_id_from_meta > 0 {
        model_id_from_meta
    } else {
        primary_usage.as_ref().map_or(0, |u| u.model_enum)
    };
    let timestamp = if is_step {
        first_bytes(&data, 8)
            .and_then(|b| full_timestamp(b, 2))
            .or_else(|| first_bytes(&data, 1).and_then(|b| full_timestamp(b, 2)))
    } else {
        first_bytes(&data, 9)
            .and_then(|b| decode_message_fields(b, 2))
            .and_then(|f9| first_bytes(&f9, 4).and_then(|b| full_timestamp(b, 3)))
    };
    Some(DecodedRowMetadata {
        model,
        model_id,
        timestamp,
        usages,
    })
}

/// Deterministic corruptions of a valid message: truncations, flipped bytes and spliced tags.
fn mutations(valid: &[u8]) -> Vec<Vec<u8>> {
    let mut out = vec![valid.to_vec()];
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = |bound: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % bound.max(1) as u64) as usize
    };
    for _ in 0..200 {
        let mut m = valid.to_vec();
        match next(3) {
            0 => m.truncate(next(valid.len())),
            1 => {
                let at = next(m.len());
                m[at] ^= 1 << next(8);
            }
            _ => {
                let at = next(m.len());
                m.insert(at, [0x00, 0x07, 0xff, 0x0a, 0x80][next(5)]);
            }
        }
        out.push(m);
    }
    out
}

#[test]
fn wanted_field_decoding_matches_the_full_decoder_on_valid_and_corrupt_rows() {
    for (is_step, rows) in [
        (false, (0..4).map(gen_row).collect::<Vec<_>>()),
        (true, (0..4).map(step_row).collect::<Vec<_>>()),
    ] {
        for row in rows {
            for candidate in mutations(&row) {
                assert_eq!(
                    decode_row_metadata(&candidate, is_step),
                    reference_decode_row_metadata(&candidate, is_step),
                    "is_step={is_step} len={}",
                    candidate.len()
                );
                for wanted in [GEN_DATA_FIELDS, STEP_DATA_FIELDS, USAGE_FIELDS, &[1][..]] {
                    let filtered = decode_message_fields(&candidate, 0).map(|fields| {
                        fields
                            .into_iter()
                            .filter(|(num, _)| wanted.contains(num))
                            .collect::<Vec<_>>()
                    });
                    let got = decode_wanted_fields(&candidate, 0, wanted);
                    assert_eq!(format!("{got:?}"), format!("{filtered:?}"));
                }
            }
        }
    }
}

#[test]
fn wanted_field_decoding_keeps_the_field_count_limit() {
    // Varint and length-delimited fields count toward MAX_PROTO_FIELDS even when none of them is
    // wanted; fixed-width fields do not count; any field after the limit refuses the message.
    let mut message = Vec::new();
    for _ in 0..MAX_PROTO_FIELDS - 1 {
        varint_field(2, 1, &mut message);
    }
    for _ in 0..3 {
        fixed64_field(3, &mut message);
    }
    varint_field(2, 1, &mut message);
    for decoded in [
        decode_message_fields(&message, 0).map(|_| ()),
        decode_wanted_fields(&message, 0, &[1]).map(|_| ()),
    ] {
        assert_eq!(decoded, Some(()), "at the limit");
    }
    fixed64_field(3, &mut message);
    for decoded in [
        decode_message_fields(&message, 0).map(|_| ()),
        decode_wanted_fields(&message, 0, &[1]).map(|_| ()),
    ] {
        assert_eq!(decoded, None, "past the limit");
    }
}
