use super::*;

fn encode_utf16_le(text: &str, bom: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    if bom {
        bytes.extend_from_slice(&[0xFF, 0xFE]);
    }
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

fn encode_utf16_be(text: &str, bom: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    if bom {
        bytes.extend_from_slice(&[0xFE, 0xFF]);
    }
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    bytes
}

fn decode_with_chunk_size(bytes: &[u8], chunk_size: usize) -> (String, Option<StreamEncoding>) {
    let mut decoder = StreamingOutputDecoder::new();
    let mut out = String::new();
    for chunk in bytes.chunks(chunk_size) {
        out.push_str(&decoder.push(chunk));
    }
    out.push_str(&decoder.finish());
    (out, decoder.detected_encoding())
}

#[test]
fn streaming_decoder_handles_utf16_le_and_be_with_bom_across_arbitrary_chunk_splits() {
    let sample = "hello\r\n한국어 line 2\nemoji 🚀😀 done";
    let le = encode_utf16_le(sample, true);
    let be = encode_utf16_be(sample, true);
    for chunk_size in [1, 2, 3, 5, 7, 64] {
        let (decoded_le, enc_le) = decode_with_chunk_size(&le, chunk_size);
        assert_eq!(decoded_le, sample, "LE chunk_size={chunk_size}");
        assert_eq!(enc_le, Some(StreamEncoding::Utf16Le));

        let (decoded_be, enc_be) = decode_with_chunk_size(&be, chunk_size);
        assert_eq!(decoded_be, sample, "BE chunk_size={chunk_size}");
        assert_eq!(enc_be, Some(StreamEncoding::Utf16Be));
    }
}

#[test]
fn streaming_decoder_detects_bomless_utf16_and_handles_odd_byte_newline_boundaries() {
    // UTF-16LE without BOM: split right between 0x0A and 0x00 of '\n'.
    let le_chunks: &[&[u8]] = &[&[b'a', 0x00, b'\n'], &[0x00, b'b', 0x00, b'\n', 0x00]];
    let mut le_splitter = StreamingDecodedLineSplitter::new(4096);
    let mut le_lines = Vec::new();
    for chunk in le_chunks {
        le_splitter.push(chunk, &mut |line, _| le_lines.push(line.to_owned()));
    }
    le_splitter.finish(&mut |line, _| le_lines.push(line.to_owned()));
    assert_eq!(
        le_splitter.detected_encoding(),
        Some(StreamEncoding::Utf16Le)
    );
    assert_eq!(le_lines, vec!["a", "b"]);

    // UTF-16BE without BOM: split right between 0x00 and 0x0A of '\n'.
    let be_chunks: &[&[u8]] = &[&[0x00, b'a', 0x00], &[b'\n', 0x00, b'b', 0x00, b'\n']];
    let mut be_splitter = StreamingDecodedLineSplitter::new(4096);
    let mut be_lines = Vec::new();
    for chunk in be_chunks {
        be_splitter.push(chunk, &mut |line, _| be_lines.push(line.to_owned()));
    }
    be_splitter.finish(&mut |line, _| be_lines.push(line.to_owned()));
    assert_eq!(
        be_splitter.detected_encoding(),
        Some(StreamEncoding::Utf16Be)
    );
    assert_eq!(be_lines, vec!["a", "b"]);

    // BOM-less UTF-16LE starting with Korean char followed by ASCII newline.
    let korean_le = encode_utf16_le("한\r\n글\r\n", false);
    let mut k_splitter = StreamingDecodedLineSplitter::new(4096);
    let mut k_lines = Vec::new();
    for chunk in korean_le.chunks(3) {
        k_splitter.push(chunk, &mut |line, _| k_lines.push(line.to_owned()));
    }
    k_splitter.finish(&mut |line, _| k_lines.push(line.to_owned()));
    assert_eq!(
        k_splitter.detected_encoding(),
        Some(StreamEncoding::Utf16Le)
    );
    assert_eq!(k_lines, vec!["한", "글"]);

    // BOM-less UTF-16LE CJK whose first 4 bytes are pure ASCII (`你好\n` = 60 4f 7d 59 0a 00)
    // and Hangul starting with U+AC00 (`가나다\r\n` = 00 ac 98 b0 e4 b2 0d 00 0a 00) must decode
    // identically across every chunk size.
    for sample in [
        "你好\n",
        "가나다\r\n",
        "一二\r\n",
        "一二三四\r\n",
        "一月一日 12:00\r\n",
    ] {
        let raw = encode_utf16_le(sample, false);
        for chunk_size in 1..=raw.len() {
            let (decoded, enc) = decode_with_chunk_size(&raw, chunk_size);
            assert_eq!(decoded, sample, "sample={sample:?} chunk_size={chunk_size}");
            assert_eq!(
                enc,
                Some(StreamEncoding::Utf16Le),
                "sample={sample:?} chunk_size={chunk_size}"
            );
        }
    }
}

#[test]
fn streaming_decoder_preserves_chunk_split_utf8_and_replaces_truncated_utf16_tail() {
    let mut utf8_with_bom = vec![0xEF, 0xBB, 0xBF];
    utf8_with_bom.extend_from_slice("한글 café 🚀\n".as_bytes());
    for chunk_size in [1, 2, 3] {
        let (decoded, enc) = decode_with_chunk_size(&utf8_with_bom, chunk_size);
        assert_eq!(decoded, "한글 café 🚀\n");
        assert_eq!(enc, Some(StreamEncoding::Utf8));
    }

    // Truncated odd byte in UTF-16LE yields replacement char at EOF.
    let (decoded, enc) = decode_with_chunk_size(&[0xFF, 0xFE, b'x', 0x00, b'y'], 2);
    assert_eq!(enc, Some(StreamEncoding::Utf16Le));
    assert_eq!(decoded, "x\u{FFFD}");
}

#[test]
fn mojibake_guard_detects_single_double_and_fffd_with_zero_false_positives_on_clean_text() {
    for clean in [
        "plain ascii code fn main() {}",
        "한국어 정상 텍스트 — “안녕하세요” 🚀",
        "Résumé, naïve, über, español, “CAFÉ”, “GÅ”, “NOËL”, “MAÇÃ” “MAÇÃ”",
        "日本語と中文とΕλληνικάとКириллица",
    ] {
        let counts = measure_encoding_corruption(clean);
        assert_eq!(
            counts,
            EncodingCorruptionCounts::default(),
            "unexpected corruption on clean input: {clean}"
        );
    }

    // Polish ą -> Ä… must still be detected (standalone and inside words).
    assert_eq!(measure_encoding_corruption("Ä…").single_mojibake, 1);
    assert_eq!(measure_encoding_corruption("wÄ…tek").single_mojibake, 1);

    // Single mojibake (UTF-8 decoded as Windows-1252 once).
    let single_korean = measure_encoding_corruption("í•œêµ\u{00AD}ì–´");
    assert_eq!(single_korean.single_mojibake, 3);
    assert_eq!(single_korean.double_mojibake, 0);

    let single_punct = measure_encoding_corruption("cafÃ© â€” ðŸš€");
    assert_eq!(single_punct.single_mojibake, 3);
    assert_eq!(single_punct.double_mojibake, 0);

    // Double mojibake (UTF-8 -> Windows-1252 -> UTF-8 -> Windows-1252 -> UTF-8).
    let double_cafe = measure_encoding_corruption("cafÃƒÂ©");
    assert!(double_cafe.single_mojibake >= 2);
    assert_eq!(double_cafe.double_mojibake, 1);

    let double_han = measure_encoding_corruption("Ã\u{00AD}â€¢Å“");
    assert_eq!(double_han.double_mojibake, 1);

    // U+FFFD replacement chars.
    let fffd = measure_encoding_corruption("broken \u{FFFD} text \u{FFFD}");
    assert_eq!(fffd.replacement_chars, 2);
}

#[test]
fn mojibake_guard_is_baseline_relative_and_refuses_destructive_corruption() {
    let pre_damaged = "legacy header í•œêµ\u{00AD}ì–´ and \u{FFFD}\nvalue = 1\n";
    let clean_edit = "legacy header í•œêµ\u{00AD}ì–´ and \u{FFFD}\nvalue = 2\n";
    let report = evaluate_file_edit_encoding(Some(pre_damaged), clean_edit);
    assert_eq!(report.verdict, EncodingGuardVerdict::Clean);
    assert_eq!(report.added, EncodingCorruptionCounts::default());

    // Introducing one extra U+FFFD on top of existing damage must refuse.
    let worse_fffd = "legacy header í•œêµ\u{00AD}ì–´ and \u{FFFD}\nvalue = \u{FFFD}\n";
    let report = evaluate_file_edit_encoding(Some(pre_damaged), worse_fffd);
    assert_eq!(report.verdict, EncodingGuardVerdict::Refuse);
    assert_eq!(report.added.replacement_chars, 1);

    // Corrupting a single pre-existing non-ASCII char ("café" -> "cafÃ©" or "\"cafÃ©\"") must refuse.
    for (before, after) in [("menu: café\n", "menu: cafÃ©\n"), ("café", "\"cafÃ©\"")] {
        let report = evaluate_file_edit_encoding(Some(before), after);
        assert_eq!(
            report.verdict,
            EncodingGuardVerdict::Refuse,
            "{before}->{after}"
        );
        assert_eq!(report.added.single_mojibake, 1);
        assert_eq!(report.corrupted_prior_chars, 1);
    }

    // Double mojibake on a new file must refuse.
    let report = evaluate_file_edit_encoding(None, "cafÃƒÂ©");
    assert_eq!(report.verdict, EncodingGuardVerdict::Refuse);
    assert_eq!(report.added.double_mojibake, 1);

    // Repairing old damage on one line or within the same line / unequal hunk cannot cancel new U+FFFD.
    let repair_and_corrupt = evaluate_file_edit_encoding(
        Some("old \u{FFFD}\nmiddle\n한국어\n"),
        "old ok\nmiddle\n\u{FFFD}\n",
    );
    assert_eq!(repair_and_corrupt.verdict, EncodingGuardVerdict::Refuse);
    assert_eq!(repair_and_corrupt.added.replacement_chars, 1);

    let same_line =
        evaluate_file_edit_encoding(Some("old: \u{FFFD}, new: 한"), "old: fixed, new: \u{FFFD}");
    assert_eq!(same_line.verdict, EncodingGuardVerdict::Refuse);
    assert_eq!(same_line.added.replacement_chars, 1);

    let unequal_hunk = evaluate_file_edit_encoding(
        Some("old: \u{FFFD}, keep\n"),
        "old: fixed, keep\nnew: \u{FFFD}\n",
    );
    assert_eq!(unequal_hunk.verdict, EncodingGuardVerdict::Refuse);
    assert_eq!(unequal_hunk.added.replacement_chars, 1);

    let replace_plus_new_line =
        evaluate_file_edit_encoding(Some("old: \u{FFFD}\n"), "old: fixed\nnew: \u{FFFD}\n");
    assert_eq!(replace_plus_new_line.verdict, EncodingGuardVerdict::Refuse);
    assert_eq!(replace_plus_new_line.added.replacement_chars, 1);

    let same_line_tail_insert =
        evaluate_file_edit_encoding(Some("old: \u{FFFD}"), "old: fixed, new: \u{FFFD}");
    assert_eq!(same_line_tail_insert.verdict, EncodingGuardVerdict::Refuse);
    assert_eq!(same_line_tail_insert.added.replacement_chars, 1);

    let path_segment =
        evaluate_file_edit_encoding(Some("docs/\u{FFFD}/한.txt"), "docs/fixed/\u{FFFD}.txt");
    assert_eq!(path_segment.verdict, EncodingGuardVerdict::Refuse);
    assert_eq!(path_segment.added.replacement_chars, 1);

    // Single isolated mojibake on a brand-new file produces Warn.
    let report = evaluate_file_edit_encoding(None, "note: cafÃ©");
    assert_eq!(report.verdict, EncodingGuardVerdict::Warn);
    assert_eq!(report.added.single_mojibake, 1);
}

#[test]
fn write_agent_file_guarded_preserves_disk_file_when_refusing_corruption() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sample.txt");
    std::fs::write(&file, "한국어 원본\n").unwrap();

    let err = write_agent_file_guarded(&file, "í•œêµ\u{00AD}ì–´ 원본\n").unwrap_err();
    assert!(matches!(
        err,
        GuardedFileWriteError::EncodingCorruptionRefused { .. }
    ));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "한국어 원본\n");

    let ok = write_agent_file_guarded(&file, "한국어 수정\n").unwrap();
    assert_eq!(ok.verdict, EncodingGuardVerdict::Clean);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "한국어 수정\n");

    // Legacy non-UTF-8 bytes on disk must NOT grant a synthetic U+FFFD baseline.
    let legacy = dir.path().join("legacy.txt");
    std::fs::write(&legacy, b"hello \xC8\xAB world\n").unwrap();
    let err = write_agent_file_guarded(&legacy, "hello \u{FFFD} world\n").unwrap_err();
    assert!(matches!(
        err,
        GuardedFileWriteError::EncodingCorruptionRefused { .. }
    ));
}
