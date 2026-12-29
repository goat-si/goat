use super::*;

/// What a one-shot trim of the whole output keeps (v1 BoundedTerminalHistory.test.ts retainedHistory).
fn retained(text: &[u8], max_lines: usize, max_bytes: usize) -> Vec<u8> {
    let terminated = text.last() == Some(&b'\n');
    let mut lines: Vec<&[u8]> = text.split(|&b| b == b'\n').collect();
    if terminated {
        lines.pop();
    }
    let tail = lines[lines.len().saturating_sub(max_lines)..].join(&b'\n');
    let tail_len = tail.len() + usize::from(terminated);
    let mut start = (text.len() - tail_len).max(text.len().saturating_sub(max_bytes));
    if max_lines == 0 || max_bytes == 0 {
        return text[start..].to_vec();
    }
    // Skip the rest of a character whose first bytes fell before the cut.
    let skip_partial = |mut s: usize| {
        let mut lead = s;
        while lead > 0 && s - lead < 3 && is_continuation(text[lead - 1]) {
            lead -= 1;
        }
        if lead > 0 && !is_continuation(text[lead - 1]) {
            let end = (lead - 1 + utf8_len(text[lead - 1])).min(text.len());
            while s < end && is_continuation(text[s]) {
                s += 1;
            }
        }
        s
    };
    start = skip_partial(start);
    let mut state = sequence_state_after(SEQUENCE_GROUND, &text[..start]);
    if state != SEQUENCE_GROUND {
        while state != SEQUENCE_GROUND && start < text.len() {
            state = next_sequence_state(state, text[start]);
            start += 1;
        }
        start = skip_partial(start);
    }
    text[start..].to_vec()
}

#[test]
fn preserves_line_and_byte_limits_across_arbitrary_chunks_unicode_ansi_and_clear() {
    let mut seed: u32 = 0x2026_0904;
    let fragments: [&[u8]; 18] = [
        b"",
        b"a",
        b"\n",
        b"\n\n",
        b"\r",
        b"\r\n",
        "café".as_bytes(),
        "名".as_bytes(),
        "🚀".as_bytes(),
        b"\x1b[31m",
        b"\x1b[0m",
        b"\x1b]8;;url\x07",
        b"\x1b]0;",
        b"\x1bP",
        b"\x07",
        b"\x1b\\",
        &[0xf0, 0x9f],
        &[0x9a, 0x80],
    ];
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        fragments[(seed % fragments.len() as u32) as usize]
    };
    for max_bytes in [0, 3, 8, 64, usize::MAX] {
        for max_lines in [0, 1, 3, 5, 5_000] {
            let mut full = b"before\ninitial\n".to_vec();
            let mut history = BoundedHistory::new(max_lines, max_bytes);
            history.append(&full);
            assert_eq!(history.value(), retained(&full, max_lines, max_bytes));
            for step in 0..300 {
                if step % 73 == 0 {
                    history.clear();
                    full.clear();
                    assert!(history.value().is_empty());
                }
                let mut chunk = next().to_vec();
                chunk.extend_from_slice(next());
                history.append(&chunk);
                full.extend_from_slice(&chunk);
                assert_eq!(
                    history.value(),
                    retained(&full, max_lines, max_bytes),
                    "max_lines {max_lines} max_bytes {max_bytes} step {step} chunk {chunk:?} tail {:?}",
                    &full[full.len().saturating_sub(24)..]
                );
                assert!(history.len() <= max_bytes.max(1));
            }
        }
    }
}

#[test]
fn does_not_retain_the_tail_of_a_control_sequence_whose_introducer_was_trimmed() {
    for (text, max_bytes, kept) in [
        ("prefix\x1b[31mOK", 6, "OK"),
        ("prefix\x1b]0;HIDDEN\x07OK", 10, "OK"),
        ("prefix\x1b]0;🙂HIDDEN\x07OK", 9, "OK"),
        // libghostty leaves every string but OSC at the emoji's second byte, so HELLO was visible.
        ("prefix\x1bP🙂HELLO\x1b\\OK", 9, "HELLO\x1b\\OK"),
    ] {
        let mut history = BoundedHistory::new(5_000, max_bytes);
        history.append(text.as_bytes());
        assert_eq!(
            String::from_utf8(history.value()).unwrap(),
            kept,
            "{text:?}"
        );
    }
}

