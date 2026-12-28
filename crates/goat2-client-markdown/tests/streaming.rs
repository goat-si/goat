//! Streaming invariants: patches rebuild the stream's blocks exactly, closed blocks never change and
//! are never named again, settled text is parsed once, and the end result equals a one-shot parse.

mod support;

use goat2_client_markdown::{
    Block, BlockPatch, MarkdownStream, NodeKind, PatchBatch, apply_patches, parse,
};
use std::collections::{HashMap, HashSet};
use support::{Rng, chunks, contents, outline};

/// A realistic assistant answer of at least 28 KB: headings, prose with Korean, CJK and emoji, nested
/// and task lists, fenced code, tables, quotes with lazy lines, breaks, links of every kind, a CRLF part.
fn document_28k() -> String {
    let mut doc = String::new();
    let mut i = 0;
    while doc.len() < 31 * 1024 {
        doc.push_str(&format!("## {i}. 단계 Step {i} 🚀\n\n"));
        doc.push_str(&format!(
            "이 단계에서는 **핵심 변경(core change)**을 적용합니다. See [the docs](https://example.com/{i}) and \
             §src/lib.rs§, or open [lib.rs](src/lib.rs#L{i}-L{}) and thread goat-thread://v1/thr_{i}.\n\
             日本語の*強調*と~~削除~~、emoji 👩\u{200d}👧 and flags 🇰🇷 stay intact.  \nA hard break above.\n\n",
            i + 9
        ));
        match i % 6 {
            0 => doc.push_str("- first item\n- second with §code§\n  - nested **bold**\n  - [x] done task\n- third\n\n"),
            1 => doc.push_str(&format!("§§§rust\nfn step_{i}() -> u32 {{\n    let x = \"가나다\";\n\n    x.len() as u32\n}}\n§§§\n\n")),
            2 => doc.push_str("| 이름 | 값 | Note |\n|:--|--:|:-:|\n| α | 1 | *ok* |\n| 한글 | 22 | [x](https://x.y) |\n\n"),
            3 => doc.push_str("> 인용문 quote line\nlazy continuation\n>\n> second paragraph\n\n---\n\n"),
            4 => doc.push_str("1. one\r\n2. two\r\n\r\n   still two\r\n3. three\r\n\r\n"),
            _ => doc.push_str("    indented code\n    more\n\nSetext heading\n--------------\n\n"),
        }
        i += 1;
    }
    doc.push_str("§§§ts\nconst unclosed = true;\n");
    doc.replace('§', "\x60")
}

/// Applies every batch to a mirror and checks the invariants a feed relies on.
#[derive(Default)]
struct Ledger {
    mirror: Vec<Block>,
    closed: HashMap<u64, Block>,
    ids: HashSet<u64>,
}

impl Ledger {
    fn apply(&mut self, stream: &MarkdownStream, batch: &PatchBatch) {
        for patch in &batch.patches {
            let closed_count = self.mirror.iter().take_while(|b| b.closed).count() as u32;
            let (index, id) = match patch {
                BlockPatch::InsertBlock { index, block } => {
                    assert!(self.ids.insert(block.id), "id {} reused", block.id);
                    (*index, block.id)
                }
                BlockPatch::UpdateTailBlock { index, block }
                | BlockPatch::CloseBlock { index, block } => {
                    assert_eq!(
                        self.mirror[*index as usize].id, block.id,
                        "patch names another block"
                    );
                    assert!(
                        block.rev > self.mirror[*index as usize].rev,
                        "rev must grow"
                    );
                    (*index, block.id)
                }
                BlockPatch::RemoveTailBlock { index, id } => {
                    assert_eq!(self.mirror[*index as usize].id, *id);
                    (*index, *id)
                }
                BlockPatch::ResetBlocks { .. } => {
                    self.closed.clear();
                    apply_patches(
                        &mut self.mirror,
                        &PatchBatch {
                            revision: 0,
                            patches: vec![patch.clone()],
                        },
                    );
                    continue;
                }
            };
            assert!(
                !self.closed.contains_key(&id),
                "closed block {id} named again by {patch:?}"
            );
            assert!(
                index >= closed_count,
                "patch at {index} touches the settled prefix ({closed_count})"
            );
            apply_patches(
                &mut self.mirror,
                &PatchBatch {
                    revision: 0,
                    patches: vec![patch.clone()],
                },
            );
        }
        assert_eq!(self.mirror, stream.blocks(), "mirror diverged");
        let mut settled = true;
        for block in &self.mirror {
            if block.closed {
                assert!(settled, "a closed block after an open one");
                match self.closed.get(&block.id) {
                    Some(before) => assert_eq!(before, block, "closed block changed"),
                    None => {
                        self.closed.insert(block.id, block.clone());
                    }
                }
            } else {
                settled = false;
            }
        }
    }
}

