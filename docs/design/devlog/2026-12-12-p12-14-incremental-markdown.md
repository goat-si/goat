# P12-14: incremental Markdown parser for native chat feeds (`goat2-client-markdown`)

Lane: PRD Part 12, P12-14, PABCD. Host: mac-studio. Base: `origin/goat2` @ `79a6a9a942` (P12-6 #5467 merged).
Branch: `feat/p12-14-incremental-markdown`. Class: C2 (new pure Layer-0 crate, no consumer wired yet; UniFFI wrapper is P12-8).

## Problem

The native thread feed (`UICollectionView` / `RecyclerView`, Part 12) needs Markdown blocks it can diff per frame
while an assistant message streams at 120 Hz. Re-parsing the whole message per token is O(n) per token (O(n^2) per
message) and gives no stable cell identity. Native text APIs address text in UTF-16 (`NSRange`, `Spannable`), so
spans in UTF-8 bytes alone are wrong for Korean, CJK and emoji.

## Design

Owned paths: `crates/goat2-client-markdown/**` (+ `Cargo.lock`, this devlog). No runtime dependencies, no I/O,
no clocks, `#![forbid(unsafe_code)]`. Layer 0, no same-layer deps.

### Parsing model

- Block structure: the CommonMark line algorithm (commonmark.js `incorporateLine`: continue open containers,
  try block starts, lazy paragraph continuation, close unmatched), with tab stops / partially consumed tabs.
  Blocks: paragraph, ATX + setext heading, fenced code (info + language, unclosed fence), indented code,
  block quote, bullet + ordered lists (nested, tight/loose, GFM task items), GFM tables (tried after core
  starts, like cmark-gfm), thematic break. HTML blocks and inline HTML render as text. Link reference
  definitions are not resolved (they would let a later line change a settled block); `[a][b]` stays text.
- Inlines: commonmark.js delimiter algorithm: backslash escapes, entities (numeric + a fixed common named
  set; unknown names stay literal), code spans, `*`/`_` emphasis (rule of 3, `openers_bottom`), GFM `~`/`~~`
  strikethrough, inline links/images with destination + title, `<autolink>`, GFM extended autolinks
  (`http(s)://`, `www.`) plus bare `goat-thread://v1/<id>`, hard/soft breaks (soft break = `\n` in display
  text, run kind SoftBreak, like web's remark-breaks).
- Output is flat (no recursion, UniFFI-ready): a top-level `Block { id, rev, closed, span, nodes }` with
  `nodes` in pre-order (`depth`, `parent`); leaf text is `RichText { text, runs, links }`: `text` is the
  display string, `runs` cover it contiguously with style flags (strong/emphasis/strike/code), kind
  (text/code/soft break/hard break), optional link/image index; every run and link carries its range in the
  display text and its span in the Markdown source, each as UTF-8 bytes **and** UTF-16 units.
- UTF-16: an append-only document index of non-ASCII characters (cumulative byte-minus-unit delta) maps any
  byte offset to UTF-16 in O(log n); ASCII text costs nothing. Display ranges are counted while emitting.

### Incremental streaming (revised after the A gate)

- A persistent, resumable block parser (the commonmark.js line algorithm paused between lines).
  `push(delta)` feeds each **complete** line exactly once (O(delta)); a top-level block that is closed after
  a complete line is rendered once and dropped from the parser. `drain()` renders the open tail on a clone
  plus the line still arriving (O(open tail)) and diffs it against the previous drain. `append` = push +
  drain; feeds push per token and drain per frame.
- Only complete lines close blocks. A line ends at `\n`, `\r\n` or a lone `\r`; a `\r` at the end of the
  buffer waits for the next byte. `finish()` is the only end of input. Headings, thematic breaks and closed
  fences close as soon as their (complete) line is fed.
- Open fence: a partial last line that could still become the closing fence (<= 3 spaces, then only fence
  characters and spaces, any run length) is held back from the provisional code.
- `ParseStats`: `bytes_fed` (each source byte once), `lines_fed`, `closed_renders` (one per closed block),
  `tail_renders` / `tail_bytes`, `resets`.

### Identity and patches

- Block ids are a monotonic u64 counter, never reused. A provisional block keeps its id across appends while its
  start byte is unchanged (kind may change, e.g. paragraph -> setext heading -> table); `rev` bumps only when
  content changes. A closed block keeps the id it had as a provisional block.
- `append` returns `PatchBatch { revision, patches }`, applied in order to the block list:
  `InsertBlock { index, block }`, `UpdateTailBlock { index, block }`, `CloseBlock { index, block }` (final;
  never patched again), `RemoveTailBlock { index, id }` (a provisional block that vanished, e.g. a partial
  `-` that became a setext underline), `ResetBlocks { blocks }` (`reset(text)`, or `append` after `finish`).
  Indices only touch the tail region `[closed_count, len)`.
- `set_text(full)`: append when `full` extends the current source, else reset (maps client-core
  TextAppended / TextReplaced). `finish()` closes every tail block (an unclosed fence closes with
  `fence_closed = false`). `parse(text)` = one-shot.

### Links

`LinkTarget` on every link/autolink/image, classified on the decoded destination after stripping ASCII
whitespace/control characters browsers ignore: `Web` (http/https, `www.`), `Email` (mailto), `Thread`
(`goat-thread://v1/<id>`, legacy `t3-thread`), `File { path, line, column, end_line }` (`file://`, absolute POSIX
/ Windows / UNC paths, workspace-relative paths, `:42`, `:42:7`, `:42-64`, `#L10`, `#L10C5`, `#L10-L20`; port of
`packages/goat2-client/src/shared/markdownLinks.ts` `parseMarkdownFileLink` + `fileLinks.ts`), `Anchor`
(`#frag`), `Relative`, `Blocked { reason }` (`javascript:`, `vbscript:`, `data:` = dangerous; any other scheme =
unsupported, matching react-markdown's `defaultUrlTransform` on web).

### Pathological input (linear time, bounded depth)

- Emphasis: `openers_bottom` per (char, can_open, len % 3); styles applied by difference counters over the node
  list (no tree, no recursion).
- Code spans: backtick runs indexed per length once per leaf; per-length cursors only move forward.
- Brackets: only the top bracket is examined per `]`; "links cannot contain links" uses a watermark instead of
  walking the bracket stack; destination/title/whitespace scans use memoized next-delimiter finders; bare
  destination paren depth <= 32.
- Containers deeper than 32 stop opening (marker read as text); no recursion depends on input depth.
- NUL becomes U+FFFD in display text.

## Verification plan

- Unit + integration tests: CommonMark/GFM examples for each construct; UTF-16 spans checked against a naive
  `encode_utf16` model on Hangul, CJK, combining marks, emoji, ZWJ, flags, CRLF; link classification table.
- 28 KB stream replay (deterministic LCG chunking, 1..=12 bytes): mirror list rebuilt from patches equals
  `snapshot()` after every append; every closed block's (id, rev, content) never changes and never appears in a
  later patch; `min_scan_start` >= previous closed boundary; closed renders == closed blocks; after `finish`,
  content equals one-shot `parse`. Same for many random chunkings and for every split point of smaller docs.
- Adversarial: unclosed fences, `*`/`_` nesting storms, `[` / `](` / `](<` / `"` title storms, backtick storms,
  deep `>`/list nesting, 200 KB inputs under a generous time bound (quadratic would take minutes).
- Gates: `cargo fmt --all --check`, `cargo test -p goat2-client-markdown`,
  `cargo clippy -p goat2-client-markdown --all-targets --no-deps -- -D warnings`, `python3 scripts/check-layers.py`,
  `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`.

## A gate (pre-build audit)

Grok 4.7 (review task) and the aside Opus 5.5 advisor (its session could not read the worktree, so it
answered from the prompt). Resolutions:

| finding | resolution |
|---|---|
| P0 unfinished line parsed as EOF then closed (`foo\n---`, `# foo`, fence closer at EOF) | already planned: only complete lines close; pinned by `an_unfinished_line_never_closes_anything` and every-split-point tests |
| P0 equal/longer partial fence closer still shown | holdback covers any run length of the fence char plus spaces |
| P1 lists/quotes across blank lines, lazy setext | CommonMark algorithm keeps them open; pinned in `blocks.rs` and the split corpus |
| P1 table splitting a paragraph | last paragraph line becomes the header (cmark-gfm `row_from_string`), earlier lines stay a closed paragraph with its id; rows are not padded (memory stays linear) |
| P1 patch index ambiguity, `rev` on kind change, `set_text` after finish | sequential indices, ids on every patch, rev bumps on any payload change, text after finish resets |
| P1 link classification order | classify the decoded destination, then strip C0/whitespace, then fold case; `goat-citation` / `goat-context` targets, `network` flag, strict thread ids |
| P1 images vs the link watermark | watermark moves only for links |
| P1 single `~` | `~~` only (web `singleTilde: false`) |
| P1 CJK flanking | remark-cjk-friendly rule: a CJK character beyond punctuation keeps the run flanking |
| P1 entity scans, long fences O(n^2) | entity scans bounded (33 bytes); persistent parser makes push O(delta) |
| advisor: per-frame coalescing, one range per link | push/drain split; one `Link` entry with one display range per link |

Not adopted: per-block link-reference re-rendering (references stay unresolved by design), a UTF-16-only
display range (the brief asks for both units), a code-fence delta patch (O(open tail) per frame measured
fine: 200 KB open fence pushed byte by byte, drained every 512 bytes, well under a second in a debug build).
Inline syntax can span a whole paragraph, so a drain re-parses the open paragraph: a consumer with a very
long open paragraph drains less often.

## Verification (head of this branch)

- `cargo test -p goat2-client-markdown`: 46 tests (unit 10, blocks 11, inlines 9, streaming 10, utf16 2,
  pathological 4), all green. A temporary release-mode sweep (not committed) streamed 50 000 random
  documents like one-shot parses and parsed 200 000 random punctuation/control/CJK strings without a panic.
- 28 KB replay (4 seeds, 1-12 byte chunks, drain per chunk): mirror rebuilt from patches equals `blocks()`
  after every drain; closed blocks never change and are never named again; `bytes_fed == len`;
  `closed_renders == blocks`; final result equals one-shot `parse`.
- Pathological (100-200 KB): emphasis, bracket, destination, title, image, backtick, entity, angle and
  autolink storms, deep quotes/lists, wide tables; release build 0.67 s for all of them.
- `cargo fmt --all --check`, `cargo clippy -p goat2-client-markdown --all-targets --no-deps -- -D warnings`,
  `python3 scripts/check-layers.py --manifests` (0 violations): green.

## C gate (post-build review)

| round | reviewer | result |
|---|---|---|
| 1 | Grok 4.7 (continued from the A audit) | P0: `finish()` after text pushed onto a finished message dropped the reset's `ResetBlocks` (feed rewrote a closed block, or `apply_patches` panicked). Fixed: the reset leads the batch, then the closes; regression test failed before the fix. P1 "table continues on a pipe-less line" rejected: the GFM table example renders that line as a row. P2 "image cannot contain a link" rejected: CommonMark `![foo [bar](/url)](/url2)` is one image with alt `foo bar`. Both pinned by tests. P3 (C0 controls inside a scheme, double-encoded entities): no bypass, no change. |
| 2 | Grok 4.7 | NOT RUN: provider returned 402 (usage balance exhausted). |
| 2 | Codex gpt-6.1-terra xhigh (fallback for the round above) | No blocking findings; 45 tests green. Fix-forward done: one revision per combined reset+close batch; table-row doc says rows are not padded. |
| C | aside advisor, Opus 5.5 (read the files; needed `--permission full-access`, the default Guard mode blocks reads outside its folder) | No P0/P1. Fixed: a UNC path written with mixed separators (`/\server\share`) is `network`; entity spaces before a line ending are text, not a hard break. Noted below: per-frame cost of one large open list or quote. |

Cost note: a drain re-renders every open top-level block, so a reply that is one long list or one long quote
is re-rendered whole each frame until it closes (O(open block) per drain, linear per frame). Caching the
closed children of an open container is the next step if profiling on device shows it.

Follow-ups for the native renderer (outside this Layer-0 parser): GitHub alerts (`> [!NOTE]` is recoverable from
the quote's first paragraph), Codex directives, math and Mermaid / chart-json / live-html fences (available as
fence `info` / `language`), syntax highlighting (defer until `fence_closed`), media and file-chip interactions,
inline-code file candidates (`src/a.ts:42` in a code run). Reference links, footnotes and raw HTML stay
unsupported by design.