#[test]
fn bounds_long_partial_lines_and_joins_characters_split_across_appends() {
    let max_bytes = 65_539;
    let mut history = BoundedHistory::new(5_000, max_bytes);
    let mut full = Vec::new();
    let rocket = "🚀".as_bytes();
    let writes: Vec<Vec<u8>> = vec![
        [
            &b"a".repeat(16_383)[..],
            "😀".as_bytes(),
            &b"b".repeat(70_000),
        ]
        .concat(),
        [&b"\r"[..], &b"c".repeat(70_000), &rocket[..2]].concat(),
        [&rocket[2..], &b"d".repeat(100)].concat(),
        ["\u{feff}".as_bytes(), "名".repeat(30_000).as_bytes()].concat(),
    ];
    for write in writes {
        history.append(&write);
        full.extend_from_slice(&write);
        assert_eq!(history.value(), retained(&full, 5_000, max_bytes));
        assert!(history.len() <= max_bytes);
    }
    assert!(std::str::from_utf8(&history.value()).is_ok());
}

#[test]
fn reads_follow_a_cursor_report_gaps_and_wait_for_split_characters() {
    let mut history = BoundedHistory::new(3, 1_000);
    history.append(b"one\ntwo\n");
    let first = history.read(None, 64 * 1024, false);
    assert_eq!(
        (first.data.as_slice(), first.gap, first.eof),
        (&b"one\ntwo\n"[..], false, true)
    );
    history.append(b"three\nfour\n");
    let after = history.read(Some(first.position), 64 * 1024, false);
    assert_eq!(
        (after.data.as_slice(), after.gap),
        (&b"three\nfour\n"[..], false)
    );
    // "one\n" was dropped by the 3-line limit: an old cursor sees the gap.
    let stale = history.read(Some(0), 64 * 1024, false);
    assert_eq!(
        (stale.data.as_slice(), stale.gap, stale.retained_start),
        (&b"two\nthree\nfour\n"[..], true, 4)
    );
    // Half a character waits for the rest unless the terminal finished.
    let p = history.position();
    history.append(&"名".as_bytes()[..2]);
    let held = history.read(Some(p), 64, false);
    assert_eq!((held.data.len(), held.position, held.eof), (0, p, false));
    assert_eq!(history.read(Some(p), 64, true).data.len(), 2);
    history.append(&"名".as_bytes()[2..]);
    assert_eq!(history.read(Some(p), 64, false).data, "名".as_bytes());
    // A small limit never splits a character, and a cursor inside one moves past it.
    let mut wide = BoundedHistory::new(10, 1_000);
    wide.append("名名".as_bytes());
    let part = wide.read(None, 4, false);
    assert_eq!((part.data.as_slice(), part.position), ("名".as_bytes(), 3));
    let inside = wide.read(Some(1), 64, false);
    assert_eq!(
        (inside.data.as_slice(), inside.gap),
        ("名".as_bytes(), true)
    );
    // An unlimited read never overflows, and stray continuation bytes are output of their own.
    let mut plain = BoundedHistory::new(10, 1_000);
    plain.append(b"abc");
    assert_eq!(plain.read(Some(1), usize::MAX, true).data, b"bc");
    let mut stray = BoundedHistory::new(10, 1_000);
    stray.append(&[0x80, b'A', 0x80, 0x80]);
    let all = stray.read(None, usize::MAX, false);
    assert_eq!(
        (all.data.as_slice(), all.gap),
        (&[0x80, b'A', 0x80, 0x80][..], false)
    );
    assert_eq!(stray.read(Some(2), 1, false).data, [0x80]);
}

