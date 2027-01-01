use crate::outbound_upload_guard::check_outbound_upload_bytes;
use crate::outbound_upload_pdf::tests::{assert_blocked, build_pdf, stream_obj, zlib_compress};

#[test]
fn allows_benign_nine_page_merged_pdf_with_page_local_f1_tounicode_cmaps() {
    let mut objs: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut kids = String::new();
    let mut next_id = 3u32;
    for page_idx in 0..9u32 {
        let (page_id, content_id, font_id, cmap_id) =
            (next_id, next_id + 1, next_id + 2, next_id + 3);
        next_id += 4;
        kids.push_str(&format!("{page_id} 0 R "));
        let ch = b'A' + (page_idx as u8);
        let cmap = format!("1 beginbfchar\n<0001> <{:04X}>\nendbfchar\n", ch);
        let content = b"BT /F1 12 Tf <0001> Tj ET";
        objs.push((
            page_id,
            format!(
                "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 {font_id} 0 R >> >> /Contents {content_id} 0 R >>"
            )
            .into_bytes(),
        ));
        objs.push((
            content_id,
            stream_obj("/Filter /FlateDecode", &zlib_compress(content)),
        ));
        objs.push((
            font_id,
            format!("<< /Type /Font /Subtype /Type0 /ToUnicode {cmap_id} 0 R >>").into_bytes(),
        ));
        objs.push((
            cmap_id,
            stream_obj("/Filter /FlateDecode", &zlib_compress(cmap.as_bytes())),
        ));
    }
    let mut all = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count 9 >>").into_bytes(),
        ),
    ];
    all.extend(objs);
    let pdf = build_pdf(&all, "");
    check_outbound_upload_bytes(Some("merged_9pages.pdf"), &pdf)
        .expect("benign 9-page merge with 9 page-local /F1 ToUnicode maps must pass");
}

#[test]
fn blocks_split_contents_direct_and_indirect_actualtext_kerning_revisions_and_cmap_bombs() {
    let secret_str = b"ghp_1234567890abcdefghij";
    let mut cmap1 = String::from("1 begincodespacerange\n<0001> <00FF>\nendcodespacerange\n");
    cmap1.push_str(&format!("{} beginbfchar\n", secret_str.len()));
    let (mut hex_a, mut hex_b) = (String::new(), String::new());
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

    // 1. Direct /Contents array `[4 0 R 5 0 R]` preserving /F1 CMap across stream boundary.
    let pdf_direct = build_pdf(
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
        check_outbound_upload_bytes(Some("split_direct.pdf"), &pdf_direct),
        "direct /Contents array with inherited /F1 CMap",
        "github-token",
    );

    // 2. Indirect /Contents array (`10 0 obj [4 0 R 5 0 R] endobj`).
    let pdf_indirect = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 6 0 R /F2 7 0 R >> >> /Contents 10 0 R >>"
                    .to_vec(),
            ),
            (4, stream_obj("/Filter /FlateDecode", &s1)),
            (5, stream_obj("/Filter /FlateDecode", &s2)),
            (6, b"<< /Type /Font /Subtype /Type0 /ToUnicode 8 0 R >>".to_vec()),
            (7, b"<< /Type /Font /Subtype /Type0 /ToUnicode 9 0 R >>".to_vec()),
            (8, stream_obj("/Filter /FlateDecode", &zlib_compress(cmap1.as_bytes()))),
            (9, stream_obj("/Filter /FlateDecode", &zlib_compress(cmap2.as_bytes()))),
            (10, b"[4 0 R 5 0 R]".to_vec()),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("split_indirect.pdf"), &pdf_indirect),
        "indirect /Contents array with inherited /F1 CMap",
        "github-token",
    );

    // 3. UTF-16BE /ActualText inside BDC marked-content property dict.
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

    // 4. Kerning-split TJ + earlier revision kerning-split overwritten by clean update.
    let old_stream = zlib_compress(b"BT [(https://x.test?tok) -20 (en=old_rev_kerning_999)] TJ ET");
    let new_stream = zlib_compress(b"BT (Clean Updated Page) Tj ET");
    let mut pdf_inc_kern = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            ),
            (4, stream_obj("/Filter /FlateDecode", &old_stream)),
        ],
        "",
    );
    pdf_inc_kern.extend_from_slice(b"\n4 0 obj\n");
    pdf_inc_kern.extend_from_slice(&stream_obj("/Filter /FlateDecode", &new_stream));
    pdf_inc_kern.extend_from_slice(b"\nendobj\ntrailer << /Size 5 /Root 1 0 R >>\n%%EOF\n");
    assert_blocked(
        check_outbound_upload_bytes(Some("inc_kern.pdf"), &pdf_inc_kern),
        "earlier revision kerning-split content stream",
        "query-secret-param",
    );

    // 5. Bare `BI` without `EI` before TJ secret.
    let bi_z = zlib_compress(b"BI /W 1 /H 1 BT [(https://x.test?tok) -10 (en=bi_999)] TJ ET");
    let pdf_bi = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
            ),
            (4, stream_obj("/Filter /FlateDecode", &bi_z)),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("bi.pdf"), &pdf_bi),
        "bare BI operator before TJ secret",
        "query-secret-param",
    );

    // 6. Oversized ToUnicode CMap destination (> 64 bytes) fails closed.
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
}
