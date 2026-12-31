use super::*;

fn collect_links(blocks: &[FfiMarkdownBlock]) -> Vec<&FfiMarkdownLink> {
    let mut links = Vec::new();
    for block in blocks {
        for node in &block.nodes {
            match &node.kind {
                FfiMarkdownNodeKind::Paragraph { text }
                | FfiMarkdownNodeKind::Heading { text, .. } => {
                    links.extend(text.links.iter());
                }
                FfiMarkdownNodeKind::Table { header, rows, .. } => {
                    for cell in header {
                        links.extend(cell.text.links.iter());
                    }
                    for row in rows {
                        for cell in &row.cells {
                            links.extend(cell.text.links.iter());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    links
}

#[test]
fn security_gate_red_green_blocks_file_percent_and_control_char_bypasses() {
    // Baseline proof: raw core classifier allows `file:` as File, embedded C0 `\x01` as Relative,
    // and percent-decoded CR/LF / NUL inside Email/File targets.
    assert!(matches!(
        goat2_client_markdown::classify_link("file:///etc/passwd"),
        MarkdownLinkTarget::File { .. }
    ));
    assert!(matches!(
        goat2_client_markdown::classify_link("java\u{0001}script:alert(1)"),
        MarkdownLinkTarget::Relative { .. }
    ));
    assert!(matches!(
        goat2_client_markdown::classify_link("mailto:a%0D%0Ab@example.org"),
        MarkdownLinkTarget::Email { address } if address.contains("\r\n")
    ));
    assert!(matches!(
        goat2_client_markdown::classify_link("./a%00b.txt"),
        MarkdownLinkTarget::File { path, .. } if path.contains('\0')
    ));

    let dangerous_payloads = [
        "javascript:alert(1)",
        "JaVaScRiPt:alert(1)",
        "java\tscript:alert(1)",
        "java\nscript:alert(1)",
        "java\rscript:alert(1)",
        "java\u{0000}script:alert(1)",
        "java\u{0001}script:alert(1)",
        "java\u{000b}script:alert(1)",
        " \u{0001}javascript:alert(1)",
        "\u{feff}javascript:alert(1)",
        "java\u{200b}script:alert(1)",
        "java%73cript:alert(1)",
        "%6a%61%76%61%73%63%72%69%70%74:alert(1)",
        "vbscript:msgbox(1)",
        "Vb\u{000c}ScRiPt:msgbox(1)",
        "data:text/html,<script>alert(1)</script>",
        "DATA:image/svg+xml,<svg onload=alert(1)>",
        "da\u{0007}ta:text/html,hi",
        "file:///etc/passwd",
        "FILE:///Users/me/.ssh/id_rsa",
        "file:/etc/hosts",
        "file://server/share/secret.txt",
        "file%3A///tmp/test",
        "fi\tle:///etc/passwd",
        "fi\u{0001}le:///etc/passwd",
        "\u{202e}file:///etc/passwd",
        "https://example.com/\u{0000}evil",
        "https://example.com/a\r\nX-Injected:1",
        "mailto:a%0D%0Ab@example.org",
        "./a%00b.txt",
        "#section%0Ainjected",
    ];

    for payload in dangerous_payloads {
        assert_eq!(
            classify_markdown_link(payload),
            MarkdownLinkTarget::Blocked {
                reason: MarkdownLinkBlockedReason::DangerousScheme,
            },
            "classify_markdown_link failed to block {payload:?}"
        );
        assert_eq!(
            ffi_classify_markdown_link(payload.to_owned()),
            FfiMarkdownLinkTarget::Blocked {
                reason: FfiMarkdownBlockedReason::DangerousScheme,
            },
            "ffi_classify_markdown_link failed to block {payload:?}"
        );
        assert_eq!(
            ffi_classify_markdown_image_src(payload.to_owned()),
            FfiMarkdownLinkTarget::Blocked {
                reason: FfiMarkdownBlockedReason::DangerousScheme,
            },
            "ffi_classify_markdown_image_src failed to block {payload:?}"
        );
    }

    // Verify consistent blocking inside parsed AST for both links and images (including percent-encoded bypasses).
    let md = concat!(
        "[xss](javascript:alert(1))\n\n",
        "[lfi](file:///etc/passwd)\n\n",
        "[ctrl](java&#x01;script:alert(1))\n\n",
        "[pct_js](java%73cript:foo)\n\n",
        "[pct_crlf](mailto:a%0D%0Ab@example.org)\n\n",
        "[pct_nul](./a%00b.txt)\n\n",
        "![svg](data:image/svg+xml,<svg/>)\n\n",
        "![lfi_img](fi&#x09;le:///etc/passwd)\n\n",
        "![js_img](vbscript:msgbox(1))\n\n",
        "![abs_img](/etc/passwd)\n\n",
        "![bad_web_img](https://)\n\n",
        "![ok_img](https://cdn.goat.si/a.png)\n",
    );
    let doc = parse_markdown(md.to_owned()).expect("parse markdown");
    let links = collect_links(&doc.blocks);
    assert_eq!(links.len(), 12);
    for blocked in &links[..9] {
        assert_eq!(
            blocked.target,
            FfiMarkdownLinkTarget::Blocked {
                reason: FfiMarkdownBlockedReason::DangerousScheme,
            },
            "expected DangerousScheme for {:?}",
            blocked.href
        );
    }
    for unsupported in &links[9..11] {
        assert_eq!(
            unsupported.target,
            FfiMarkdownLinkTarget::Blocked {
                reason: FfiMarkdownBlockedReason::UnsupportedScheme,
            },
            "expected UnsupportedScheme for {:?}",
            unsupported.href
        );
    }
    assert_eq!(
        links[11].target,
        FfiMarkdownLinkTarget::Web {
            url: "https://cdn.goat.si/a.png".to_owned(),
        }
    );
}

#[test]
fn security_gate_passes_links_into_the_app_and_nothing_that_grants_access() {
    let doc = parse_markdown(
        concat!(
            "See [Thread: Fix login](thread:thr_a), ",
            "[Thread: Wrapped](thread:mac-studio:thr_%28c%29) and ",
            "[a thread](goat2://threads/env-1/thr-9).\n",
        )
        .to_owned(),
    )
    .expect("parse markdown");
    let targets: Vec<_> = collect_links(&doc.blocks)
        .into_iter()
        .map(|link| link.target.clone())
        .collect();
    assert_eq!(
        targets,
        [
            FfiMarkdownLinkTarget::Thread {
                thread_id: "thr_a".to_owned(),
            },
            FfiMarkdownLinkTarget::Thread {
                thread_id: "goat2-remote:mac-studio:thr_(c)".to_owned(),
            },
            FfiMarkdownLinkTarget::Context {
                href: "goat2://threads/env-1/thr-9".to_owned(),
            },
        ]
    );

    let blocked = |reason| FfiMarkdownLinkTarget::Blocked { reason };
    for href in [
        "goat2://pair?pen=abc",
        "goat2://approve/req-1",
        "goat2://oauth/callback?state=1",
        "goat2://web-login/sess-1",
        "goat2://mesh-join/token-1",
        "goat://pair?pen=abc",
        "goat2%3A//threads/env-1/thr-9",
        "thread%3Athr_a",
    ] {
        assert_eq!(
            ffi_classify_markdown_link(href.to_owned()),
            blocked(FfiMarkdownBlockedReason::UnsupportedScheme),
            "{href:?}"
        );
    }
    for href in [
        "thread:thr_a%0Ab",
        "thread:thr_\u{200B}a",
        "goat2://threads/env-1/thr%00",
        "goat2://new?prompt=a%0D%0Ab",
        "javascript:goat2://threads/env-1/thr-9",
        "data:thread:thr_a",
    ] {
        assert_eq!(
            ffi_classify_markdown_link(href.to_owned()),
            blocked(FfiMarkdownBlockedReason::DangerousScheme),
            "{href:?}"
        );
    }
    // An image is loaded without a tap, so it never comes from inside the app.
    for src in ["thread:thr_a", "goat2://threads/env-1/thr-9"] {
        assert_eq!(
            ffi_classify_markdown_image_src(src.to_owned()),
            blocked(FfiMarkdownBlockedReason::UnsupportedScheme),
            "{src:?}"
        );
    }
}

#[test]
fn security_gate_validates_web_urls_and_restricts_images_to_web() {
    let images = find_markdown_images(
        "![a](javascript:x) ![b](data:image/png;base64,AA) ![c](file:///etc/x.png) ![d](docs/x.png) ![e](https://a.b/x.png)".to_owned(),
    );
    assert_eq!(images.len(), 5);
    let (last, refused) = images.split_last().unwrap();
    assert!(
        refused
            .iter()
            .all(|i| matches!(i.target, FfiMarkdownLinkTarget::Blocked { .. }))
    );
    assert!(
        matches!(&last.target, FfiMarkdownLinkTarget::Web { url } if url == "https://a.b/x.png")
    );
    for bad_web in [
        "https:",
        "https://",
        "http:/local",
        "https:///nohost",
        "ftp://example.com",
        "ftp%3A//example.com",
        "f%74p://example.com",
        "tel:123",
        "ftp:42",
        "tel%3A123",
        "ftp%3A42",
    ] {
        assert_eq!(
            ffi_classify_markdown_link(bad_web.to_owned()),
            FfiMarkdownLinkTarget::Blocked {
                reason: FfiMarkdownBlockedReason::UnsupportedScheme,
            },
            "expected malformed web URL {bad_web:?} to be blocked"
        );
        assert_eq!(
            ffi_classify_markdown_image_src(bad_web.to_owned()),
            FfiMarkdownLinkTarget::Blocked {
                reason: FfiMarkdownBlockedReason::UnsupportedScheme,
            },
            "expected malformed image URL {bad_web:?} to be blocked"
        );
    }

    assert_eq!(
        ffi_classify_markdown_link("https://goat.si/docs".to_owned()),
        FfiMarkdownLinkTarget::Web {
            url: "https://goat.si/docs".to_owned(),
        }
    );
    assert_eq!(
        ffi_classify_markdown_link("mailto:team@goat.si".to_owned()),
        FfiMarkdownLinkTarget::Email {
            address: "team@goat.si".to_owned(),
        }
    );
    assert_eq!(
        ffi_classify_markdown_link("goat-thread://v1/thr_123".to_owned()),
        FfiMarkdownLinkTarget::Thread {
            thread_id: "thr_123".to_owned(),
        }
    );
    let session = "019a2b3c-4d5e-7f60-8a9b-0c1d2e3f4a5b";
    assert_eq!(
        ffi_classify_markdown_link(format!("codex://threads/{session}")),
        FfiMarkdownLinkTarget::Thread {
            thread_id: format!("codex-{session}"),
        }
    );
    assert!(matches!(
        ffi_classify_markdown_link("codex://threads/new".to_owned()),
        FfiMarkdownLinkTarget::Blocked { .. }
    ));
    let artifact = "goat-artifact://v1/art_0123456789abcdef0123456789abcdef?version=2&host=peer-b";
    assert_eq!(
        ffi_classify_markdown_link(artifact.to_owned()),
        FfiMarkdownLinkTarget::Context {
            href: artifact.to_owned(),
        }
    );
    for refused in [
        "goat-artifact://v1/art_0123456789abcdef0123456789abcdef?token=x",
        "goat-artifact://v1/art_0123456789abcdef0123456789abcdef?host=a%2Fb",
        "goat-artifact://v1/../art_0123456789abcdef0123456789abcdef",
    ] {
        assert!(matches!(
            ffi_classify_markdown_link(refused.to_owned()),
            FfiMarkdownLinkTarget::Blocked { .. }
        ));
    }
    assert!(matches!(
        ffi_classify_markdown_image_src(artifact.to_owned()),
        FfiMarkdownLinkTarget::Blocked { .. }
    ));
    assert!(matches!(
        ffi_classify_markdown_link("src/main.rs:42".to_owned()),
        FfiMarkdownLinkTarget::File {
            line: Some(42),
            network: false,
            ..
        }
    ));
    assert!(matches!(
        ffi_classify_markdown_link("main.rs%3A42".to_owned()),
        FfiMarkdownLinkTarget::File { .. } | FfiMarkdownLinkTarget::Relative { .. }
    ));
    assert_eq!(
        ffi_classify_markdown_image_src("mailto:team@goat.si".to_owned()),
        FfiMarkdownLinkTarget::Blocked {
            reason: FfiMarkdownBlockedReason::UnsupportedScheme,
        }
    );
    assert_eq!(
        ffi_classify_markdown_image_src("goat-thread://v1/thr_123".to_owned()),
        FfiMarkdownLinkTarget::Blocked {
            reason: FfiMarkdownBlockedReason::UnsupportedScheme,
        }
    );
    assert_eq!(
        ffi_classify_markdown_link("   ".to_owned()),
        FfiMarkdownLinkTarget::Blocked {
            reason: FfiMarkdownBlockedReason::Empty,
        }
    );
}

#[test]
fn streaming_session_tracks_monotonic_revisions_and_keeps_committed_prefix_immutable() {
    let session = StreamingMarkdownSession::new();
    assert_eq!(session.revision().unwrap(), 0);

    // Wrong base is rejected without mutating state.
    assert_eq!(
        session.append_delta(1, "# Title\n".to_owned()).unwrap_err(),
        FfiMarkdownError::RevisionMismatch {
            expected: 0,
            got: 1,
        }
    );
    assert_eq!(session.revision().unwrap(), 0);

    // Empty chunk validates base and does not advance revision.
    let noop = session.append_delta(0, String::new()).unwrap();
    assert_eq!(noop.revision, 0);
    assert!(noop.patches.is_empty());

    // Stream heading + blank line -> heading commits immediately!
    let d1 = session
        .append_delta(0, "# Hello\n\nFirst para".to_owned())
        .unwrap();
    assert_eq!(d1.revision, 1);
    assert_eq!(d1.committed_count, 1);
    assert_eq!(d1.newly_committed.len(), 1);
    assert!(d1.newly_committed[0].closed);
    let committed_heading_id = d1.newly_committed[0].id;
    let committed_heading_rev = d1.newly_committed[0].rev;
    assert_eq!(d1.tail_blocks.len(), 1);
    assert!(!d1.tail_blocks[0].closed);

    // Replaying base=0 now fails.
    assert_eq!(
        session.append_delta(0, " stale".to_owned()).unwrap_err(),
        FfiMarkdownError::RevisionMismatch {
            expected: 1,
            got: 0,
        }
    );

    // Stream tokens into the open tail: committed prefix is NOT re-emitted or re-rendered!
    let closed_renders_before = d1.stats.closed_renders;
    let mut rev = d1.revision;
    for tok in [" graph", " with", " **bold**", " text"] {
        let delta = session.append_delta(rev, tok.to_owned()).unwrap();
        assert_eq!(delta.revision, rev + 1);
        assert_eq!(delta.committed_count, 1);
        assert!(delta.newly_committed.is_empty());
        assert_eq!(delta.stats.closed_renders, closed_renders_before);
        assert_eq!(delta.tail_blocks.len(), 1);
        rev = delta.revision;
    }

    // Finish closes the remaining open tail.
    let fin = session.finish(rev).unwrap();
    assert_eq!(fin.revision, rev + 1);
    assert!(fin.finished);
    assert_eq!(fin.committed_count, 2);
    assert!(fin.tail_blocks.is_empty());
    assert_eq!(fin.newly_committed.len(), 1);

    // Idempotent finish with current revision.
    let fin2 = session.finish(fin.revision).unwrap();
    assert_eq!(fin2.revision, fin.revision);
    assert!(fin2.patches.is_empty());

    // Snapshot preserves exact committed block identity & revision.
    let snap = session.snapshot().unwrap();
    assert_eq!(snap.revision, fin.revision);
    assert!(snap.finished);
    assert_eq!(snap.committed_blocks.len(), 2);
    assert_eq!(snap.committed_blocks[0].id, committed_heading_id);
    assert_eq!(snap.committed_blocks[0].rev, committed_heading_rev);
    assert!(snap.tail_blocks.is_empty());

    // Reset monotonically advances revision (never resets back to 0) and rejects old base.
    let reset_snap = session.reset("Fresh start\n\nSecond".to_owned()).unwrap();
    assert_eq!(reset_snap.revision, fin.revision + 1);
    assert!(!reset_snap.finished);
    assert_eq!(reset_snap.committed_blocks.len(), 1);
    assert_eq!(reset_snap.tail_blocks.len(), 1);
    assert_eq!(
        session
            .append_delta(fin.revision, "old".to_owned())
            .unwrap_err(),
        FfiMarkdownError::RevisionMismatch {
            expected: reset_snap.revision,
            got: fin.revision,
        }
    );
}

#[test]
fn flat_ast_covers_all_required_block_and_inline_kinds() {
    let md = concat!(
        "## Heading *em*\n\n",
        "Paragraph with **strong**, ~~strike~~, `code`, [link](https://goat.si), and ![pic](https://goat.si/p.png).\n\n",
        "```rust\nfn main() {}\n```\n\n",
        "> Quoted text\n\n",
        "- [x] Done task\n",
        "- [ ] Open task\n\n",
        "| Col A | Col B |\n",
        "|:------|------:|\n",
        "| left  | right |\n\n",
        "---\n",
    );

    let doc = parse_markdown(md.to_owned()).expect("parse full document");
    assert_eq!(doc.blocks.len(), 7);

    assert!(matches!(
        &doc.blocks[0].nodes[0].kind,
        FfiMarkdownNodeKind::Heading {
            level: 2,
            setext: false,
            ..
        }
    ));
    assert!(matches!(
        &doc.blocks[1].nodes[0].kind,
        FfiMarkdownNodeKind::Paragraph { text }
            if text.links.len() == 2
                && text.runs.iter().any(|r| r.style & FFI_STYLE_STRONG != 0)
                && text.runs.iter().any(|r| r.style & FFI_STYLE_STRIKETHROUGH != 0)
                && text.runs.iter().any(|r| r.kind == FfiMarkdownRunKind::Code)
                && text.runs.iter().any(|r| r.kind == FfiMarkdownRunKind::Image)
    ));
    assert!(matches!(
        &doc.blocks[2].nodes[0].kind,
        FfiMarkdownNodeKind::CodeBlock {
            fenced: true,
            fence_closed: true,
            language: Some(lang),
            code,
            ..
        } if lang == "rust" && code == "fn main() {}"
    ));
    assert!(matches!(
        &doc.blocks[3].nodes[0].kind,
        FfiMarkdownNodeKind::BlockQuote
    ));
    assert!(matches!(
        &doc.blocks[4].nodes[0].kind,
        FfiMarkdownNodeKind::ListBlock { ordered: false, .. }
    ));
    let tasks: Vec<Option<bool>> = doc.blocks[4]
        .nodes
        .iter()
        .filter_map(|n| match n.kind {
            FfiMarkdownNodeKind::ListItem { task } => Some(task),
            _ => None,
        })
        .collect();
    assert_eq!(tasks, vec![Some(true), Some(false)]);
    assert!(matches!(
        &doc.blocks[5].nodes[0].kind,
        FfiMarkdownNodeKind::Table { alignments, header, rows }
            if alignments == &[FfiMarkdownAlignment::Left, FfiMarkdownAlignment::Right]
                && header.len() == 2
                && rows.len() == 1
                && rows[0].cells.len() == 2
    ));
    assert!(matches!(
        &doc.blocks[6].nodes[0].kind,
        FfiMarkdownNodeKind::ThematicBreak
    ));
}

#[test]
fn latex_math_ranges_handle_inline_display_single_backslash_escapes_and_utf16() {
    let md = concat!(
        "한국어 😀 $x^2 + y^2 = z^2$ 그리고 \\(a+b\\)\n\n",
        "$$\\frac{1}{2}$$\n\n",
        "\\[\\int_0^1 x\\,dx\\]\n\n",
        "Costs $5 and $10, escaped \\$x\\$, and `$not_math$` only.\n",
    );
    let doc = parse_markdown(md.to_owned()).expect("parse math doc");
    assert_eq!(doc.blocks.len(), 4);

    // Block 0: inline $...$ and ordinary single-backslash \(...\) with CJK + emoji UTF-16 offsets.
    let FfiMarkdownNodeKind::Paragraph { text } = &doc.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert_eq!(text.math_ranges.len(), 2);
    assert!(!text.math_ranges[0].display_mode);
    assert_eq!(text.math_ranges[0].tex, "x^2 + y^2 = z^2");
    let s0 = text.math_ranges[0].display;
    assert_eq!(
        &text.text[s0.byte_start as usize..s0.byte_end as usize],
        "$x^2 + y^2 = z^2$"
    );
    assert_eq!(
        s0.utf16_start,
        text.text[..s0.byte_start as usize].encode_utf16().count() as u64
    );
    assert_eq!(
        s0.utf16_end,
        text.text[..s0.byte_end as usize].encode_utf16().count() as u64
    );
    assert!(!text.math_ranges[1].display_mode);
    assert_eq!(text.math_ranges[1].tex, "a+b");

    // Block 1: $$...$$ display math.
    let FfiMarkdownNodeKind::Paragraph { text } = &doc.blocks[1].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert_eq!(text.math_ranges.len(), 1);
    assert!(text.math_ranges[0].display_mode);
    assert_eq!(text.math_ranges[0].tex, "\\frac{1}{2}");

    // Block 2: ordinary single-backslash \[...\] display math.
    let FfiMarkdownNodeKind::Paragraph { text } = &doc.blocks[2].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert_eq!(text.math_ranges.len(), 1);
    assert!(text.math_ranges[0].display_mode);
    assert_eq!(text.math_ranges[0].tex, "\\int_0^1 x,dx");

    // Block 3: currency ($5 and $10), escaped \$x\$, and code span (`$not_math$`) produce zero math.
    let FfiMarkdownNodeKind::Paragraph { text } = &doc.blocks[3].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert!(
        text.math_ranges.is_empty(),
        "unexpected math: {:?}",
        text.math_ranges
    );

    // Entity-prefixed escapes preserve exact alignment across ASCII and multi-byte Unicode scalars
    // without panicking or poisoning the session.
    let entity_doc = parse_markdown(
        "&amp; \\$x\\$ and &copy;한 \\$y\\$ and &#38;😀 \\(a+b\\) and &mdash;끝 \\[c+d\\]"
            .to_owned(),
    )
    .expect("parse entity + unicode math");
    let FfiMarkdownNodeKind::Paragraph { text } = &entity_doc.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert_eq!(text.math_ranges.len(), 2, "got {:?}", text.math_ranges);
    assert!(!text.math_ranges[0].display_mode);
    assert_eq!(text.math_ranges[0].tex, "a+b");
    assert!(text.math_ranges[1].display_mode);
    assert_eq!(text.math_ranges[1].tex, "c+d");

    // Verify streaming session handles entity + Unicode + escapes + `&amp;amp;` cleanly.
    let s = StreamingMarkdownSession::new();
    let r1 = s
        .append_delta(
            0,
            "&amp;한\\$z\\$ &copy;가\\(u+v\\) &amp;amp; \\$w\\$ &amp;amp; \\(p+q\\)".to_owned(),
        )
        .unwrap();
    let FfiMarkdownNodeKind::Paragraph { text } = &r1.tail_blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert_eq!(text.math_ranges.len(), 2, "got {:?}", text.math_ranges);
    assert_eq!(text.math_ranges[0].tex, "u+v");
    assert_eq!(text.math_ranges[1].tex, "p+q");

    // Adjacent entities (`&copy;&copy;&amp;`) must keep exact escape alignment.
    let adj_esc = parse_markdown("&copy;&copy;&amp; \\$x\\$".to_owned()).expect("adj esc");
    let FfiMarkdownNodeKind::Paragraph { text } = &adj_esc.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert!(text.math_ranges.is_empty(), "got {:?}", text.math_ranges);
    let adj_math = parse_markdown("&copy;&copy;&amp; \\(u+v\\)".to_owned()).expect("adj math");
    let FfiMarkdownNodeKind::Paragraph { text } = &adj_math.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert_eq!(text.math_ranges.len(), 1, "got {:?}", text.math_ranges);
    assert_eq!(text.math_ranges[0].tex, "u+v");

    // Currency tokens before legitimate math must never absorb the subsequent formula.
    let mixed = parse_markdown("$5 and $10 plus $x+y$".to_owned()).expect("parse currency+math");
    let FfiMarkdownNodeKind::Paragraph { text } = &mixed.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert_eq!(text.math_ranges.len(), 1, "got {:?}", text.math_ranges);
    assert_eq!(text.math_ranges[0].tex, "x+y");
}

#[test]
fn math_scanner_scales_linearly_on_adversarial_currency_and_unmatched_delimiters() {
    // Previously quadratic on both `"$1 ".repeat(n)` AND `"$1 ".repeat(n) + "x$"`.
    // Verify strictly linear O(N) work count deterministically without wall-clock sleeps.
    for n in [250usize, 2_000, 8_000] {
        let input = format!("{}x$", "$1 ".repeat(n));
        let core_blocks = goat2_client_markdown::parse(&input);
        let goat2_client_markdown::NodeKind::Paragraph { text } = &core_blocks[0].nodes[0].kind
        else {
            panic!("expected paragraph");
        };
        let (ranges, ops) = super::math::extract_math_ranges_counted(text, Some(&input));
        assert!(ranges.is_empty(), "currency + trailing x$ must not pair");
        assert!(
            ops <= (input.len() as u64) * 6 + 64,
            "non-linear work for n={n}: ops={ops}, len={}",
            input.len()
        );
    }

    let repeated_currency = "$1 ".repeat(16_000);
    let doc = parse_markdown(repeated_currency).expect("parse 48 KiB currency");
    let FfiMarkdownNodeKind::Paragraph { text } = &doc.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert!(text.math_ranges.is_empty());

    // Unmatched `$$`, `\(`, `\[` delimiters also scan linearly.
    let unmatched = "$$ ".repeat(4_000) + &"\\( ".repeat(4_000) + &"\\[ ".repeat(4_000);
    let doc2 = parse_markdown(unmatched).expect("parse unmatched delimiters");
    let FfiMarkdownNodeKind::Paragraph { text } = &doc2.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert!(text.math_ranges.is_empty());

    // Incremental appends on a streaming session with repeated currency + trailing `x$` stay fast.
    let session = StreamingMarkdownSession::new();
    let mut rev = 0u64;
    let chunk = "$9 ".repeat(400);
    for _ in 0..20 {
        let delta = session.append_delta(rev, chunk.clone()).unwrap();
        rev = delta.revision;
        let FfiMarkdownNodeKind::Paragraph { text } = &delta.tail_blocks[0].nodes[0].kind else {
            panic!("expected tail paragraph");
        };
        assert!(text.math_ranges.is_empty());
    }
    let tail_delta = session.append_delta(rev, "x$".to_owned()).unwrap();
    let FfiMarkdownNodeKind::Paragraph { text } = &tail_delta.tail_blocks[0].nodes[0].kind else {
        panic!("expected tail paragraph");
    };
    assert!(text.math_ranges.is_empty());
}

#[test]
fn session_enforces_input_size_cap_without_mutating_state() {
    assert!(matches!(
        StreamingMarkdownSession::with_max_bytes(0),
        Err(FfiMarkdownError::InvalidConfig { .. })
    ));
    let session = StreamingMarkdownSession::with_max_bytes(16).unwrap();
    let d1 = session.append_delta(0, "hello ".to_owned()).unwrap();
    assert_eq!(d1.revision, 1);
    let err = session
        .append_delta(1, "this exceeds sixteen bytes".to_owned())
        .unwrap_err();
    assert!(matches!(
        err,
        FfiMarkdownError::InputTooLarge { max: 16, .. }
    ));
    assert_eq!(session.revision().unwrap(), 1);
    assert!(matches!(
        session.reset("01234567890123456789".to_owned()),
        Err(FfiMarkdownError::InputTooLarge { max: 16, .. })
    ));
    assert_eq!(session.revision().unwrap(), 1);
}

#[test]
fn currency_ranges_never_hijack_inline_math_in_parse_markdown_or_rich_ast() {
    let md = concat!(
        "Prices $100-$200, ratio $10/$20, range $100–$200, tags $100-$USD $10/$mo, ",
        "mixed $100-$200($x^2$) and $100은($y+1$) and $100-$ and $10/$.\n",
    );
    let doc = parse_markdown(md.to_owned()).expect("parse currency doc");
    let FfiMarkdownNodeKind::Paragraph { text } = &doc.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    let texes: Vec<&str> = text.math_ranges.iter().map(|m| m.tex.as_str()).collect();
    assert_eq!(texes, vec!["x^2", "y+1"]);

    let rich = super::session::parse_rich_markdown(md.to_owned()).expect("parse rich currency doc");
    let super::types::FfiRichMarkdownNodeKind::Paragraph { text: rtext } =
        &rich.blocks[0].nodes[0].kind
    else {
        panic!("expected rich paragraph");
    };
    let rtexes: Vec<&str> = rtext.math_ranges.iter().map(|m| m.tex.as_str()).collect();
    assert_eq!(rtexes, vec!["x^2", "y+1"]);

    // P1-2 & P2-2 regressions: `\\` inside `$...$` keeps `\(...\)` / `\$` aligned, and
    // non-ASCII math symbols (`$2π$`, `$2×3$`, `$10°$`) work in both `parse_markdown` and `parse_rich_markdown`.
    let matrix_and_symbols =
        r"$\begin{pmatrix} 1 \\ 2 \end{pmatrix}$ and \(x + 1\) plus \$not\$ and $2π$ $2×3$ $10°$";
    let doc2 = parse_markdown(matrix_and_symbols.to_owned()).expect("parse matrix+symbols");
    let FfiMarkdownNodeKind::Paragraph { text: t2 } = &doc2.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    let texes2: Vec<&str> = t2.math_ranges.iter().map(|m| m.tex.as_str()).collect();
    assert_eq!(
        texes2,
        vec![
            r"\begin{pmatrix} 1 \\ 2 \end{pmatrix}",
            "x + 1",
            "2π",
            "2×3",
            "10°"
        ]
    );
}

#[test]
fn rich_markdown_ffi_end_to_end_cjk_urls_tables_blocks_and_security_gate() {
    use super::session::{
        default_rich_markdown_options, mask_markdown_frontmatter, parse_rich_markdown,
        toggle_markdown_task_checkbox,
    };
    use super::types::{
        FfiMarkdownGithubAlertKind, FfiRichMarkdownNodeKind, FfiRichMarkdownRunKind,
    };

    let md = concat!(
        "---\n",
        "title: 통합 테스트\n",
        "---\n",
        "**하느냐?**가 **장점)**은 **12시...:**가 __결론__은 **A****B** 2 * 3 + 4 * 5 https://goat.si/docs에서\n\n",
        "> [!WARNING]\n",
        "> 경고 [xss](javascript:alert(1)) 및 ![img](file:///etc/passwd)\n\n",
        "<details open>\n",
        "<summary>세부 항목</summary>\n\n",
        "- [ ] 할 일 1\n",
        "- [x] 할 일 2\n\n",
        "| Type | Path |\n",
        "|:---|---:|\n",
        "| `string | number` | C:\\Users\\goat |\n\n",
        "\\[\n\\int_0^1 x\\,dx\n\\]\n\n",
        "</details>\n",
    );

    let doc = parse_rich_markdown(md.to_owned()).expect("parse rich markdown");
    assert_eq!(
        doc.frontmatter.as_ref().map(|f| f.yaml.as_str()),
        Some("title: 통합 테스트")
    );
    assert_eq!(doc.blocks.len(), 3);

    // Block 0: CJK emphasis + arithmetic + Hangul-stopping bare URL.
    let FfiRichMarkdownNodeKind::Paragraph { text: p0 } = &doc.blocks[0].nodes[0].kind else {
        panic!("expected paragraph 0");
    };
    assert_eq!(
        p0.text,
        "하느냐?가 장점)은 12시...:가 결론은 AB 2 * 3 + 4 * 5 https://goat.si/docs에서"
    );
    assert!(!p0.text.contains("**"));
    assert!(!p0.text.contains("__"));
    assert_eq!(p0.links.len(), 1);
    assert_eq!(
        p0.links[0].target,
        FfiMarkdownLinkTarget::Web {
            url: "https://goat.si/docs".to_owned(),
        }
    );

    // Block 1: GitHub Warning Alert + strict link/image security gate.
    assert!(matches!(
        doc.blocks[1].nodes[0].kind,
        FfiRichMarkdownNodeKind::BlockQuote {
            alert: Some(FfiMarkdownGithubAlertKind::Warning)
        }
    ));
    let FfiRichMarkdownNodeKind::Paragraph { text: alert_body } = &doc.blocks[1].nodes[1].kind
    else {
        panic!("expected alert body paragraph");
    };
    assert_eq!(alert_body.links.len(), 2);
    for blocked in &alert_body.links {
        assert_eq!(
            blocked.target,
            FfiMarkdownLinkTarget::Blocked {
                reason: FfiMarkdownBlockedReason::DangerousScheme,
            }
        );
    }

    // Block 2: <details open> with task checkboxes (exact byte offsets), backtick-safe table, and display math block.
    assert!(matches!(
        &doc.blocks[2].nodes[0].kind,
        FfiRichMarkdownNodeKind::Details {
            summary: Some(s),
            open: true,
            closed: true,
            ..
        } if s == "세부 항목"
    ));

    let tasks: Vec<_> = doc.blocks[2]
        .nodes
        .iter()
        .filter_map(|n| match n.kind {
            FfiRichMarkdownNodeKind::ListItem { task: Some(t) } => Some(t),
            _ => None,
        })
        .collect();
    assert_eq!(tasks.len(), 2);
    assert!(!tasks[0].checked);
    assert!(tasks[1].checked);
    let toggled =
        toggle_markdown_task_checkbox(md.to_owned(), tasks[0].marker_span.byte_start, true);
    assert!(toggled.contains("- [x] 할 일 1"));
    assert!(toggled.starts_with("---\ntitle: 통합 테스트\n---"));

    let masked = mask_markdown_frontmatter(md.to_owned());
    assert_eq!(masked.len(), md.len());
    assert_eq!(
        &masked[tasks[0].marker_span.byte_start as usize..tasks[0].marker_span.byte_end as usize],
        "[ ]"
    );

    let table = doc.blocks[2]
        .nodes
        .iter()
        .find(|n| matches!(n.kind, FfiRichMarkdownNodeKind::Table { .. }))
        .expect("table inside details");
    let FfiRichMarkdownNodeKind::Table {
        alignments, rows, ..
    } = &table.kind
    else {
        unreachable!()
    };
    assert_eq!(
        alignments,
        &vec![FfiMarkdownAlignment::Left, FfiMarkdownAlignment::Right]
    );
    assert_eq!(rows[0].cells[0].text.text, "string | number");
    assert!(
        rows[0].cells[0]
            .text
            .runs
            .iter()
            .any(|r| r.kind == FfiRichMarkdownRunKind::Code)
    );
    assert_eq!(rows[0].cells[1].text.text, "C:\\Users\\goat");

    let math_block = doc.blocks[2]
        .nodes
        .iter()
        .find(|n| matches!(n.kind, FfiRichMarkdownNodeKind::MathBlock { .. }))
        .expect("math block inside details");
    assert!(matches!(
        &math_block.kind,
        FfiRichMarkdownNodeKind::MathBlock { tex, closed: true, .. } if tex == "\\int_0^1 x\\,dx"
    ));

    // StreamingMarkdownSession::rich_snapshot produces identical rich AST.
    let session = StreamingMarkdownSession::new();
    let d1 = session.append_delta(0, md.to_owned()).unwrap();
    let _ = session.finish(d1.revision).unwrap();
    let snap = session
        .rich_snapshot(default_rich_markdown_options())
        .unwrap();
    assert_eq!(snap, doc);

    // Oversized input rejected without panicking.
    let huge = "a".repeat((MAX_MARKDOWN_DOCUMENT_BYTES as usize) + 1);
    assert!(matches!(
        parse_rich_markdown(huge),
        Err(FfiMarkdownError::InputTooLarge { .. })
    ));
}

#[test]
fn rich_snapshot_is_linear_across_streaming_chunks_and_exact_on_adversarial_boundaries() {
    use super::session::{default_rich_markdown_options, parse_rich_markdown};
    let opts = default_rich_markdown_options();

    // 1. Linear complexity across 150 streamed paragraphs (~18 KB): O(N) tail bytes, not O(N^2).
    let session = StreamingMarkdownSession::new();
    let mut full = String::new();
    let mut rev = 0u64;
    for i in 0..150usize {
        let chunk = format!(
            "Paragraph {i} with **한글** and 😀 emoji and [link](https://example.com/{i}) and $x_{i}$.\n\n"
        );
        full.push_str(&chunk);
        rev = session.append_delta(rev, chunk).unwrap().revision;
        let snap = session.rich_snapshot(opts).unwrap();
        if i % 25 == 24 {
            assert_eq!(snap, parse_rich_markdown(full.clone()).unwrap());
        }
    }
    let final_snap = session.rich_snapshot(opts).unwrap();
    let expected = parse_rich_markdown(full.clone()).unwrap();
    assert_eq!(final_snap, expected);

    // Repeat call at same revision parses zero extra bytes.
    let before_repeat = session.rich_snapshot_tail_bytes_parsed();
    assert_eq!(session.rich_snapshot(opts).unwrap(), expected);
    assert_eq!(session.rich_snapshot_tail_bytes_parsed(), before_repeat);

    // Naive O(N^2) would parse ~75 * full.len(); incremental settling stays well under 8 * full.len().
    assert!(
        before_repeat < full.len() * 8,
        "expected linear tail bytes parsed (< {}), got {} (total={})",
        full.len() * 8,
        before_repeat,
        full.len()
    );

    // 2. Adversarial boundary cases streamed piece by piece must match full parse_rich_markdown at EVERY chunk.
    let adversarial_streams: &[&[&str]] = &[
        // Frontmatter closing at EOF then broken by appending "x"
        &["---\ntitle: test\n---", "x\n\nBody paragraph\n\nSecond\n"],
        // Valid frontmatter followed by Korean + emoji + task list + table
        &[
            "---\ntitle: ok\n",
            "---\n",
            "# 제목 🚀\n\n- [ ] 첫 번째\n- [x] 두 번째\n\n",
            "| A | B |\n| - | - |\n| 1 | 2 |\n\nFinal\n",
        ],
        // Unclosed $$ across blank lines that closes later
        &[
            "Intro\n\n$$\n",
            "a + b\n\n",
            "c + d\n$$\n\nAfter math\n\nTail\n",
        ],
        // Unclosed \[ across blank lines that closes later
        &[
            "Intro\n\n\\[\n",
            "x^2\n\n",
            "y^2\n\\]\n\nAfter bracket\n\nTail\n",
        ],
        // Loose ordered list split mid-marker: "1. a\n\n2" + ". b\n"
        &["1. first\n\n2", ". second\n\nAfter list\n\nTail\n"],
        // Setext heading underline arriving in next chunk
        &["Intro\n\nHeading text\n", "===\n\nAfter heading\n\nTail\n"],
        // <details> and HTML comment spanning blank lines
        &[
            "Before\n\n<!-- comment\n\nstill comment -->\n\n",
            "<details open>\n<summary>Fold</summary>\n\nInner 1\n\n",
            "Inner 2\n</details>\n\nAfter details\n\nTail\n",
        ],
        // Empty `$$\n\n$$` pair leaves the second `$$` unconsumed as a fresh opener (Review P1-1)
        &["$$\n\n$$\n\nParagraph 1\n\nParagraph 2\n", "$$\n"],
        // Prose/inline `<details>` and `<!--` must never blind unclosed `$$` / `\[` tracking (Review P1-2)
        &[
            "Prose mentioning `<details>`\n\n$$\nx + y `</details>`\n\nParagraph 2\n\nParagraph 3\n",
            "$$\n",
        ],
        &[
            "Prose mentioning `<!--`\n\n\\[\na + b `-->`\n\nParagraph 2\n\nParagraph 3\n",
            "\\]\n",
        ],
        // Unclosed `$$` inside a closed `<details>` must not pair with a later outer `$$`
        &[
            "<details>\n<summary>s</summary>\n$$\n</details>\n\n$$\nx\n\nParagraph 1\n\nParagraph 2\n",
            "$$\n",
        ],
    ];
    for chunks in adversarial_streams {
        let s = StreamingMarkdownSession::new();
        let mut acc = String::new();
        let mut r = 0u64;
        for chunk in *chunks {
            acc.push_str(chunk);
            r = s.append_delta(r, (*chunk).to_owned()).unwrap().revision;
            let got = s.rich_snapshot(opts).unwrap();
            let want = parse_rich_markdown(acc.clone()).unwrap();
            assert_eq!(got, want, "mismatch after streaming {acc:?}");
        }
        // Finish + append post-finish triggers reset and stays exact.
        r = s.finish(r).unwrap().revision;
        assert_eq!(
            s.rich_snapshot(opts).unwrap(),
            parse_rich_markdown(acc.clone()).unwrap()
        );
        acc.push_str("\n\nPost-finish\n");
        let _ = s.append_delta(r, "\n\nPost-finish\n".to_owned()).unwrap();
        assert_eq!(
            s.rich_snapshot(opts).unwrap(),
            parse_rich_markdown(acc.clone()).unwrap()
        );
        // Reset invalidates cache completely.
        let _ = s.reset("Fresh **reset**\n".to_owned()).unwrap();
        assert_eq!(
            s.rich_snapshot(opts).unwrap(),
            parse_rich_markdown("Fresh **reset**\n".to_owned()).unwrap()
        );
    }
}