/// A long colored log, as a dev server or a build prints it: timestamps, levels, paths, numbers.
fn synthetic_ansi_log(target: usize) -> Vec<u8> {
    use std::io::Write as _;
    let levels = [
        ("\x1b[32m", "INFO "),
        ("\x1b[33m", "WARN "),
        ("\x1b[36m", "DEBUG"),
    ];
    let mut out = Vec::with_capacity(target + 256);
    let mut i: u64 = 0;
    while out.len() < target {
        let (color, level) = levels[(i % 7 % 3) as usize];
        write!(
            out,
            "\x1b[2m2026-12-11T09:{:02}:{:02}.{:03}Z\x1b[0m {color}{level}\x1b[0m worker-{} GET /api/v1/threads/thr_{}/events?after={} -> \x1b[1m200\x1b[0m {}ms ✓\r\n",
            (i / 60_000) % 60,
            (i / 1_000) % 60,
            i % 1_000,
            i % 8,
            1_000 + i % 97,
            i * 17,
            3 + i % 41
        )
        .unwrap();
        i += 1;
    }
    out
}

/// Everything a reader can observe, compared between a history and its resident twin.
fn assert_same(suspended: &mut BoundedHistory, resident: &mut BoundedHistory, at: &str) {
    assert_eq!(suspended.position(), resident.position(), "{at}");
    assert_eq!(
        suspended.retained_start(),
        resident.retained_start(),
        "{at}"
    );
    assert_eq!(suspended.len(), resident.len(), "{at}");
    let end = resident.position();
    let start = resident.retained_start();
    let probes = [
        None,
        Some(0),
        Some(start.saturating_sub(1)),
        Some(start),
        Some(start + 1),
        Some(start + (end - start) / 2),
        Some(start + (end - start) / 3 + 1),
        Some(end.saturating_sub(1)),
        Some(end),
    ];
    for probe in probes {
        for (max, finished) in [(usize::MAX, false), (7, false), (4_093, true)] {
            let expected = resident.read(probe, max, finished);
            // Suspend again before every read: each one must wake the history on its own.
            suspended.suspend();
            assert_eq!(
                suspended.read(probe, max, finished),
                expected,
                "{at} probe {probe:?} max {max} finished {finished}"
            );
        }
    }
    suspended.suspend();
    assert_eq!(suspended.value(), resident.value(), "{at}");
    assert_eq!(suspended.line_breaks, resident.line_breaks, "{at}");
    assert_eq!(suspended.sequence_state, resident.sequence_state, "{at}");
    assert_eq!(
        suspended.pending_continuations, resident.pending_continuations,
        "{at}"
    );
}

#[test]
fn an_8_mib_ansi_log_suspends_at_least_8x_and_reads_back_exactly() {
    let log = synthetic_ansi_log(DEFAULT_HISTORY_BYTE_LIMIT + 64 * 1024);
    let mut suspended = BoundedHistory::new(usize::MAX, DEFAULT_HISTORY_BYTE_LIMIT);
    let mut resident = BoundedHistory::new(usize::MAX, DEFAULT_HISTORY_BYTE_LIMIT);
    // Odd chunk sizes split escape sequences and the multi-byte check marks across appends.
    for chunk in log.chunks(4_093) {
        suspended.append(chunk);
        resident.append(chunk);
    }
    assert!(
        resident.retained_start() > 0,
        "the byte limit trimmed the front"
    );
    let raw_len = suspended.len();
    assert!(raw_len > DEFAULT_HISTORY_BYTE_LIMIT - 4_096, "{raw_len}");

    let started = std::time::Instant::now();
    assert!(suspended.suspend());
    let compress = started.elapsed();
    assert!(suspended.is_suspended());
    assert!(
        !suspended.suspend(),
        "an already suspended history is left alone"
    );
    let frame = suspended.resident_bytes();
    let ratio = raw_len as f64 / frame as f64;
    eprintln!("history suspend: {raw_len} B -> {frame} B ({ratio:.1}x) in {compress:?}");
    assert!(frame < 1024 * 1024, "{frame} B resident after suspend");
    assert!(frame.saturating_mul(8) <= raw_len, "{ratio:.1}x < 8x");
    assert_eq!(suspended.len(), raw_len);
    assert_eq!(suspended.retained_start(), resident.retained_start());

    let started = std::time::Instant::now();
    assert!(suspended.ensure_resident());
    let decode = started.elapsed();
    let first = suspended.read(None, usize::MAX, false);
    let wake = started.elapsed();
    eprintln!("history wake: decode {decode:?}, decode + full 8 MiB read {wake:?}");
    assert!(!suspended.is_suspended());
    assert_eq!(first, resident.read(None, usize::MAX, false));
    assert!(first.gap, "the trimmed front still reads as a gap");

    assert_same(&mut suspended, &mut resident, "8 MiB log");
    // New output wakes it and lands after the exact bytes it had.
    suspended.suspend();
    let tail = "\x1b[31mERROR\x1b[0m 名前 🚀\r\n".as_bytes();
    suspended.append(&tail[..tail.len() - 3]);
    resident.append(&tail[..tail.len() - 3]);
    assert!(!suspended.is_suspended());
    suspended.suspend();
    suspended.append(&tail[tail.len() - 3..]);
    resident.append(&tail[tail.len() - 3..]);
    assert_same(&mut suspended, &mut resident, "after append");
}

