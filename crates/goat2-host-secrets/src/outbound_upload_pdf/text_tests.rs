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
    let (p10, c10, f10) = (next_id, next_id + 1, next_id + 2);
    kids.push_str(&format!("{p10} 0 R "));
    objs.push((
        p10,
        format!(
            "<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 {f10} 0 R >> >> /Contents {c10} 0 R >>"
        )
        .into_bytes(),
    ));
    objs.push((
        c10,
        stream_obj(
            "/Filter /FlateDecode",
            &zlib_compress(b"BT /F1 12 Tf (Plain Helvetica Summary Page) Tj ET"),
        ),
    ));
    objs.push((
        f10,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ));
    let mut all = vec![
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (
            2,
            format!("<< /Type /Pages /Kids [{kids}] /Count 10 >>").into_bytes(),
        ),
    ];
    all.extend(objs);
    let pdf = build_pdf(&all, "");
    check_outbound_upload_bytes(Some("merged_10pages.pdf"), &pdf).expect(
        "benign 10-page merge with 9 CMap /F1 pages + 1 plain Helvetica /F1 page must pass",
    );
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

    // 7. Three-revision incremental update (Rev0: A0+B0 clean, Rev1: A1+B0 forms split secret,
    //    Rev2: A1+B1 clean): revision-consistent snapshot reconstruction MUST catch Rev1 A1+B0!
    let a0 = zlib_compress(b"BT (hello ) Tj");
    let b0 = zlib_compress(b"(en=mid_rev_secret_999) Tj ET");
    let a1 = zlib_compress(b"BT (https://x.test?tok) Tj");
    let b1 = zlib_compress(b"(clean_end) Tj ET");
    let mut pdf_3rev = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents [4 0 R 5 0 R] >>".to_vec(),
            ),
            (4, stream_obj("/Filter /FlateDecode", &a0)),
            (5, stream_obj("/Filter /FlateDecode", &b0)),
        ],
        "",
    );
    pdf_3rev.extend_from_slice(b"\n4 0 obj\n");
    pdf_3rev.extend_from_slice(&stream_obj("/Filter /FlateDecode", &a1));
    pdf_3rev.extend_from_slice(b"\nendobj\ntrailer << /Size 6 /Root 1 0 R >>\n%%EOF\n");
    pdf_3rev.extend_from_slice(b"\n5 0 obj\n");
    pdf_3rev.extend_from_slice(&stream_obj("/Filter /FlateDecode", &b1));
    pdf_3rev.extend_from_slice(b"\nendobj\ntrailer << /Size 6 /Root 1 0 R >>\n%%EOF\n");
    assert_blocked(
        check_outbound_upload_bytes(Some("three_rev.pdf"), &pdf_3rev),
        "intermediate revision A1+B0 split secret",
        "query-secret-param",
    );

    // 8. Three alternate CMap revisions for the same font: secret in CMap #2 must NOT be
    //    interleaved with CMap #3's glyphs.
    let mut cm_b = String::from("1 begincodespacerange\n<0001> <00FF>\nendcodespacerange\n");
    cm_b.push_str(&format!("{} beginbfchar\n", secret_str.len()));
    let mut hex_all = String::new();
    for (i, &ch) in secret_str.iter().enumerate() {
        let cid = i + 1;
        cm_b.push_str(&format!("<{cid:04X}> <{:04X}>\n", ch));
        hex_all.push_str(&format!("{cid:04X}"));
    }
    cm_b.push_str("endbfchar\n");
    let cm_a = "1 beginbfrange\n<0001> <0030> <0041>\nendbfrange\n";
    let cm_c = "1 beginbfrange\n<0001> <0030> <0061>\nendbfrange\n";
    let mut pdf_3cmap = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
                    .to_vec(),
            ),
            (
                4,
                stream_obj(
                    "/Filter /FlateDecode",
                    &zlib_compress(format!("BT /F1 12 Tf <{hex_all}> Tj ET").as_bytes()),
                ),
            ),
            (5, b"<< /Type /Font /Subtype /Type0 /ToUnicode 6 0 R >>".to_vec()),
            (
                6,
                stream_obj("/Filter /FlateDecode", &zlib_compress(cm_a.as_bytes())),
            ),
        ],
        "",
    );
    pdf_3cmap.extend_from_slice(b"\n6 0 obj\n");
    pdf_3cmap.extend_from_slice(&stream_obj(
        "/Filter /FlateDecode",
        &zlib_compress(cm_b.as_bytes()),
    ));
    pdf_3cmap.extend_from_slice(b"\nendobj\ntrailer << /Size 7 /Root 1 0 R >>\n%%EOF\n");
    pdf_3cmap.extend_from_slice(b"\n6 0 obj\n");
    pdf_3cmap.extend_from_slice(&stream_obj(
        "/Filter /FlateDecode",
        &zlib_compress(cm_c.as_bytes()),
    ));
    pdf_3cmap.extend_from_slice(b"\nendobj\ntrailer << /Size 7 /Root 1 0 R >>\n%%EOF\n");
    assert_blocked(
        check_outbound_upload_bytes(Some("three_cmap.pdf"), &pdf_3cmap),
        "non-interleaved alternate CMap #2 secret",
        "github-token",
    );

    // 9. Mixed-font cross-run alternate CMap test: `/F0 (https://x.test?) Tj /F1 <0001..0006> Tj
    //    /F0 (secret_val_999) Tj` where `/F1` has duplicate `/ToUnicode` keys mapping to `clean=`
    //    vs `token=`: surrounding `/F0` runs MUST stay attached to BOTH interpretations!
    let cm_clean = "6 beginbfchar\n<0001> <0063>\n<0002> <006C>\n<0003> <0065>\n<0004> <0061>\n<0005> <006E>\n<0006> <003D>\nendbfchar\n";
    let cm_token = "6 beginbfchar\n<0001> <0074>\n<0002> <006F>\n<0003> <006B>\n<0004> <0065>\n<0005> <006E>\n<0006> <003D>\nendbfchar\n";
    let mixed_stream = zlib_compress(
        b"BT /F0 12 Tf (https://x.test?) Tj /F1 12 Tf <000100020003000400050006> Tj /F0 12 Tf (cross_run_secret_999) Tj ET",
    );
    let pdf_cross_run = build_pdf(
        &[
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F0 5 0 R /F1 6 0 R >> >> /Contents 4 0 R >>"
                    .to_vec(),
            ),
            (4, stream_obj("/Filter /FlateDecode", &mixed_stream)),
            (5, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec()),
            (
                6,
                b"<< /Type /Font /Subtype /Type0 /ToUnicode 7 0 R /ToUnicode 8 0 R >>".to_vec(),
            ),
            (7, stream_obj("/Filter /FlateDecode", &zlib_compress(cm_clean.as_bytes()))),
            (8, stream_obj("/Filter /FlateDecode", &zlib_compress(cm_token.as_bytes()))),
        ],
        "",
    );
    assert_blocked(
        check_outbound_upload_bytes(Some("cross_run_alt_cmap.pdf"), &pdf_cross_run),
        "cross-run mixed-font alternate CMap preserves surrounding runs",
        "query-secret-param",
    );

    // 10. Unchanged Form XObject whose ToUnicode CMap changes in Rev 1 (`cm_b` secret) and
    //     reverts in Rev 2 (`cm_c` clean): Form MUST be scanned at EVERY applicable cutoff!
    let mut pdf_form_3rev = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                4,
                stream_obj(
                    "/Type /XObject /Subtype /Form /Resources << /Font << /F1 5 0 R >> >> /Filter /FlateDecode",
                    &zlib_compress(format!("BT /F1 12 Tf <{hex_all}> Tj ET").as_bytes()),
                ),
            ),
            (
                5,
                b"<< /Type /Font /Subtype /Type0 /ToUnicode 6 0 R >>".to_vec(),
            ),
            (
                6,
                stream_obj("/Filter /FlateDecode", &zlib_compress(cm_a.as_bytes())),
            ),
        ],
        "",
    );
    pdf_form_3rev.extend_from_slice(b"\n6 0 obj\n");
    pdf_form_3rev.extend_from_slice(&stream_obj(
        "/Filter /FlateDecode",
        &zlib_compress(cm_b.as_bytes()),
    ));
    pdf_form_3rev.extend_from_slice(b"\nendobj\ntrailer << /Size 7 /Root 1 0 R >>\n%%EOF\n");
    pdf_form_3rev.extend_from_slice(b"\n6 0 obj\n");
    pdf_form_3rev.extend_from_slice(&stream_obj(
        "/Filter /FlateDecode",
        &zlib_compress(cm_c.as_bytes()),
    ));
    pdf_form_3rev.extend_from_slice(b"\nendobj\ntrailer << /Size 7 /Root 1 0 R >>\n%%EOF\n");
    assert_blocked(
        check_outbound_upload_bytes(Some("form_3rev_cmap.pdf"), &pdf_form_3rev),
        "unchanged Form XObject with later ToUnicode CMap revision secret",
        "github-token",
    );

    // 11. Revised Form XObject with the same ObjId rebinding `/F1` from Font A (benign `cm_a`)
    //     to Font B (secret `cm_b`): Rev 1 MUST use its own revision-specific `/Resources`!
    let mut pdf_form_rebind = build_pdf(
        &[
            (1, b"<< /Type /Catalog >>".to_vec()),
            (
                4,
                stream_obj(
                    "/Type /XObject /Subtype /Form /Resources << /Font << /F1 5 0 R >> >> /Filter /FlateDecode",
                    &zlib_compress(format!("BT /F1 12 Tf <{hex_all}> Tj ET").as_bytes()),
                ),
            ),
            (
                5,
                b"<< /Type /Font /Subtype /Type0 /ToUnicode 6 0 R >>".to_vec(),
            ),
            (
                6,
                stream_obj("/Filter /FlateDecode", &zlib_compress(cm_a.as_bytes())),
            ),
            (
                7,
                b"<< /Type /Font /Subtype /Type0 /ToUnicode 8 0 R >>".to_vec(),
            ),
            (
                8,
                stream_obj("/Filter /FlateDecode", &zlib_compress(cm_b.as_bytes())),
            ),
        ],
        "",
    );
    pdf_form_rebind.extend_from_slice(b"\n4 0 obj\n");
    pdf_form_rebind.extend_from_slice(&stream_obj(
        "/Type /XObject /Subtype /Form /Resources << /Font << /F1 7 0 R >> >> /Filter /FlateDecode",
        &zlib_compress(format!("BT /F1 12 Tf <{hex_all}> Tj ET").as_bytes()),
    ));
    pdf_form_rebind.extend_from_slice(b"\nendobj\ntrailer << /Size 9 /Root 1 0 R >>\n%%EOF\n");
    assert_blocked(
        check_outbound_upload_bytes(Some("form_rebind_font.pdf"), &pdf_form_rebind),
        "revised Form XObject rebinding /F1 to a second font with secret CMap",
        "github-token",
    );
}