fn stream_in(doc: &str, pieces: &[String], drain_every: usize) -> (MarkdownStream, Ledger) {
    let mut stream = MarkdownStream::new();
    let mut ledger = Ledger::default();
    for (n, piece) in pieces.iter().enumerate() {
        stream.push(piece);
        if n % drain_every == 0 {
            let batch = stream.drain();
            ledger.apply(&stream, &batch);
        }
    }
    let batch = stream.finish();
    ledger.apply(&stream, &batch);
    assert!(stream.blocks().iter().all(|b| b.closed));
    assert_eq!(
        contents(&stream.blocks()),
        contents(&parse(doc)),
        "incremental != one-shot"
    );
    (stream, ledger)
}

#[test]
fn replay_28k_stream_keeps_settled_blocks_immutable() {
    let doc = document_28k();
    assert!(doc.len() >= 28 * 1024);
    let one_shot = parse(&doc);
    assert!(one_shot.len() > 200, "{} blocks", one_shot.len());
    for seed in 1..=4 {
        let mut rng = Rng(seed);
        let pieces = chunks(&doc, &mut rng, 12);
        let (stream, _) = stream_in(&doc, &pieces, 1);
        let stats = stream.stats();
        // Every byte reached the block parser exactly once, and every block was rendered once on closing.
        assert_eq!(stats.bytes_fed, doc.len() as u64);
        assert_eq!(stats.closed_renders, one_shot.len() as u64);
        // Tail renders stay proportional to the open tail, not to the settled prefix.
        assert!(
            stats.tail_bytes < 40 * doc.len() as u64,
            "tail bytes {}",
            stats.tail_bytes
        );
    }
}

#[test]
fn closed_ids_and_revisions_never_change_while_tokens_arrive() {
    let doc = document_28k();
    let mut stream = MarkdownStream::new();
    let mut seen: Vec<(u64, u64)> = Vec::new();
    for piece in chunks(&doc, &mut Rng(9), 6) {
        let _ = stream.append(&piece);
        let now: Vec<(u64, u64)> = stream
            .closed_blocks()
            .iter()
            .map(|b| (b.id, b.rev))
            .collect();
        assert_eq!(
            &now[..seen.len()],
            &seen[..],
            "a settled block changed id or revision"
        );
        seen = now;
    }
}

/// Small documents around every construct whose meaning depends on the next line.
const CORPUS: &[&str] = &[
    "완료 **[https://github.com/goat-si/goat/pull/7600](#7600)** 확인\n",
    "foo\n---\nx\n",
    "foo\n***x\n",
    "foo\n-x\n",
    "§§§\ncode\n§§§x\n§§§\n",
    "§§§\ncode\n§§§  x\n",
    "# foo bar\n",
    "- a\n\n  b\n",
    "- a\n\n- b\n",
    "> foo\nbar\n",
    "> foo\n>\n> bar\n",
    "> Foo\n---\n",
    "foo\n| a | b |\n| --- | --- |\n| c | d |\n\nz\n",
    "| a |\n|---|\n| b |\nc\n",
    "    a\n\n    b\nc\n",
    "a\r\nb\r\n\r\nc\rd\r\n",
    "1. x\n2. y\n\n   z\n3. w\n",
    "text **bold\nstill** *em*\n\n[link](https://a.b\n\"title\")\n",
    "- [ ] a\n- [x] b\n",
    "Setext\n=====\n\n***\n___\n",
    "> - q\n>   - r\n>\n> s\n",
];