#[test]
fn suspend_and_wake_keep_every_observable_across_random_chunks_unicode_ansi_and_clear() {
    let mut seed: u32 = 0x2026_1211;
    let fragments: [&[u8]; 16] = [
        b"a",
        b"\n",
        b"\r\n",
        "café".as_bytes(),
        "名".as_bytes(),
        "🚀".as_bytes(),
        b"\x1b[31m",
        b"\x1b[0m",
        b"\x1b]8;;url\x07",
        b"\x1b]0;",
        b"\x1bP",
        b"\x07",
        b"\x1b\\",
        &[0xf0, 0x9f],
        &[0x9a, 0x80],
        b"plain text line\n",
    ];
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed
    };
    let base = synthetic_ansi_log(40 * 1024);
    for (max_lines, max_bytes) in [
        (5_000, 48 * 1024),
        (usize::MAX, 40 * 1024),
        (300, 64 * 1024),
    ] {
        let mut suspended = BoundedHistory::new(max_lines, max_bytes);
        let mut resident = BoundedHistory::new(max_lines, max_bytes);
        suspended.append(&base);
        resident.append(&base);
        let mut suspensions = 0;
        for step in 0..400 {
            if step == 211 {
                suspended.clear();
                resident.clear();
                suspended.append(&base);
                resident.append(&base);
            }
            let mut chunk = Vec::new();
            for _ in 0..(next() % 6) {
                chunk.extend_from_slice(fragments[(next() % 16) as usize]);
            }
            // A cut at any byte, so characters and sequences split across appends.
            let cut = (next() as usize) % (chunk.len() + 1);
            for part in [&chunk[..cut], &chunk[cut..]] {
                if next() % 3 == 0 && suspended.suspend() {
                    suspensions += 1;
                }
                suspended.append(part);
                resident.append(part);
            }
            if step % 50 == 0 {
                assert_same(
                    &mut suspended,
                    &mut resident,
                    &format!("lines {max_lines} bytes {max_bytes} step {step}"),
                );
            } else {
                assert_eq!(suspended.value(), resident.value(), "step {step}");
            }
        }
        assert!(suspensions > 50, "{suspensions} suspensions");
    }
}

#[test]
fn a_small_or_incompressible_history_stays_resident() {
    let mut small = BoundedHistory::new(5_000, DEFAULT_HISTORY_BYTE_LIMIT);
    small.append(&b"x".repeat(SUSPEND_MIN_BYTES - 1));
    assert!(!small.suspend());
    assert!(!small.is_suspended());

    // Pseudo-random bytes do not shrink by a quarter: the buffer is kept, and not retried
    // until it changes.
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let noise: Vec<u8> = (0..64 * 1024)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 24) as u8
        })
        .collect();
    let mut binary = BoundedHistory::new(usize::MAX, DEFAULT_HISTORY_BYTE_LIMIT);
    binary.append(&noise);
    let before = binary.value();
    assert!(!binary.suspend());
    assert!(!binary.is_suspended());
    assert!(binary.snapshot_for_suspend().is_none(), "not copied again");
    assert_eq!(binary.value(), before);
    binary.append(&b"a".repeat(1 << 20));
    assert!(
        binary.snapshot_for_suspend().is_some(),
        "new output tries again"
    );
}

