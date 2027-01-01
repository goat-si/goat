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

/// Builds a valid RFC 1950 zlib stream using stored (uncompressed) blocks so its raw bytes
/// deterministically contain arbitrary ASCII substrings (like `query-secret-param`), matching
/// #8264 where high-entropy compressed image streams accidentally match text regexes.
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

fn build_minimal_jpeg(
    w: u16,
    h: u16,
    extra_segments: &[(u8, &[u8])],
    entropy_payload: &[u8],
) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8];
    for &(marker, body) in extra_segments {
        out.push(0xFF);
        out.push(marker);
        let len = (body.len() + 2) as u16;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(body);
    }
    // SOF0: precision=8, height, width, components=3
    out.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]);
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&[3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0]);
    // SOS
    out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x0C, 3, 1, 0, 2, 0, 3, 0, 0, 63, 0]);
    for &b in entropy_payload {
        out.push(b);
        if b == 0xFF {
            out.push(0x00);
        }
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

fn build_minimal_j2k(w: u32, h: u32, com_payload: Option<&[u8]>, tile_data: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, 0x4F, 0xFF, 0x51];
    // SIZ: Lsiz = 41 (1 component)
    out.extend_from_slice(&41u16.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // Rsiz
    out.extend_from_slice(&w.to_be_bytes()); // Xsiz
    out.extend_from_slice(&h.to_be_bytes()); // Ysiz
    out.extend_from_slice(&0u32.to_be_bytes()); // XOsiz
    out.extend_from_slice(&0u32.to_be_bytes()); // YOsiz
    out.extend_from_slice(&w.to_be_bytes()); // XTsiz
    out.extend_from_slice(&h.to_be_bytes()); // YTsiz
    out.extend_from_slice(&0u32.to_be_bytes()); // XTOsiz
    out.extend_from_slice(&0u32.to_be_bytes()); // YTOsiz
    out.extend_from_slice(&1u16.to_be_bytes()); // Csiz
    out.extend_from_slice(&[7, 1, 1]); // Ssiz, XRsiz, YRsiz
    if let Some(com) = com_payload {
        out.extend_from_slice(&[0xFF, 0x64]);
        let lcom = (com.len() + 4) as u16;
        out.extend_from_slice(&lcom.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes()); // Rcom = Latin
        out.extend_from_slice(com);
    }
    // SOT + SOD + tile_data + EOC
    let psot = (12 + 2 + tile_data.len()) as u32;
    out.extend_from_slice(&[0xFF, 0x90, 0x00, 0x0A, 0x00, 0x00]);
    out.extend_from_slice(&psot.to_be_bytes());
    out.extend_from_slice(&[0x00, 0x01]);
    out.extend_from_slice(&[0xFF, 0x93]);
    out.extend_from_slice(tile_data);
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

fn jp2_box(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(tag);
    out.extend_from_slice(body);
    out
}

fn build_minimal_jp2(w: u32, h: u32, extra_boxes: &[(&[u8; 4], &[u8])], j2k: &[u8]) -> Vec<u8> {
    let mut out = b"\x00\x00\x00\x0CjP  \r\n\x87\n".to_vec();
    out.extend_from_slice(&jp2_box(b"ftyp", b"jp2 \x00\x00\x00\x00jp2 "));
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&3u16.to_be_bytes());
    ihdr.extend_from_slice(&[7, 7, 0, 0]);
    let jp2h_body = jp2_box(b"ihdr", &ihdr);
    out.extend_from_slice(&jp2_box(b"jp2h", &jp2h_body));
    for &(tag, body) in extra_boxes {
        out.extend_from_slice(&jp2_box(tag, body));
    }
    out.extend_from_slice(&jp2_box(b"jp2c", j2k));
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
    let mut pixels = vec![0x42u8; 300]; // 10x10 RGB
    let faux = b"?token=accidental_compressed_bytes_123456";
    pixels[..faux.len()].copy_from_slice(faux);
    let flate_img = zlib_stored_block(&pixels);

    // 2. FlateDecode grayscale image with PNG Up predictor (/Predictor 12).
    let mut png_pred_rows = Vec::new();
    for _ in 0..4 {
        png_pred_rows.push(0u8); // filter=None
        png_pred_rows.extend_from_slice(&[0x11, 0x22, 0x33, 0x44]);
    }
    let flate_pred_img = zlib_compress(&png_pred_rows);

    // 3. DCTDecode JPEG whose entropy-coded scan bytes contain `?api_key=...` + valid ICC profile.
    let icc = build_valid_icc(b"sRGB IEC61966-2.1");
    let mut app2 = b"ICC_PROFILE\0\x01\x01".to_vec();
    app2.extend_from_slice(&icc);
    let jpeg_img = build_minimal_jpeg(8, 8, &[(0xE2, &app2)], b"?api_key=jpeg_entropy_noise_999");

    // 4. JPXDecode JP2 with omitted /ColorSpace & /BitsPerComponent (ISO 32000-1 Table 89).
    let j2k = build_minimal_j2k(8, 8, None, b"?secret=j2k_tile_noise_999");
    let jp2_img = build_minimal_jp2(8, 8, &[], &j2k);

    // 5. CCITTFaxDecode Group 4 (K = -1): 2x2 all-white -> two V(0) bits `11` + EOFB (24 bits).
    //    Bits: 1, 1, 000000000001, 000000000001 -> 0b1100_0000, 0b0000_0100, 0b0000_0000, 0b0100_0000.
    let ccitt_g4 = vec![0xC0, 0x04, 0x00, 0x40];

    // 6. RunLengthDecode 4x1 grayscale image + EOD (128).
    let rle_img = vec![3, 0x10, 0x20, 0x30, 0x40, 128];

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
                    "/Type /XObject /Subtype /Image /Width 8 /Height 8 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode",
                    &jpeg_img,
                ),
            ),
            (
                8,
                stream_obj(
                    "/Type /XObject /Subtype /Image /Width 8 /Height 8 /Filter /JPXDecode",
                    &jp2_img,
                ),
            ),
            (
                9,
                stream_obj(
                    "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 2 /Rows 2 >>",
                    &ccitt_g4,
                ),
            ),
            (
                10,
                stream_obj(
                    "/Type /XObject /Subtype /Image /Width 4 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /RunLengthDecode",
                    &rle_img,
                ),
            ),
        ],
        "",
    );

    check_outbound_upload_bytes(Some("report.pdf"), &pdf)
        .expect("benign multi-codec PDF matching query-secret-param in image streams must pass");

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
fn blocks_real_secrets_in_text_uris_metadata_cmaps_objstm_and_embedded_files() {
    // 1. Secret inside FlateDecode page content stream.
    let content_secret =
        zlib_compress(b"BT /F1 12 Tf (https://api.example.com?token=secret_value_123456) Tj ET");
    let pdf_content = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            ),
            (4, stream_obj("/Filter /FlateDecode", &content_secret)),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("content.pdf"), &pdf_content),
        "flate content stream secret",
        "query-secret-param",
    );

    // 2. Kerning-split TJ array secret.
    let tj_secret = zlib_compress(
        b"BT /F1 12 Tf [(https://x.test?api_ke) -15 (y=super_secret_token_999)] TJ ET",
    );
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
        "kerning split TJ secret",
        "query-secret-param",
    );

    // 3. Per-font ToUnicode CMap: Font F1 encodes `ghp_1234567890abcdefghij` via CIDs 0001..0018,
    //    while Font F2 reuses the SAME CIDs 0001..0018 for harmless spaces! Per-font scoping must
    //    prevent F2 from clobbering F1 and still catch F1's GitHub token.
    let secret_str = b"ghp_1234567890abcdefghij";
    let mut cmap1 = String::from("1 begincodespacerange\n<0001> <00FF>\nendcodespacerange\n");
    cmap1.push_str(&format!("{} beginbfchar\n", secret_str.len()));
    let mut hex_cids = String::new();
    for (i, &ch) in secret_str.iter().enumerate() {
        let cid = i + 1;
        cmap1.push_str(&format!("<{cid:04X}> <{:04X}>\n", ch));
        hex_cids.push_str(&format!("{cid:04X}"));
    }
    cmap1.push_str("endbfchar\n");
    let cmap2 = "1 beginbfrange\n<0001> <0020> <0020>\nendbfrange\n";
    let cmap_stream1 = zlib_compress(cmap1.as_bytes());
    let cmap_stream2 = zlib_compress(cmap2.as_bytes());
    let page_cmap = zlib_compress(
        format!("BT /F1 12 Tf <{hex_cids}> Tj /F2 12 Tf <00010002> Tj ET").as_bytes(),
    );
    let pdf_cmap = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 5 0 R /F2 6 0 R >> >> /Contents 4 0 R >>"
                    .to_vec(),
            ),
            (4, stream_obj("/Filter /FlateDecode", &page_cmap)),
            (5, b"<< /Type /Font /Subtype /Type0 /ToUnicode 7 0 R >>".to_vec()),
            (6, b"<< /Type /Font /Subtype /Type0 /ToUnicode 8 0 R >>".to_vec()),
            (7, stream_obj("/Filter /FlateDecode", &cmap_stream1)),
            (8, stream_obj("/Filter /FlateDecode", &cmap_stream2)),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("cmap.pdf"), &pdf_cmap),
        "per-font ToUnicode CMap secret",
        "github-token",
    );

    // 4. Link annotation /URI hex-encoded + UTF-16BE /Info /Title metadata.
    let uri_hex: String = b"https://example.com?secret=uri_link_secret_987654"
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    let pdf_uri = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (
                2,
                format!("<< /Subtype /Link /A << /S /URI /URI <{uri_hex}> >> >>").into_bytes(),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("uri.pdf"), &pdf_uri),
        "hex URI annotation secret",
        "query-secret-param",
    );

    let mut utf16_title = vec![0xFE, 0xFF];
    for u in "Report token=utf16_info_secret_12345".encode_utf16() {
        utf16_title.extend_from_slice(&u.to_be_bytes());
    }
    let mut info_dict = b"<< /Title <".to_vec();
    for b in utf16_title {
        info_dict.extend_from_slice(format!("{b:02X}").as_bytes());
    }
    info_dict.extend_from_slice(b"> >>");
    let pdf_meta = build_pdf(
        &[(1, b"<< /Type /Catalog >>".to_vec()), (2, info_dict)],
        "/Info 2 0 R",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("meta.pdf"), &pdf_meta),
        "UTF-16BE Info metadata secret",
        "secret-assignment",
    );

    // 5. Compressed /Type /ObjStm carrying a hidden /URI secret.
    let objstm_raw = b"9 0 << /S /URI /URI (https://x.test?token=objstm_hidden_999) >>";
    let objstm_z = zlib_compress(objstm_raw);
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

    // 6. Sensitive /Filespec filename + /EmbeddedFile secret payload.
    let pdf_filespec = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (2, b"<< /Type /Filespec /F (.env) >>".to_vec()),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("filespec.pdf"), &pdf_filespec),
        "sensitive Filespec filename",
        "sensitive_path",
    );

    let embedded_z = zlib_compress(b"OPENAI_API_KEY=sk-1234567890abcdefghijklmnop");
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

    // 7. XMP /Type /Metadata stream secret + incremental revision overwritten secret.
    let xmp_z = zlib_compress(b"<x:xmpmeta><dc:description>https://x.test?token=xmp_meta_999</dc:description></x:xmpmeta>");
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
        b"\n2 0 obj\n<< /Title (Redacted Clean Title) >>\nendobj\ntrailer << /Size 3 /Root 1 0 R /Info 2 0 R >>\n%%EOF\n",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("inc.pdf"), &inc_pdf),
        "overwritten incremental revision secret",
        "query-secret-param",
    );
}