#[test]
fn every_split_point_matches_one_shot_and_keeps_closed_prefix() {
    for doc in CORPUS {
        let doc = doc.replace('§', "\x60");
        let want = contents(&parse(&doc));
        for split in (0..=doc.len()).filter(|&i| doc.is_char_boundary(i)) {
            let mut stream = MarkdownStream::new();
            let mut ledger = Ledger::default();
            stream.push(&doc[..split]);
            let batch = stream.drain();
            ledger.apply(&stream, &batch);
            let early: Vec<Block> = stream.closed_blocks().to_vec();
            stream.push(&doc[split..]);
            let batch = stream.drain();
            ledger.apply(&stream, &batch);
            let batch = stream.finish();
            ledger.apply(&stream, &batch);
            let all = stream.blocks();
            assert_eq!(
                contents(&all),
                want,
                "doc {doc:?} split at {split}\n{}",
                outline(&all)
            );
            assert_eq!(
                &all[..early.len()],
                &early[..],
                "doc {doc:?} split at {split}: settled prefix changed"
            );
        }
    }
}

#[test]
fn an_unfinished_line_never_closes_anything() {
    for (first, then) in [
        ("foo\n---", "x"),
        ("foo\n***", "x"),
        ("foo\n-", "x"),
        ("§§§\ncode\n§§§", "x"),
        ("§§§\ncode\n§§§  ", "x"),
        ("# foo", "bar"),
        ("foo\r", "\nbar"),
    ] {
        let (first, then) = (first.replace('§', "\x60"), then.replace('§', "\x60"));
        let mut stream = MarkdownStream::new();
        let _ = stream.append(&first);
        assert!(
            stream.closed_blocks().is_empty(),
            "{first:?} closed {:?}",
            stream.closed_blocks()
        );
        let _ = stream.append(&then);
        let _ = stream.finish();
        assert_eq!(
            contents(&stream.blocks()),
            contents(&parse(&format!("{first}{then}"))),
            "{first:?} + {then:?}"
        );
    }
}