#[test]
fn a_frame_compressed_before_new_output_is_not_installed() {
    let mut history = BoundedHistory::new(usize::MAX, DEFAULT_HISTORY_BYTE_LIMIT);
    history.append(&synthetic_ansi_log(64 * 1024));
    let ticket = history.snapshot_for_suspend().unwrap();
    history.append(b"late output\n");
    assert!(!history.install_suspended(ticket.compress()));
    assert!(!history.is_suspended());
    assert!(history.value().ends_with(b"late output\n"));
}

#[test]
fn a_corrupt_or_oversized_frame_fails_closed_without_panicking() {
    /// Rewrites a suspended frame, given the history's raw length.
    type Corrupt = fn(&mut Vec<u8>, usize);
    let original = synthetic_ansi_log(256 * 1024);
    let corruptions: [(&str, Corrupt); 4] = [
        ("flipped bytes", |frame, _| {
            let mid = frame.len() / 2;
            for byte in &mut frame[mid..mid + 16] {
                *byte ^= 0xa5;
            }
        }),
        ("truncated", |frame, _| frame.truncate(frame.len() / 3)),
        ("expands past raw_len", |frame, raw_len| {
            *frame = zstd::bulk::compress(&vec![b'z'; raw_len * 64], 1).unwrap();
        }),
        ("shorter than raw_len", |frame, raw_len| {
            *frame = zstd::bulk::compress(&vec![b'z'; raw_len / 2], 1).unwrap();
        }),
    ];
    for (what, corrupt) in corruptions {
        let mut history = BoundedHistory::new(usize::MAX, DEFAULT_HISTORY_BYTE_LIMIT);
        history.append(&original);
        let end = history.position();
        assert!(history.suspend(), "{what}");
        if let HistoryBuffer::Suspended {
            compressed,
            raw_len,
        } = &mut history.buffer
        {
            corrupt(compressed, *raw_len);
        }
        let read = history.read(Some(0), usize::MAX, false);
        assert_eq!(
            (
                read.data.len(),
                read.gap,
                read.position,
                read.retained_start
            ),
            (0, true, end, end),
            "{what}"
        );
        assert!(!history.is_suspended(), "{what}");
        // The terminal keeps working from where it was.
        history.append(b"after\n");
        let next = history.read(Some(end), usize::MAX, false);
        assert_eq!(
            (next.data.as_slice(), next.gap),
            (&b"after\n"[..], false),
            "{what}"
        );
    }
}

#[test]
fn steady_state_appends_do_not_double_capacity_past_limit_and_line_trim_shrinks() {
    let max_bytes = 512 * 1024;
    let mut history = BoundedHistory::new(usize::MAX, max_bytes);
    let chunk = vec![b'a'; 16 * 1024];
    for _ in 0..64 {
        history.append(&chunk);
    }
    assert_eq!(history.len(), max_bytes);
    let cap = match &history.buffer {
        HistoryBuffer::Resident(data) => data.capacity(),
        HistoryBuffer::Suspended { .. } => panic!("expected resident buffer"),
    };
    assert!(
        cap <= max_bytes + 64 * 1024,
        "steady-state buffer should not double to 2x max_bytes (cap={cap}, max_bytes={max_bytes})"
    );

    // Line-limited history that temporarily held a large single line shrinks once short lines
    // evict the large line.
    let mut line_bounded = BoundedHistory::new(4, max_bytes);
    line_bounded.append(&vec![b'x'; 400 * 1024]);
    line_bounded.append(b"\n1\n2\n3\n4\n");
    assert!(line_bounded.len() <= 16);
    let shrunk_cap = match &line_bounded.buffer {
        HistoryBuffer::Resident(data) => data.capacity(),
        HistoryBuffer::Suspended { .. } => panic!("expected resident buffer"),
    };
    assert!(
        shrunk_cap <= 128 * 1024,
        "trimmed history should shrink oversized VecDeque capacity (cap={shrunk_cap})"
    );
}
