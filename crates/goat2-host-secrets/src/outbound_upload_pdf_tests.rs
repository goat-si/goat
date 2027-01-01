use std::io::Write;
use std::path::Path;

use flate2::Compression;
use flate2::write::ZlibEncoder;

use crate::outbound_upload_guard::{
    ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, OutboundUploadViolation, check_outbound_upload_bytes,
    check_outbound_upload_file,
};

fn zlib_compress(data: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data).expect("zlib write");
    enc.finish().expect("zlib finish")
}

/// Builds a valid RFC 1950 zlib stream using stored blocks so its raw bytes deterministically
/// contain arbitrary ASCII substrings (like `query-secret-param`), matching #8264.
fn zlib_stored_block(data: &[u8]) -> Vec<u8> {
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

fn build_pdf(objects: &[(u32, Vec<u8>)], trailer_extra: &str) -> Vec<u8> {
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

fn stream_obj(dict_entries: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict_entries} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

fn assert_blocked(res: Result<(), OutboundUploadViolation>, label: &str, expected_pat: &str) {
    let err = res.expect_err(&format!("{label}: expected block"));
    assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, "{label}");
    assert_eq!(
        err.pattern.as_deref(),
        Some(expected_pat),
        "{label}: unexpected pattern in {err:?}"
    );
}

/// Builds a spec-compliant ITU-T T.81 baseline grayscale JPEG (valid DQT, DC/AC DHT, SOF0, SOS,
/// Huffman-coded 8x8 MCUs, EOI) decodable by `zune-jpeg` in strict mode and libjpeg/GdkPixbuf.
fn build_valid_jpeg(w: u16, h: u16, extra_segments: &[(u8, &[u8])]) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8];
    for &(marker, body) in extra_segments {
        out.push(0xFF);
        out.push(marker);
        out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(body);
    }
    // DQT table 0 (8-bit precision, 64 quantization values = 16)
    out.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x43, 0x00]);
    out.extend_from_slice(&[16u8; 64]);
    // SOF0: 8-bit, height, width, 1 component (DeviceGray)
    out.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&[1, 1, 0x11, 0]);
    // DHT DC table 0: bit `0` -> symbol 0 (DC diff = 0)
    out.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x14, 0x00, 1]);
    out.extend_from_slice(&[0u8; 15]);
    out.push(0x00);
    // DHT AC table 0: bit `0` -> symbol 0x00 (EOB)
    out.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x14, 0x10, 1]);
    out.extend_from_slice(&[0u8; 15]);
    out.push(0x00);
    // SOS: 1 component (id=1, dc=0, ac=0)
    out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 63, 0]);
    // Each 8x8 MCU needs 2 zero bits (`0` DC=0, `0` AC=EOB); pad trailing bits with 1s.
    let mcus = usize::from(w).div_ceil(8) * usize::from(h).div_ceil(8);
    let total_bits = mcus * 2;
    let full_zero_bytes = total_bits / 8;
    out.resize(out.len() + full_zero_bytes, 0x00);
    let rem = total_bits % 8;
    if rem != 0 {
        out.push((1u8 << (8 - rem)) - 1);
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

/// Builds a synthetic marker-only JPEG missing DQT/DHT with arbitrary bytes after SOS.
fn build_fake_marker_only_jpeg(w: u16, h: u16, fake_scan_bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08];
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&[1, 1, 0x11, 0, 0xFF, 0xDA, 0x00, 0x08, 1, 1, 0, 0, 63, 0]);
    out.extend_from_slice(fake_scan_bytes);
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

fn build_valid_icc(desc_text: &[u8]) -> Vec<u8> {
    let mut desc_payload = b"desc\x00\x00\x00\x00".to_vec();
    desc_payload.extend_from_slice(&((desc_text.len() + 1) as u32).to_be_bytes());
    desc_payload.extend_from_slice(desc_text);
    desc_payload.push(0);
    let tag_off = 144u32;
    let total_len = tag_off as usize + desc_payload.len();
    let mut profile = vec![0u8; tag_off as usize];
    profile[0..4].copy_from_slice(&(total_len as u32).to_be_bytes());
    profile[36..40].copy_from_slice(b"acsp");
    profile[128..132].copy_from_slice(&1u32.to_be_bytes());
    profile[132..136].copy_from_slice(b"desc");
    profile[136..140].copy_from_slice(&tag_off.to_be_bytes());
    profile[140..144].copy_from_slice(&(desc_payload.len() as u32).to_be_bytes());
    profile.extend_from_slice(&desc_payload);
    profile
}

