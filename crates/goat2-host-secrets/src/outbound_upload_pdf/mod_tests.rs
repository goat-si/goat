use std::io::Write;
use std::path::Path;

use flate2::Compression;
use flate2::write::ZlibEncoder;

use crate::outbound_upload_guard::{
    ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, OutboundUploadViolation, check_outbound_upload_bytes,
    check_outbound_upload_file,
};

pub(crate) fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data).expect("zlib write");
    enc.finish().expect("zlib finish")
}

/// Builds a valid RFC 1950 zlib stream using stored blocks so its raw bytes deterministically
/// contain arbitrary ASCII substrings (like `query-secret-param`), matching #8264.
pub(crate) fn zlib_stored_block(data: &[u8]) -> Vec<u8> {
    assert!(data.len() <= u16::MAX as usize);
    let mut out = vec![0x78, 0x01, 0x01];
    let len = data.len() as u16;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&(!len).to_le_bytes());
    out.extend_from_slice(data);
    let adler = crate::outbound_upload_binary::adler32(data);
    out.extend_from_slice(&adler.to_be_bytes());
    out
}

pub(crate) fn build_pdf(objects: &[(u32, Vec<u8>)], trailer_extra: &str) -> Vec<u8> {
    let mut pdf = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets: Vec<(u32, usize)> = Vec::new();
    for (num, body) in objects {
        offsets.push((*num, pdf.len()));
        pdf.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let xref_off = pdf.len();
    let max_num = objects.iter().map(|(n, _)| *n).max().unwrap_or(0);
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", max_num + 1).as_bytes());
    for id in 1..=max_num {
        if let Some((_, off)) = offsets.iter().find(|(n, _)| *n == id) {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        } else {
            pdf.extend_from_slice(b"0000000000 65535 f \n");
        }
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R {trailer_extra} >>\nstartxref\n{xref_off}\n%%EOF\n",
            max_num + 1
        )
        .as_bytes(),
    );
    pdf
}

pub(crate) fn stream_obj(dict_entries: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict_entries} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

pub(crate) fn assert_blocked(
    res: Result<(), OutboundUploadViolation>,
    label: &str,
    expected_pat: &str,
) {
    let err = res.expect_err(&format!("{label}: expected block"));
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, "{label}");
    assert_eq!(
        err.pattern.as_deref(),
        Some(expected_pat),
        "{label}: unexpected pattern in {err:?}"
    );
}

#[test]
fn validates_real_repository_pdf_fixtures_and_blocks_encrypted_pdf() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");

    let benign_fixtures = [
        "crates/goat2-host-screen/src/direct_cdp/testdata/pdf/chrome-report.pdf",
        "crates/goat2-host-screen/src/direct_cdp/testdata/pdf/structured.pdf",
        "crates/goat2-host-screen/src/direct_cdp/testdata/pdf/scanned.pdf",
        "crates/goat2-host-search/src/search/documents/testdata/printed-report.pdf",
        "apps/web/src/files/fixtures/mixed.pdf",
    ];
    for rel in benign_fixtures {
        let path = root.join(rel);
        let bytes = std::fs::read(&path).expect(rel);
        check_outbound_upload_bytes(Some(rel), &bytes)
            .unwrap_or_else(|e| panic!("benign fixture {rel} should pass: {e:?}"));
        check_outbound_upload_file(&path)
            .unwrap_or_else(|e| panic!("benign on-disk fixture {rel} should pass: {e:?}"));
    }

    let encrypted = root.join("crates/goat2-host-screen/src/direct_cdp/testdata/pdf/encrypted.pdf");
    let enc_bytes = std::fs::read(&encrypted).expect("read encrypted.pdf");
    assert_blocked(
        check_outbound_upload_bytes(Some("encrypted.pdf"), &enc_bytes),
        "encrypted fixture bytes",
        "encrypted_pdf",
    );
    assert_blocked(
        check_outbound_upload_file(&encrypted),
        "encrypted fixture file",
        "encrypted_pdf",
    );
}