#[test]
fn a_partial_closing_fence_is_held_back() {
    let mut stream = MarkdownStream::new();
    for (piece, want) in [
        ("§§§py\nprint(1)\n", "print(1)"),
        ("§", "print(1)"),
        ("§§", "print(1)"),
        ("  ", "print(1)"),
        ("\n", "print(1)"),
    ] {
        let _ = stream.append(&piece.replace('§', "\x60"));
        match &stream.blocks()[0].nodes[0].kind {
            NodeKind::CodeBlock {
                code, fence_closed, ..
            } => {
                assert_eq!(code, want, "after {piece:?}");
                assert_eq!(*fence_closed, piece == "\n", "after {piece:?}");
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(stream.blocks()[0].closed);
    let mut stream = MarkdownStream::new();
    let _ = stream.append(&"§§§\na\n§§".replace('§', "\x60"));
    let _ = stream.append("x\n");
    match &stream.blocks()[0].nodes[0].kind {
        NodeKind::CodeBlock {
            code, fence_closed, ..
        } => {
            assert_eq!(code, &"a\n§§x".replace('§', "\x60"));
            assert!(!fence_closed);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn provisional_blocks_keep_ids_and_vanish_with_remove_patches() {
    let mut stream = MarkdownStream::new();
    let mut ledger = Ledger::default();
    let b = stream.append("x\n***");
    ledger.apply(&stream, &b);
    assert_eq!(
        stream.tail_blocks().len(),
        2,
        "paragraph and provisional break"
    );
    let para_id = stream.tail_blocks()[0].id;
    let b = stream.append("y");
    ledger.apply(&stream, &b);
    assert!(
        b.patches
            .iter()
            .any(|p| matches!(p, BlockPatch::RemoveTailBlock { .. })),
        "{b:?}"
    );
    assert_eq!(stream.tail_blocks().len(), 1);
    assert_eq!(stream.tail_blocks()[0].id, para_id);
    // Same text, same content: no patch and no new revision.
    let before = stream.drain();
    assert!(before.patches.is_empty());
    // A paragraph that becomes a setext heading keeps its id and gets a new revision.
    let mut stream = MarkdownStream::new();
    let _ = stream.append("Title\n");
    let (id, rev) = (stream.tail_blocks()[0].id, stream.tail_blocks()[0].rev);
    let b = stream.append("===\n");
    let closed = &stream.closed_blocks()[0];
    assert_eq!((closed.id, closed.rev > rev), (id, true));
    assert!(matches!(
        closed.nodes[0].kind,
        NodeKind::Heading { level: 1, .. }
    ));
    assert!(
        matches!(b.patches[..], [BlockPatch::CloseBlock { index: 0, .. }]),
        "{b:?}"
    );
}

#[test]
fn set_text_reset_and_text_after_finish() {
    let mut stream = MarkdownStream::new();
    let mut ledger = Ledger::default();
    let b = stream.set_text("# a\n\nb");
    ledger.apply(&stream, &b);
    let b = stream.set_text("# a\n\nbc\n\n");
    ledger.apply(&stream, &b);
    assert!(
        !b.patches
            .iter()
            .any(|p| matches!(p, BlockPatch::ResetBlocks { .. }))
    );
    let b = stream.set_text("# z\n");
    ledger.apply(&stream, &b);
    assert!(matches!(b.patches[..], [BlockPatch::ResetBlocks { .. }]));
    let b = stream.finish();
    ledger.apply(&stream, &b);
    // Text after finish: the finished paragraph would change, so the stream resets.
    let b = stream.append("more\n");
    ledger.apply(&stream, &b);
    assert!(matches!(b.patches[..], [BlockPatch::ResetBlocks { .. }]));
    assert_eq!(contents(&stream.blocks()), contents(&parse("# z\nmore\n")));
    assert!(
        stream.blocks().iter().all(|b| b.id > 3),
        "fresh ids after a reset"
    );
    assert_eq!(stream.stats().resets, 2);
}

#[test]
fn revisions_count_non_empty_batches() {
    let mut stream = MarkdownStream::new();
    let r1 = stream.append("a").revision;
    let r2 = stream.append("").revision;
    let r3 = stream.append("b").revision;
    assert_eq!((r1, r2, r3), (1, 1, 2));
}

#[test]
fn finish_after_text_pushed_onto_a_finished_message_resets_first() {
    for (first, more) in [("hello\n", " world"), ("# a\n\n", "- b")] {
        let mut stream = MarkdownStream::new();
        let mut ledger = Ledger::default();
        let b = stream.append(first);
        ledger.apply(&stream, &b);
        let b = stream.finish();
        ledger.apply(&stream, &b);
        let before = b.revision;
        stream.push(more);
        let b = stream.finish();
        assert!(
            matches!(b.patches.first(), Some(BlockPatch::ResetBlocks { .. })),
            "{b:?}"
        );
        assert_eq!(b.revision, before + 1, "one revision per batch");
        ledger.apply(&stream, &b);
        assert!(stream.blocks().iter().all(|b| b.closed));
        assert_eq!(
            contents(&stream.blocks()),
            contents(&parse(&format!("{first}{more}")))
        );
    }
}

const FUZZ_PIECES: [&str; 34] = [
    "\n",
    "\n",
    "\n\n",
    "\r\n",
    "\r",
    "- ",
    "* ",
    "1. ",
    "2) ",
    "> ",
    "BTBTBT",
    "~~~",
    "    ",
    "\t",
    "---",
    "===",
    "| a | b |",
    "|---|---|",
    "# ",
    "*",
    "**",
    "_",
    "[",
    "](x)",
    "BT",
    "text",
    "가나",
    "😀",
    " ",
    "  ",
    "-",
    "[ ] ",
    "https://a.b",
    "&amp;",
];

#[test]
fn random_documents_stream_like_one_shot() {
    let mut rng = Rng(42);
    for _ in 0..600 {
        let doc: String = (0..rng.below(40))
            .map(|_| {
                FUZZ_PIECES[rng.below(FUZZ_PIECES.len() as u64) as usize].replace("BT", "\x60")
            })
            .collect();
        let max = 1 + rng.below(8);
        let pieces = chunks(&doc, &mut rng, max);
        let drain_every = 1 + rng.below(3) as usize;
        stream_in(&doc, &pieces, drain_every);
    }
}