#[test]
fn allows_benign_pdf_compressed_image_codecs_including_issue_8264_repro() {
    // 1. Exact #8264 repro: FlateDecode RGB image whose compressed stream bytes accidentally
    //    contain a `query-secret-param` match (`?token=...`).
    let mut pixels = vec![0x42u8; 300];
    let faux = b"?token=accidental_compressed_bytes_123456";
    pixels[..faux.len()].copy_from_slice(faux);
    let flate_img = zlib_stored_block(&pixels);

    // 2. FlateDecode grayscale image with PNG predictor (/Predictor 12).
    let mut png_pred_rows = Vec::new();
    for _ in 0..4 {
        png_pred_rows.push(0u8);
        png_pred_rows.extend_from_slice(&[0x11, 0x22, 0x33, 0x44]);
    }
    let flate_pred_img = zlib_compress(&png_pred_rows);

    // 3. Real spec-compliant DCTDecode JPEG (decoded by zune-jpeg) + valid APP2 ICC profile.
    let icc = build_valid_icc(b"sRGB IEC61966-2.1");
    let mut app2 = b"ICC_PROFILE\0\x01\x01".to_vec();
    app2.extend_from_slice(&icc);
    let jpeg_img = build_valid_jpeg(8, 8, &[(0xE2, &app2)]);

    // 4. CCITTFaxDecode Group 4 (K = -1): 2x2 all-white -> two V(0) bits `11` + EOFB.
    let ccitt_g4 = vec![0xC0, 0x04, 0x00, 0x40];

    // 5. RunLengthDecode 4x1 grayscale image + EOD (128).
    let rle_img = vec![3, 0x10, 0x20, 0x30, 0x40, 128];

    // 6. Clean JPXDecode stream (keeps full AllText scope; benign bytes still pass).
    let clean_jpx = b"\x00\x00\x00\x0CjP  \r\n\x87\n\x00\x00\x00\x14ftypjp2 \x00\x00\x00\x00jp2 ";

    // 7. Clean FlateDecode page content stream.
    let page_stream = zlib_compress(b"BT /F1 12 Tf (Quarterly Report 2027) Tj ET");

    let pdf = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            ),
            (4, stream_obj("/Filter /FlateDecode", &page_stream)),
            (
                5,
                stream_obj(
                    "/Type /XObject /Subtype /Image /Width 10 /Height 10 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode",
                    &flate_img,
                ),
            ),
            (
                6,
                stream_obj(
                    "/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /DecodeParms << /Predictor 12 /Colors 1 /BitsPerComponent 8 /Columns 4 >>",
                    &flate_pred_img,
                ),
            ),
            (
                7,
                stream_obj(
                    "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode",
                    &jpeg_img,
                ),
            ),
            (
                8,
                stream_obj(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 2 /Rows 2 >>",
                    &ccitt_g4,
                ),
            ),
            (
                9,
                stream_obj(
                    "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /RunLengthDecode",
                    &rle_img,
                ),
            ),
            (
                10,
                stream_obj(
                    "/Type /XObject /Subtype /Image /Width 8 /Height 8 /Filter /JPXDecode",
                    clean_jpx,
                ),
            ),
        ],
        "",
    );

    check_outbound_upload_bytes(Some("report.pdf"), &pdf).expect(
        "benign multi-codec PDF matching query-secret-param in FlateDecode image must pass",
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("report.pdf");
    std::fs::write(&path, &pdf).expect("write pdf");
    check_outbound_upload_file(&path).expect("benign on-disk PDF must pass");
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
fn blocks_real_secrets_in_text_uris_metadata_cmaps_contents_arrays_actualtext_and_objstm() {
    // 1. Ordered /Contents array [4 0 R 5 0 R] preserving /F1 font state and split text.
    let secret_str = b"ghp_1234567890abcdefghij";
    let mut cmap1 = String::from("1 begincodespacerange\n<0001> <00FF>\nendcodespacerange\n");
    cmap1.push_str(&format!("{} beginbfchar\n", secret_str.len()));
    let mut hex_a = String::new();
    let mut hex_b = String::new();
    for (i, &ch) in secret_str.iter().enumerate() {
        let cid = i + 1;
        cmap1.push_str(&format!("<{cid:04X}> <{:04X}>\n", ch));
        if i < 10 {
            hex_a.push_str(&format!("{cid:04X}"));
        } else {
            hex_b.push_str(&format!("{cid:04X}"));
        }
    }
    cmap1.push_str("endbfchar\n");
    let cmap2 = "1 beginbfrange\n<0001> <0020> <0020>\nendbfrange\n";
    let s1 = zlib_compress(format!("BT /F1 12 Tf <{hex_a}> Tj").as_bytes());
    let s2 = zlib_compress(format!("<{hex_b}> Tj /F2 12 Tf <0001> Tj ET").as_bytes());
    let pdf_split = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 6 0 R /F2 7 0 R >> >> /Contents [4 0 R 5 0 R] >>"
                    .to_vec(),
            ),
            (4, stream_obj("/Filter /FlateDecode", &s1)),
            (5, stream_obj("/Filter /FlateDecode", &s2)),
            (6, b"<< /Type /Font /Subtype /Type0 /ToUnicode 8 0 R >>".to_vec()),
            (7, b"<< /Type /Font /Subtype /Type0 /ToUnicode 9 0 R >>".to_vec()),
            (8, stream_obj("/Filter /FlateDecode", &zlib_compress(cmap1.as_bytes()))),
            (9, stream_obj("/Filter /FlateDecode", &zlib_compress(cmap2.as_bytes()))),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("split_contents.pdf"), &pdf_split),
        "split /Contents array with inherited /F1 CMap",
        "github-token",
    );

    // 2. UTF-16BE /ActualText inside BDC marked-content property dict.
    let mut actual_hex = String::from("FEFF");
    for u in "https://x.test?token=actual_text_secret_999".encode_utf16() {
        actual_hex.push_str(&format!("{u:04X}"));
    }
    let bdc_stream = zlib_compress(
        format!("/Span << /ActualText <{actual_hex}> >> BDC BT (ok) Tj ET EMC").as_bytes(),
    );
    let pdf_actual = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            ),
            (4, stream_obj("/Filter /FlateDecode", &bdc_stream)),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("actualtext.pdf"), &pdf_actual),
        "UTF-16BE /ActualText inside BDC",
        "query-secret-param",
    );

    // 3. Kerning-split TJ array + hex /URI + UTF-16BE /Info /Title + XMP + incremental revision.
    let tj_secret = zlib_compress(b"BT [(https://x.test?api_ke) -15 (y=super_secret_999)] TJ ET");
    let pdf_tj = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            ),
            (4, stream_obj("/Filter /FlateDecode", &tj_secret)),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("kerning.pdf"), &pdf_tj),
        "kerning split TJ",
        "query-secret-param",
    );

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

    // 4. Indirect /Filespec << /F 9 0 R >> pointing to `(.env)` AND /EmbeddedFile secret.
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
fn blocks_role_confusion_marker_only_jpeg_jpx_smuggle_and_codec_attacks() {
    // 1. Role confusion: valid FlateDecode image ALSO referenced as /Filespec /EF attachment.
    let mut pixels = vec![0x42u8; 300];
    let faux = b"?token=smuggled_via_ef_image_role_999";
    pixels[..faux.len()].copy_from_slice(faux);
    let flate_img = zlib_stored_block(&pixels);
    let pdf_ef_role = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                b"<< /Type /Filespec /F (report.txt) /EF << /F 5 0 R >> >>".to_vec(),
            ),
            (
                5,
                stream_obj(
                    "/Subtype /Image /Width 10 /Height 10 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode",
                    &flate_img,
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("ef_role.pdf"), &pdf_ef_role),
        "image referenced by /EF attachment role",
        "query-secret-param",
    );

    // 2. Role confusion: valid FlateDecode image ALSO referenced by Page /Contents.
    let pdf_contents_role = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>".to_vec(),
            ),
            (
                5,
                stream_obj(
                    "/Subtype /Image /Width 10 /Height 10 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode",
                    &flate_img,
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("contents_role.pdf"), &pdf_contents_role),
        "image referenced by Page /Contents role",
        "query-secret-param",
    );

    // 3. Synthetic marker-only JPEG (missing DQT/DHT) smuggling `?api_key=...` after SOS.
    let fake_jpeg = build_fake_marker_only_jpeg(8, 8, b"?api_key=marker_only_jpeg_bypass_999");
    let pdf_fake_jpeg = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode",
                    &fake_jpeg,
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("fake_jpeg.pdf"), &pdf_fake_jpeg),
        "marker-only JPEG missing DQT/DHT",
        "query-secret-param",
    );

    // 4. Real valid JPEG with secrets in COM, spoofed ICC, valid ICC desc, reserved F0, DQT token.
    let jpeg_com = build_valid_jpeg(8, 8, &[(0xFE, b"?token=jpeg_com_secret_999")]);
    let jpeg_fake_icc = build_valid_jpeg(
        8,
        8,
        &[(0xE2, b"ICC_PROFILE\0\x01\x01?token=fake_icc_smuggle_999")],
    );
    let mut real_icc_app2 = b"ICC_PROFILE\0\x01\x01".to_vec();
    real_icc_app2.extend_from_slice(&build_valid_icc(b"?token=icc_desc_secret_999"));
    let jpeg_icc_desc = build_valid_jpeg(8, 8, &[(0xE2, &real_icc_app2)]);
    let jpeg_reserved = build_valid_jpeg(8, 8, &[(0xF0, b"?token=jpeg_reserved_999")]);
    let jpeg_dqt_gh = build_valid_jpeg(8, 8, &[(0xDB, b"ghp_1234567890abcdefghijklmnop")]);
    for (label, jpeg, pat) in [
        ("jpeg COM", &jpeg_com, "query-secret-param"),
        ("jpeg fake ICC", &jpeg_fake_icc, "query-secret-param"),
        ("jpeg ICC desc", &jpeg_icc_desc, "query-secret-param"),
        ("jpeg reserved F0", &jpeg_reserved, "query-secret-param"),
        ("jpeg DQT token", &jpeg_dqt_gh, "github-token"),
    ] {
        let pdf = build_pdf(
            &[
                (1, b"<< /Type /Catalog >>".to_vec()),
                (
                    2,
                    stream_obj(
                        "/Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /DCTDecode",
                        jpeg,
                    ),
                ),
            ],
            "",
        );
        assert_blocked(check_outbound_upload_bytes(Some("j.pdf"), &pdf), label, pat);
    }

    // 5. JPXDecode keeps full AllText scope so fake J2K/JP2 with `?token=...` is ALWAYS blocked.
    let pdf_jpx_smuggle = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Subtype /Image /Width 8 /Height 8 /Filter /JPXDecode",
                    b"\xFF\x4F\xFF\x51?token=jpx_smuggle_secret_999\xFF\xD9",
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("jpx_smuggle.pdf"), &pdf_jpx_smuggle),
        "JPXDecode full AllText scan",
        "query-secret-param",
    );

    // 6. Uncompressed /Subtype /Image, mismatched dimensions, trailing zlib slack, and JBIG2.
    let pdf_uncomp = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Subtype /Image /Width 10 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8",
                    b"?token=uncompressed_img_secret_1234",
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("uncomp.pdf"), &pdf_uncomp),
        "uncompressed image",
        "query-secret-param",
    );

    let mut with_slack = zlib_compress(&[0x55u8; 12]);
    with_slack.extend_from_slice(b"?token=trailing_zlib_slack_secret");
    let pdf_slack = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode",
                    &with_slack,
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("slack.pdf"), &pdf_slack),
        "trailing zlib slack",
        "query-secret-param",
    );

    let pdf_jbig2 = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceGray /BitsPerComponent 1 /Filter /JBIG2Decode",
                    b"\x00\x01\x02\x03",
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("jbig2.pdf"), &pdf_jbig2),
        "unsupported JBIG2 filter",
        "unscannable_pdf_stream",
    );
}