#[test]
fn blocks_adversarial_image_spoofing_metadata_and_codec_smuggling() {
    // 1. Fake /Subtype /Image with mismatched Width/Height hiding a FlateDecode secret.
    let secret_z = zlib_compress(b"https://leak.test?token=spoofed_image_secret_999");
    let pdf_spoof = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Subtype /Image /Width 100 /Height 100 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode",
                    &secret_z,
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("spoof.pdf"), &pdf_spoof),
        "mismatched image dimensions",
        "query-secret-param",
    );

    // 2. Uncompressed /Subtype /Image is never exempted.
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
        "uncompressed image stream",
        "query-secret-param",
    );

    // 3. Validated FlateDecode image containing a high-confidence GitHub token in pixels.
    let mut pixels = vec![0x20u8; 60];
    let gh = b"ghp_1234567890abcdefghijklmnop";
    pixels[..gh.len()].copy_from_slice(gh);
    let pdf_hc = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Subtype /Image /Width 20 /Height 1 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode",
                    &zlib_compress(&pixels),
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("hc_img.pdf"), &pdf_hc),
        "high-confidence token inside validated image pixels",
        "github-token",
    );

    // 4. Validated FlateDecode image with trailing secret slack after zlib StreamEnd.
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
        "trailing zlib slack secret",
        "query-secret-param",
    );

    // 5. JPEG smuggling vectors: COM segment, spoofed APP2 ICC_PROFILE, valid ICC desc tag,
    //    reserved marker 0xF0, and GitHub token inside DQT segment.
    let jpeg_com = build_minimal_jpeg(4, 4, &[(0xFE, b"?token=jpeg_com_secret_999")], b"ok");
    let jpeg_fake_icc = build_minimal_jpeg(
        4,
        4,
        &[(0xE2, b"ICC_PROFILE\0\x01\x01?token=fake_icc_smuggle_999")],
        b"ok",
    );
    let mut real_icc_app2 = b"ICC_PROFILE\0\x01\x01".to_vec();
    real_icc_app2.extend_from_slice(&build_valid_icc(b"?token=icc_desc_secret_999"));
    let jpeg_icc_desc = build_minimal_jpeg(4, 4, &[(0xE2, &real_icc_app2)], b"ok");
    let jpeg_reserved = build_minimal_jpeg(4, 4, &[(0xF0, b"?token=jpeg_reserved_999")], b"ok");
    let jpeg_dqt_gh = build_minimal_jpeg(4, 4, &[(0xDB, b"ghp_1234567890abcdefghijklmnop")], b"ok");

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
                        "/Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode",
                        jpeg,
                    ),
                ),
            ],
            "",
        );
        assert_blocked(check_outbound_upload_bytes(Some("j.pdf"), &pdf), label, pat);
    }

    // 6. JPX smuggling vectors: J2K COM marker, JP2 xml box, and truncated fake jp2c.
    let j2k_com = build_minimal_j2k(4, 4, Some(b"?token=j2k_com_secret_999"), b"\x01\x02");
    let jp2_xml = build_minimal_jp2(
        4,
        4,
        &[(b"xml ", b"<x>?token=jp2_xml_secret_999</x>")],
        &build_minimal_j2k(4, 4, None, b"\x01"),
    );
    let jp2_fake_codestream =
        build_minimal_jp2(4, 4, &[], b"\xFF\x4F\xFF\x51?token=fake_jp2c_smuggle_999");
    for (label, payload) in [
        ("j2k COM", &j2k_com),
        ("jp2 xml box", &jp2_xml),
        ("jp2 fake jp2c", &jp2_fake_codestream),
    ] {
        let pdf = build_pdf(
            &[
                (1, b"<< /Type /Catalog >>".to_vec()),
                (
                    2,
                    stream_obj(
                        "/Subtype /Image /Width 4 /Height 4 /Filter /JPXDecode",
                        payload,
                    ),
                ),
            ],
            "",
        );
        assert_blocked(
            check_outbound_upload_bytes(Some("jpx.pdf"), &pdf),
            label,
            "query-secret-param",
        );
    }

    // 7. Unsupported filter (/JBIG2Decode) must fail closed.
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
fn blocks_polyglots_xref_differentials_and_resource_bombs() {
    // 1. Prefix secret + PDF + 4096-byte trailing padding (both bytes and on-disk file!).
    let base_pdf = build_pdf(&[(1, b"<< /Type /Catalog >>".to_vec())], "");
    let mut prefixed = b"prefix ?token=leading_prefix_secret_999\n".to_vec();
    prefixed.extend_from_slice(&base_pdf);
    prefixed.extend_from_slice(&vec![b' '; 4096]);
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

    // 2. Trailing secret after %%EOF.
    let mut trailed = base_pdf.clone();
    trailed.extend_from_slice(b"\n?token=trailing_after_eof_secret_999\n");
    assert_blocked(
        check_outbound_upload_bytes(Some("trailed.pdf"), &trailed),
        "trailing secret after %%EOF",
        "query-secret-param",
    );

    // 3. Stray unbalanced `(` wrapper before compressed stream object (must NOT swallow stream!).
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

    // 4. Bare `BI` without `EI` in content stream must NOT abort text scanning.
    let bi_stream =
        zlib_compress(b"BI /W 1 /H 1 BT [(https://x.test?tok) -10 (en=bi_bypass_999)] TJ ET");
    let pdf_bi = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            ),
            (4, stream_obj("/Filter /FlateDecode", &bi_stream)),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("bi.pdf"), &pdf_bi),
        "bare BI operator before TJ secret",
        "query-secret-param",
    );

    // 5. FlateDecode zip bomb in non-image stream (2 MiB of zeros compresses > 100x).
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

    // 6. Nested EmbeddedFile PDF depth overflow (> MAX_ARCHIVE_DEPTH).
    let mut nested = build_pdf(&[(1, b"<< /Type /Catalog >>".to_vec())], "");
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

    // 7. Encrypted PDF via /Encrypt in trailer.
    let pdf_enc = build_pdf(&[(1, b"<< /Type /Catalog >>".to_vec())], "/Encrypt 9 0 R");
    assert_blocked(
        check_outbound_upload_bytes(Some("enc.pdf"), &pdf_enc),
        "trailer /Encrypt",
        "encrypted_pdf",
    );

    // 8. Offset-0 embedded ZIP container smuggled inside validated FlateDecode image pixels.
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
        "embedded ZIP magic inside validated image pixels",
        "corrupt_archive",
    );

    // 9. PDF+ZIP polyglot: clean PDF prefix followed by a ZIP archive containing a secret.
    let mut zip_buf = std::io::Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zip_buf);
        zw.start_file("leak.txt", zip::write::SimpleFileOptions::default())
            .expect("zip start");
        zw.write_all(b"ghp_1234567890abcdefghijklmnop")
            .expect("zip write");
        zw.finish().expect("zip finish");
    }
    let mut polyglot = base_pdf.clone();
    polyglot.extend_from_slice(&zip_buf.into_inner());
    assert_blocked(
        check_outbound_upload_bytes(Some("polyglot.pdf"), &polyglot),
        "PDF+ZIP polyglot with secret in ZIP half",
        "github-token",
    );
}