#[test]
fn blocks_uris_metadata_objstm_filespec_embedded_and_incremental_revisions() {
    let uri_hex: String = b"https://example.com?secret=uri_link_secret_987654"
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    let pdf_uri = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                format!("<< /Subtype /Link /A << /S /URI /URI <{uri_hex}> >> >>").into_bytes(),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("uri.pdf"), &pdf_uri),
        "hex URI annotation",
        "query-secret-param",
    );

    let xmp_z = zlib_compress(
        b"<x:xmpmeta><dc:description>https://x.test?token=xmp_meta_999</dc:description></x:xmpmeta>",
    );
    let pdf_xmp = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Metadata 2 0 R >>".to_vec()),
            (
                2,
                stream_obj("/Type /Metadata /Subtype /XML /Filter /FlateDecode", &xmp_z),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("xmp.pdf"), &pdf_xmp),
        "XMP Metadata stream secret",
        "query-secret-param",
    );

    let mut info_hex = String::from("FEFF");
    for u in "Title token=utf16_info_999".encode_utf16() {
        info_hex.push_str(&format!("{u:04X}"));
    }
    let pdf_info = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (2, format!("<< /Title <{info_hex}> >>").into_bytes()),
        ],
        "/Info 2 0 R",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("info.pdf"), &pdf_info),
        "UTF-16BE Info metadata",
        "secret-assignment",
    );

    let objstm_z = zlib_compress(b"9 0 << /S /URI /URI (https://x.test?token=objstm_999) >>");
    let pdf_objstm = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Type /ObjStm /N 1 /First 4 /Filter /FlateDecode",
                    &objstm_z,
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("objstm.pdf"), &pdf_objstm),
        "ObjStm hidden secret",
        "query-secret-param",
    );

    let pdf_indirect_fs = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (2, b"<< /Type /Filespec /F 9 0 R >>".to_vec()),
            (9, b"(.env)".to_vec()),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("indirect_fs.pdf"), &pdf_indirect_fs),
        "indirect Filespec filename",
        "sensitive_path",
    );

    let embedded_z = zlib_compress(b"DB_PASSWORD=embedded_file_secret_987654\n");
    let pdf_embedded = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj("/Type /EmbeddedFile /Filter /FlateDecode", &embedded_z),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("embedded.pdf"), &pdf_embedded),
        "EmbeddedFile secret",
        "secret-assignment",
    );

    let mut inc_pdf = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                b"<< /Title (https://x.test?token=old_revision_secret_999) >>".to_vec(),
            ),
        ],
        "/Info 2 0 R",
    );
    inc_pdf.extend_from_slice(
        b"\n2 0 obj\n<< /Title (Clean Title) >>\nendobj\ntrailer << /Size 3 /Root 1 0 R /Info 2 0 R >>\n%%EOF\n",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("inc.pdf"), &inc_pdf),
        "overwritten incremental revision secret",
        "query-secret-param",
    );
}