#[test]
fn blocks_filter_ambiguity_xref_closure_ccitt_zero_progress_objstm_dups_and_polyglots() {
    // 1. Unresolved /Filter 99 0 R must fail closed (never treated as uncompressed!).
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

    // 2. Duplicate/ambiguous /Filter object across revisions must fail closed.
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

    // 3. Intermediate filter stage high-confidence secret (`[/ASCIIHexDecode /FlateDecode]`):
    //    ASCIIHex decodes to a token followed by garbage -> caught on intermediate/raw scan!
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

    // 4. Duplicate /ObjStm offsets must be rejected as corrupt_pdf_stream (no clone bomb).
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

    // 5. CCITT G4 zero-progress horizontal mode (`001` + white 0 `00110101` + black 0 `0000110111`).
    //    Bits: 001_00110_101_00001_10111_000 -> [0x26, 0xA1, 0xB8]
    let pdf_ccitt_loop = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Subtype /Image /Width 16 /Height 1 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 16 /Rows 1 >>",
                    &[0x26, 0xA1, 0xB8],
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("ccitt_zero.pdf"), &pdf_ccitt_loop),
        "CCITT G4 zero-progress horizontal mode",
        "corrupt_pdf_stream",
    );

    // 6. Oversized ToUnicode CMap destination (> 64 bytes) fails closed with pdf_limit_exceeded.
    let big_dst = "0041".repeat(40);
    let big_cmap = format!("1 beginbfchar\n<01> <{big_dst}>\nendbfchar\n");
    let pdf_big_cmap = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj("/Filter /FlateDecode", &zlib_compress(big_cmap.as_bytes())),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("big_cmap.pdf"), &pdf_big_cmap),
        "oversized CMap destination",
        "pdf_limit_exceeded",
    );

    // 7. Prefix secret + PDF + 4096-byte trailing padding (bytes & on-disk file), trailing secret,
    //    stray `(` wrapper, FlateDecode ratio bomb, embedded ZIP in image, and PDF+ZIP polyglot.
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

    let mut zip_pixels = b"PK\x03\x04\x14\x00\x00\x00\x00\x00\x00\x00".to_vec();
    zip_pixels.resize(48, 0);
    let pdf_zip_in_img = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode",
                    &zlib_compress(&zip_pixels),
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("zip_in_img.pdf"), &pdf_zip_in_img),
        "embedded ZIP magic inside image pixels",
        "corrupt_archive",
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
}
