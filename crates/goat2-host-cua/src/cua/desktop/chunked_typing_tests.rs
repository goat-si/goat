//! Unit tests for H-08 `<= 32` UTF-16 surrogate-pair-safe echo-paced chunked typing.

use super::*;

#[test]
fn splits_ascii_cjk_and_supplementary_emoji_without_splitting_surrogate_pairs() {
    // 31 ASCII chars (31 UTF-16 units) + 1 emoji (2 UTF-16 units) = 33 units.
    // Must split into [31 ASCII units] and [2-unit emoji], NEVER splitting the surrogate pair!
    let text = format!("{}😀tail", "a".repeat(31));
    let chunks = split_utf16_chunks(&text, MAX_UTF16_CHUNK_UNITS);
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0], "a".repeat(31));
    assert_eq!(chunks[1], "😀tail");
    for chunk in &chunks {
        let units: Vec<u16> = chunk.encode_utf16().collect();
        assert!(units.len() <= MAX_UTF16_CHUNK_UNITS);
        assert_eq!(String::from_utf16(&units).unwrap(), *chunk);
    }
    assert_eq!(chunks.concat(), text);

    // 20 supplementary-plane CJK Extension B characters (each 2 UTF-16 units = 40 units total).
    // 32 units = exactly 16 supplementary chars in chunk 0, 4 in chunk 1.
    let ext_b = "𠀀".repeat(20);
    let ext_chunks = split_utf16_chunks(&ext_b, MAX_UTF16_CHUNK_UNITS);
    assert_eq!(ext_chunks.len(), 2);
    assert_eq!(ext_chunks[0].encode_utf16().count(), 32);
    assert_eq!(ext_chunks[1].encode_utf16().count(), 8);
    assert_eq!(ext_chunks.concat(), ext_b);

    // Korean Hangul + ZWJ emoji sequence + mixed BMP/non-BMP.
    let mixed = "안녕하세요👨‍👩‍👧‍👦🚀한국어테스트데이터1234567890😀🎉🔥";
    let mixed_chunks = split_utf16_chunks(mixed, MAX_UTF16_CHUNK_UNITS);
    assert!(mixed_chunks.len() >= 2);
    for c in &mixed_chunks {
        let units: Vec<u16> = c.encode_utf16().collect();
        assert!(units.len() <= MAX_UTF16_CHUNK_UNITS);
        assert!(
            String::from_utf16(&units).is_ok(),
            "unpaired UTF-16 surrogate detected!"
        );
    }
    assert_eq!(mixed_chunks.concat(), mixed);

    // Cap clamping: passing max_utf16_units < 2 still makes progress on 2-unit emoji.
    let tiny = split_utf16_chunks("😀😀", 1);
    assert_eq!(tiny, vec!["😀", "😀"]);
}

#[tokio::test]
async fn execute_chunked_typing_rechecks_gate_per_chunk_and_halts_honestly_on_mid_failure() {
    let text = format!("{}😀{}", "x".repeat(31), "y".repeat(35));
    let mut gate_checks = Vec::new();
    let mut sent = Vec::new();
    let mut paced = Vec::new();

    // Happy path: 3 chunks, replace only on chunk 0.
    let ok = execute_chunked_typing(
        &text,
        EchoPacedTypingConfig::default(),
        false,
        Some("AXTextField"),
        None,
        |idx| {
            gate_checks.push(idx);
            async { Ok(()) }
        },
        |idx, chunk, is_first| {
            sent.push((idx, chunk.to_owned(), is_first));
            async { ChunkDispatchOutcome::Sent }
        },
        |idx, units, total_sent| {
            paced.push((idx, units, total_sent));
            async { true }
        },
    )
    .await
    .expect("all chunks succeed");

    assert_eq!(ok.chunks_sent, 3);
    assert_eq!(ok.chunks_total, 3);
    assert!(!ok.halted);
    assert_eq!(gate_checks, vec![0, 1, 2]);
    assert_eq!(
        sent.iter().map(|(_, _, f)| *f).collect::<Vec<_>>(),
        vec![true, false, false]
    );
    assert_eq!(paced.len(), 2);

    // Mid-stream gate occlusion on chunk 1: chunk 0 already landed -> Effect::Unknown (`type_text_incomplete`),
    // chunk 1 and chunk 2 NEVER sent!
    let mut mid_sent = 0usize;
    let err = execute_chunked_typing(
        &text,
        EchoPacedTypingConfig::default(),
        false,
        Some("AXTextField"),
        None,
        |idx| async move {
            if idx == 1 {
                Err("window_occluded")
            } else {
                Ok(())
            }
        },
        |_idx, _chunk, _first| {
            mid_sent += 1;
            async { ChunkDispatchOutcome::Sent }
        },
        |_, _, _| async { true },
    )
    .await
    .expect_err("must halt on mid-stream occlusion");

    assert_eq!(err.code, "type_text_incomplete");
    assert_eq!(err.receipt.chunks_sent, 1);
    assert_eq!(err.receipt.halt_code, Some("window_occluded"));
    assert!(err.receipt.may_have_committed);
    assert_eq!(mid_sent, 1);

    // Unknown outcome on chunk 0 halts immediately without retrying or sending chunk 1.
    let mut unk_calls = 0usize;
    let unk = execute_chunked_typing(
        &text,
        EchoPacedTypingConfig::default(),
        false,
        Some("AXTextField"),
        None,
        |_| async { Ok(()) },
        |_idx, _chunk, _first| {
            unk_calls += 1;
            async { ChunkDispatchOutcome::Unknown { code: "timeout" } }
        },
        |_, _, _| async { true },
    )
    .await
    .expect_err("unknown must halt");
    assert_eq!(unk.code, "type_text_incomplete");
    assert!(unk.receipt.may_have_committed);
    assert_eq!(unk_calls, 1);

    // Secure field refuses immediately before chunk 0 with zero commit.
    let sec = execute_chunked_typing(
        &text,
        EchoPacedTypingConfig::default(),
        false,
        Some("AXTextField"),
        Some("AXSecureTextField"),
        |_| async { Ok(()) },
        |_, _, _| async { unreachable!("secure field must never dispatch") },
        |_, _, _| async { unreachable!() },
    )
    .await
    .expect_err("secure field refused");
    assert_eq!(sec.code, "secure_input");
    assert!(!sec.receipt.may_have_committed);
    assert_eq!(sec.receipt.chunks_sent, 0);
}
