use crate::outbound_upload_guard::{check_outbound_upload_bytes, check_outbound_upload_file};
use crate::outbound_upload_pdf::tests::{
    assert_blocked, build_pdf, stream_obj, zlib_compress, zlib_stored_block,
};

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
    out.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x43, 0x00]);
    out.extend_from_slice(&[16u8; 64]);
    out.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&[1, 1, 0x11, 0]);
    out.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x14, 0x00, 1]);
    out.extend_from_slice(&[0u8; 15]);
    out.push(0x00);
    out.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x14, 0x10, 1]);
    out.extend_from_slice(&[0u8; 15]);
    out.push(0x00);
    out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 63, 0]);
    let mcus = usize::from(w).div_ceil(8) * usize::from(h).div_ceil(8);
    let total_bits = mcus * 2;
    out.resize(out.len() + total_bits / 8, 0x00);
    let rem = total_bits % 8;
    if rem != 0 {
        out.push((1u8 << (8 - rem)) - 1);
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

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
    let mut pixels = vec![0x42u8; 300];
    let faux = b"?token=accidental_compressed_bytes_123456";
    pixels[..faux.len()].copy_from_slice(faux);
    let flate_img = zlib_stored_block(&pixels);

    let mut png_pred_rows = Vec::new();
    for _ in 0..4 {
        png_pred_rows.push(0u8);
        png_pred_rows.extend_from_slice(&[0x11, 0x22, 0x33, 0x44]);
    }
    let flate_pred_img = zlib_compress(&png_pred_rows);

    let icc = build_valid_icc(b"sRGB IEC61966-2.1");
    let mut app2 = b"ICC_PROFILE\0\x01\x01".to_vec();
    app2.extend_from_slice(&icc);
    let jpeg_img = build_valid_jpeg(8, 8, &[(0xE2, &app2)]);

    let ccitt_g4 = vec![0xC0, 0x04, 0x00, 0x40];
    let rle_img = vec![3, 0x10, 0x20, 0x30, 0x40, 128];
    let clean_jpx = b"\x00\x00\x00\x0CjP  \r\n\x87\n\x00\x00\x00\x14ftypjp2 \x00\x00\x00\x00jp2 ";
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
fn blocks_role_confusion_marker_only_jpeg_jpx_ccitt_and_image_smuggling() {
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

    let pdf_nested_ef = build_pdf(
        &[
            (
                1,
                b"<< /Type /Catalog /Names << /EmbeddedFiles << /Names [(a) << /Type /Filespec /F (a.txt) /EF << /F 5 0 R >> >>] >> >> >>"
                    .to_vec(),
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
        check_outbound_upload_bytes(Some("nested_ef.pdf"), &pdf_nested_ef),
        "nested direct /EF referencing /Subtype /Image",
        "query-secret-param",
    );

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

    let pdf_dims = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Subtype /Image /Width 100 /Height 100 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode",
                    &zlib_compress(b"https://leak.test?token=spoofed_dim_secret_999"),
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("dims.pdf"), &pdf_dims),
        "mismatched image dimensions",
        "query-secret-param",
    );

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

    let pdf_ccitt_early = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                2,
                stream_obj(
                    "/Subtype /Image /Width 2 /Height 4 /ImageMask true /Filter /CCITTFaxDecode /DecodeParms << /K -1 /Columns 2 >>",
                    &[0x80, 0x08, 0x00, 0x80],
                ),
            ),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("ccitt_early.pdf"), &pdf_ccitt_early),
        "CCITT G4 early termination before Height",
        "corrupt_pdf_stream",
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