#[test]
fn blocks_filter_ambiguity_duplicate_keys_objstm_dups_polyglots_and_bombs() {
    let pdf_unres = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (2, stream_obj("/Filter 99 0 R", b"hello")),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("unres_filter.pdf"), &pdf_unres),
        "unresolved /Filter ref",
        "unscannable_pdf_stream",
    );

    let mut pdf_ambig = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (5, b"/FlateDecode".to_vec()),
            (2, stream_obj("/Filter 5 0 R", &zlib_compress(b"ok"))),
        ],
        "",
    );
    pdf_ambig.extend_from_slice(b"\n5 0 obj\n/ASCIIHexDecode\nendobj\n%%EOF\n");
    assert_blocked(
        check_outbound_upload_bytes(Some("ambig_filter.pdf"), &pdf_ambig),
        "ambiguous redefined /Filter ref",
        "unscannable_pdf_stream",
    );

    let pdf_dup_filter = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj("/Filter /FlateDecode /Filter /ASCIIHexDecode", b"ok"),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("dup_filter.pdf"), &pdf_dup_filter),
        "duplicate /Filter dict key",
        "unscannable_pdf_stream",
    );

    let pdf_dup_enc = build_pdf(
        &[(1, b"<< /Type /Catalog >>".to_vec())],
        "/Encrypt 9 0 R /Encrypt null",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("dup_enc.pdf"), &pdf_dup_enc),
        "duplicate /Encrypt trailer key",
        "encrypted_pdf",
    );

    let pdf_ambig_pred = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Filter /FlateDecode /DecodeParms << /Predictor 99 0 R >>",
                    &zlib_compress(b"hello"),
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("ambig_pred.pdf"), &pdf_ambig_pred),
        "unresolved indirect /Predictor",
        "corrupt_pdf_stream",
    );

    let raw_gh_hex: String = b"ghp_1234567890abcdefghijklmnop"
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    let pdf_stage = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Filter [/ASCIIHexDecode /FlateDecode]",
                    format!("{raw_gh_hex}>").as_bytes(),
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("stage.pdf"), &pdf_stage),
        "intermediate filter stage token",
        "github-token",
    );

    let dup_objstm = zlib_compress(b"10 0 11 0 << /A (ok) >>");
    let pdf_dup_objstm = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Type /ObjStm /N 2 /First 10 /Filter /FlateDecode",
                    &dup_objstm,
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("dup_objstm.pdf"), &pdf_dup_objstm),
        "duplicate ObjStm offsets",
        "corrupt_pdf_stream",
    );

    let base_pdf = build_pdf(&[(1, b"<< /Type /Catalog >>".to_vec())], "");
    let mut prefixed = b"prefix ?token=leading_prefix_secret_999\n".to_vec();
    prefixed.extend_from_slice(&base_pdf);
    prefixed.extend_from_slice(&[b' '; 4096]);
    assert_blocked(
        check_outbound_upload_bytes(Some("prefixed.pdf"), &prefixed),
        "prefix secret bytes",
        "query-secret-param",
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let pre_path = dir.path().join("prefixed.pdf");
    std::fs::write(&pre_path, &prefixed).expect("write prefixed");
    assert_blocked(
        check_outbound_upload_file(&pre_path),
        "prefix secret file",
        "query-secret-param",
    );

    let mut trailed = base_pdf.clone();
    trailed.extend_from_slice(b"\n?token=trailing_after_eof_secret_999\n");
    assert_blocked(
        check_outbound_upload_bytes(Some("trailed.pdf"), &trailed),
        "trailing after %%EOF",
        "query-secret-param",
    );

    let secret_z = zlib_compress(b"BT (https://x.test?token=paren_bypass_secret_999) Tj ET");
    let mut paren_pdf = b"%PDF-1.7\n(\n".to_vec();
    let obj_off = paren_pdf.len();
    paren_pdf.extend_from_slice(b"1 0 obj\n");
    paren_pdf.extend_from_slice(&stream_obj("/Filter /FlateDecode", &secret_z));
    paren_pdf.extend_from_slice(b"\nendobj\n)\n");
    let xref_off = paren_pdf.len();
    paren_pdf.extend_from_slice(
        format!(
            "xref\n0 2\n0000000000 65535 f \n{obj_off:010} 00000 n \ntrailer << /Size 2 >>\nstartxref\n{xref_off}\n%%EOF\n"
        )
        .as_bytes(),
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("paren.pdf"), &paren_pdf),
        "stray paren wrapper around FlateDecode stream",
        "query-secret-param",
    );

    let bomb_z = zlib_compress(&vec![0u8; 2 * 1024 * 1024]);
    let pdf_bomb = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (2, stream_obj("/Filter /FlateDecode", &bomb_z)),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("bomb.pdf"), &pdf_bomb),
        "FlateDecode ratio bomb",
        "pdf_limit_exceeded",
    );

    let mut nested = base_pdf.clone();
    for _ in 0..6 {
        let z = zlib_compress(&nested);
        nested = build_pdf(
            &[
                (1, b"<< /Type /Catalog >>".to_vec()),
                (
                    2,
                    stream_obj("/Type /EmbeddedFile /Filter /FlateDecode", &z),
                ),
            ],
            "",
        );
    }
    assert_blocked(
        check_outbound_upload_bytes(Some("nested.pdf"), &nested),
        "nested EmbeddedFile PDF depth overflow",
        "archive_depth_exceeded",
    );

    let mut boundary_pdf = vec![b' '; 1021];
    boundary_pdf.extend_from_slice(&build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Filter /FlateDecode",
                    &zlib_compress(b"BT (https://x.test?token=offset_1021_secret_999) Tj ET"),
                ),
            ),
        ],
        "",
    ));
    assert_blocked(
        check_outbound_upload_bytes(Some("offset1021.pdf"), &boundary_pdf),
        "PDF header at offset 1021 boundary",
        "query-secret-param",
    );

    let mut zip_buf = std::io::Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zip_buf);
        zw.start_file("leak.txt", zip::write::SimpleFileOptions::default())
            .expect("zip start");
        zw.write_all(b"ghp_1234567890abcdefghijklmnop")
            .expect("zip write");
        zw.finish().expect("zip finish");
    }
    let mut polyglot = base_pdf;
    polyglot.extend_from_slice(&zip_buf.into_inner());
    assert_blocked(
        check_outbound_upload_bytes(Some("polyglot.pdf"), &polyglot),
        "PDF+ZIP polyglot",
        "github-token",
    );

    // Complementary non-stream span search: 1,000 unsorted/overlapping stream ranges plus 10,000
    // inside-stream `%%EOF` markers must perform ZERO work on inside-stream candidates and return
    // exact absolute offsets for outside markers only.
    let mut buf = b"%%EOF ".to_vec();
    let expected_first = 0usize;
    let mut ranges = Vec::new();
    for i in 0..1_000usize {
        let s = buf.len();
        buf.extend_from_slice(b"xxxx");
        let e = buf.len();
        ranges.push((s, e));
        if i == 500 {
            ranges.push((s.saturating_sub(1), e + 1)); // overlapping range
            buf.extend_from_slice(b"  ");
        }
        buf.push(b' ');
    }
    let expected_mid = buf.len();
    buf.extend_from_slice(b"%%EOF ");
    let big_start = buf.len();
    for _ in 0..10_000 {
        buf.extend_from_slice(b"%%EOF");
    }
    let big_end = buf.len();
    ranges.push((big_start, big_end));
    let expected_last = buf.len();
    buf.extend_from_slice(b"%%EOF");
    ranges.reverse();

    let spans = super::syntax::non_stream_spans(0, buf.len(), &ranges);
    let mut budget = super::syntax::PdfBudget::new();
    let mut found = Vec::new();
    super::syntax::for_each_match_outside_ranges(
        &buf,
        b"%%EOF",
        &spans,
        &mut budget,
        None,
        |pos, _b| {
            found.push(pos);
            Ok(pos + 5)
        },
    )
    .expect("complementary span search must succeed");
    assert_eq!(found, vec![expected_first, expected_mid, expected_last]);
    assert_eq!(
        budget.work, 3,
        "only outside-range candidates may be scanned and charged"
    );
    assert!(
        budget.scan_bytes < 6_000,
        "inside-stream 50 KB marker block must not be scanned (scan_bytes={})",
        budget.scan_bytes
    );

    // Monotone lexer advance & scan-byte budget proof for commented `trailer` and `xref` runs
    // (2,000 consecutive comment lines ending in `trailer` / `xref` followed by a real entry).
    let mut trailer_comments = Vec::new();
    for _ in 0..2_000 {
        trailer_comments.extend_from_slice(b"% padding comment trailer\n");
    }
    let real_trailer_pos = trailer_comments.len();
    trailer_comments.extend_from_slice(b"trailer\n<< /Size 2 >>\n");
    let t_spans = vec![(0, trailer_comments.len())];
    let mut t_budget = super::syntax::PdfBudget::new();
    let mut parsed_trailers = Vec::new();
    super::syntax::for_each_match_outside_ranges(
        &trailer_comments,
        b"trailer",
        &t_spans,
        &mut t_budget,
        None,
        |pos, b| {
            let start = pos + 7;
            let mut lx = super::syntax::Lexer::new(&trailer_comments, start);
            lx.skip_ws();
            if trailer_comments[lx.pos.min(trailer_comments.len())..].starts_with(b"<<") {
                parsed_trailers.push(pos);
            }
            b.charge_scan_bytes(lx.pos.saturating_sub(start), None)?;
            Ok(lx.pos)
        },
    )
    .expect("monotone trailer comment run must succeed");
    assert_eq!(parsed_trailers, vec![real_trailer_pos]);
    assert_eq!(t_budget.work, 2, "comment run skipped in one step");
    assert!(
        t_budget.scan_bytes <= trailer_comments.len() * 2,
        "trailer comment scan must stay linear (scan_bytes={}, len={})",
        t_budget.scan_bytes,
        trailer_comments.len()
    );

    let mut xref_comments = Vec::new();
    for _ in 0..2_000 {
        xref_comments.extend_from_slice(b"% padding comment xref\n");
    }
    xref_comments.extend_from_slice(b"xref\n0 1\n0000000015 00000 n \n");
    let x_spans = vec![(0, xref_comments.len())];
    let mut x_budget = super::syntax::PdfBudget::new();
    let mut x_offs = std::collections::HashSet::new();
    super::syntax::collect_classic_xref_offsets(
        &xref_comments,
        0,
        &x_spans,
        &mut x_offs,
        &mut x_budget,
        None,
    )
    .expect("monotone xref comment run must succeed");
    assert!(x_offs.contains(&15), "real xref entry must still be parsed");
    assert!(
        x_budget.work <= 4,
        "commented xref lines must not each rescan (work={})",
        x_budget.work
    );
    assert!(
        x_budget.scan_bytes <= xref_comments.len() * 2,
        "xref comment scan must stay linear (scan_bytes={}, len={})",
        x_budget.scan_bytes,
        xref_comments.len()
    );

    // Indirect-length `endstream` search with comments before `endobj` AND with missing `endobj`:
    // both must stay O(N) with zero quadratic suffix rescanning.
    let mut commented_streams = Vec::new();
    let mut c_starts = Vec::new();
    for _ in 0..500 {
        let s = commented_streams.len();
        c_starts.push(s);
        commented_streams.extend_from_slice(b"abc\nendstream\n% comment before endobj\nendobj\n");
    }
    let mut c_budget = super::syntax::PdfBudget::new();
    let mut c_no_from = usize::MAX;
    for s in c_starts {
        let res = super::syntax::find_endstream_for_indirect_length(
            &commented_streams,
            s,
            &mut c_no_from,
            &mut c_budget,
            None,
        )
        .expect("commented endstream search must succeed")
        .expect("endstream must be found");
        assert_eq!(res.0, s + 3);
    }
    assert_eq!(c_budget.work, 500);
    assert!(
        c_budget.scan_bytes <= commented_streams.len(),
        "commented endstream must not rescan suffix (scan_bytes={}, len={})",
        c_budget.scan_bytes,
        commented_streams.len()
    );

    let mut no_endobj_streams = Vec::new();
    let mut n_starts = Vec::new();
    for _ in 0..500 {
        let s = no_endobj_streams.len();
        n_starts.push(s);
        no_endobj_streams.extend_from_slice(b"abc\nendstream\n");
    }
    let mut n_budget = super::syntax::PdfBudget::new();
    let mut n_no_from = usize::MAX;
    for s in n_starts {
        let res = super::syntax::find_endstream_for_indirect_length(
            &no_endobj_streams,
            s,
            &mut n_no_from,
            &mut n_budget,
            None,
        )
        .expect("missing-endobj endstream search must succeed")
        .expect("first endstream fallback must be found");
        assert_eq!(res.0, s + 3);
    }
    assert!(
        n_budget.scan_bytes <= no_endobj_streams.len() * 2,
        "missing-endobj fallback must latch and stay linear (scan_bytes={}, len={})",
        n_budget.scan_bytes,
        no_endobj_streams.len()
    );

    // End-to-end check: raw uncompressed image stream containing 200 `%%EOF`/`trailer`/`xref`
    // markers must NOT trip MAX_PDF_REVISIONS or quadratic range checks.
    let marker_pixels = b"%%EOF trailer xref\n ".repeat(200);
    let pixel_len = marker_pixels.len();
    let mut many_streams: Vec<(u32, Vec<u8>)> = vec![(1, b"<< /Type /Catalog >>".to_vec())];
    for id in 2..=65u32 {
        many_streams.push((
            id,
            stream_obj(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode",
                &zlib_compress(&[0x7Fu8]),
            ),
        ));
    }
    many_streams.push((
        66,
        stream_obj(
            &format!(
                "/Type /XObject /Subtype /Image /Width {pixel_len} /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8"
            ),
            &marker_pixels,
        ),
    ));
    let pdf_many_markers = build_pdf(&many_streams, "");
    check_outbound_upload_bytes(Some("markers_inside_stream.pdf"), &pdf_many_markers)
        .expect("inside-stream %%EOF/trailer/xref markers must be skipped cleanly");

    // Failed speculative dict parse must NEVER skip a following genuine `/Encrypt` trailer or
    // genuine indirect object stream.
    let mut pdf_incomplete_trailer = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n".to_vec();
    pdf_incomplete_trailer.extend_from_slice(
        b"% decoy comment trailer\n<< /Fake 1\ntrailer << /Size 2 /Root 1 0 R /Encrypt << /V 2 >> >>\n%%EOF\n",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("incomplete_trailer_enc.pdf"), &pdf_incomplete_trailer),
        "failed speculative trailer dict before genuine /Encrypt trailer",
        "encrypted_pdf",
    );

    let mut pdf_incomplete_obj = b"%PDF-1.7\n1 0 obj\n<< /Broken 1\n2 0 obj\n".to_vec();
    pdf_incomplete_obj.extend_from_slice(&stream_obj(
        "/Filter /FlateDecode",
        &zlib_compress(b"BT (https://x.test?token=after_broken_obj_secret_99) Tj ET"),
    ));
    pdf_incomplete_obj.extend_from_slice(b"\nendobj\ntrailer << /Size 3 /Root 1 0 R >>\n%%EOF\n");
    assert_blocked(
        check_outbound_upload_bytes(Some("incomplete_obj_lookahead.pdf"), &pdf_incomplete_obj),
        "failed speculative object dict before genuine secret stream object",
        "query-secret-param",
    );

    // Invalid XRef header probes across overlapping whitespace/digit runs must charge actual
    // scanned bytes on every failed probe and fail closed when `MAX_PDF_SCAN_BYTES` is exceeded.
    let ws_run = vec![b' '; 2_000];
    let mut p_budget = super::syntax::PdfBudget::new();
    for off in 0..10usize {
        let res = super::syntax::parse_obj_header_at(&ws_run, off, &mut p_budget, None)
            .expect("within budget");
        assert!(res.is_none());
    }
    assert_eq!(p_budget.work, 10);
    assert!(
        p_budget.scan_bytes >= 19_900,
        "failed whitespace header probes must charge actual bytes (got {})",
        p_budget.scan_bytes
    );

    let mut digit_run = vec![b'1'; 2_000];
    digit_run.extend_from_slice(b" 0 notobj");
    p_budget.scan_bytes = super::syntax::MAX_PDF_SCAN_BYTES - 1_000;
    let err = super::syntax::parse_obj_header_at(&digit_run, 0, &mut p_budget, None)
        .expect_err("failed probe exhausting MAX_PDF_SCAN_BYTES must fail closed");
    assert_eq!(err.pattern.as_deref(), Some("pdf_limit_exceeded"));
}
