# P2-04: terminal rendering, WASM, transport and storage precision

## Goal

A terminal that streams fast allocates little, draws glyphs where the font puts them, shows Korean composition in the grid and
shows inline RGBA images. The markdown cache is small. A client that stops reading is let go. A damaged search index
repairs itself. Roadmap entry: `docs/prd/2026-12-25-roadmap/P2.md` `P2-04`. Work class C3.

## Baseline & Audit Evidence

Baseline `origin/goat2` `c97eca55b2` (2026-12-24). Observed there unless marked otherwise.

| Fact | Consequence |
|---|---|
| `core.ts` `readRow` makes a cell, two colors and a string for every cell of a dirty row | W1 |
| Cell width is already snapped to device pixels, so one row has one sub-pixel phase | 1/64 px does not multiply atlas entries (W2) |
| The terminal is opaque unless Liquid Glass is on (`ThreadTerminalDrawer.tsx:643`), and rows with another background take the shaped path | Glyphs can be drawn on the real background, which is what RGB antialiasing needs (W3) |
| A synchronized update can hold frames for up to 20 s (`surface.ts`) | Composition must repaint without a new core snapshot (W4) |
| Kitty graphics is compiled out of the WASM build. The unmodified build reproduces the vendored bytes (`build-libghostty-wasm.sh --check`), and a two-file patch builds | W5 |
| `vite.config.ts:307` asks for ASCII output and nothing checks it | W7 |
| The markdown cache keeps 500,000 characters, about 10 MB, also for text still on screen | W8 |
| `connection.rs` awaits `sink.send` inside its select loop. While it waits, the heartbeat rule in the same loop cannot run | R1 |
| OSC 7577 is how a program tells the terminal core how to start it again. The core checks a token of its own and does the resume. hc 0.1.23 passes the frames through to viewers (observed with a private core) | The host detects, and never runs or keeps the command (R2). This corrects `2026-12-09-w44-terminal-ghostty-parity.md`, written before 0.1.23 |
| The core has no method for ports | The host reads them from the OS (R2) |
| No core release after 0.1.23 (0.1.24, 0.1.25, 0.1.26 and 0.2.0 answer 404) | No bump |
| `goat2-thread-store` has no FTS table. The host's thread search is in `goat2-host-search`, contentless, and opening it never reads the FTS pages | The helper lives in `sqlite_space`, the search index uses it (R3) |
| `std::fs::copy` and one `io::copy` copy a whole database in one call | R4 |

## Decisions

### Web

- **W1 cells** (`plainCells.ts`, `core.ts`). A narrow, unstyled, unselected printable ASCII cell (32 to 126) or empty cell is one
  frozen object per color pair. At most 32 color pairs, then the table starts again. Colors are compared as numbers before
  an object is made. Everything else keeps its own cell. `sameRow` skips cells that are the same object.
- **W2 phase** (`webglAtlas.ts`). `q = round(x * 64)`, column `q >> 6`, phase `(q & 63) / 64`. A position just below a
  whole pixel no longer makes a second entry one column to the left.
- **W3 RGB antialiasing** (`webglAtlas.ts`, `webglRenderer.ts`). When the background is opaque, the platform is not macOS (which has
  none) and the phase is 0, glyphs are drawn on the snapshot's background in an opaque canvas, so the browser may use its
  own RGB antialiasing. At another phase neighbouring boxes share a column, so they stay transparent. A background change
  clears the atlas. The browser and the person's font settings decide whether RGB is used. We never force it.
- **W4 composition** (`preeditRow.ts`, `surface.ts`). The composition becomes underlined cells of the cursor row in the painted
  snapshot, with widths from the library. It repaints from the last snapshot, so a synchronized update never delays it and is
  never cut. The DOM element stays and is shown when the grid cannot take it: cursor hidden or out of view, text that does
  not fit the row, or a size or font change still to be applied.
- **W5 images** (`patches/0005`, `kittyImages.ts`, `imageLayer.ts`). WASM gets Kitty graphics with the direct medium only. One image is at most
  8 MiB, and so is the storage of a screen. All image data, also of unfinished and compressed images, shares one region of 20 MiB with its own page
  allocator, because the WASM allocator never gives freed memory to another size. When it is full, the oldest images go: first the active
  screen's, at least an eighth of its bytes at a time, then the other's. A terminal has one unfinished image. The size of an image is reserved from its first chunk, and compressed data must
  inflate to exactly that size. Raw RGBA (`f=32`) and RGB (`f=24`) are drawn. PNG is refused, no decoder is installed. Images with `z >= 0` are above text.
  With `z < 0` they show only through blank cells. Unicode placeholders are not drawn. The patch also bounds the rows an image can move the cursor, keeps the
  limits over a reset, releases the pins of replaced and evicted placements, and drops a loading image when its data is refused.
  `core.write` sends everything through its 8 KiB scratch buffer, so output never needs an allocation from a full instance.
- **W6 memory proof.** The maximum of an instance goes from 64 to 192 MiB. Measured: with the 64 MiB binary of the baseline, resizing a full scrollback of
  links after using the other screen already failed without any image (it needs 68 MiB). With links in the whole scrollback, floods of six kinds of
  images and grids up to 240x70, memory settles between 54 and 87 MiB and stays there. In a 480x135 grid it reaches 187 MiB, with or without images.
  Known limit: at 640x180 with a scrollback full of links a resize can still fail, as it did before and far earlier. Typical use is 7 to 32 MiB.
- **W7** `verifyAsciiBundle` names the file, position and character of the first non-ASCII character of each emitted script. It found that workers are built without the ASCII setting
  (12 scripts); `vite.config.ts` now sets it for them too. The PDF worker is copied from its package as it is and is the one exception.
- **W8** (`markdownRenderer.ts`). Mounted text is counted by its users. Only text nobody shows is in the LRU: 64 entries, 4 MiB
  at 20 bytes per character plus 4,000 per entry. An entry above half the limit is not kept.

### Host

- **R1 drain guard** (`goat2-host-ws` `ws/tcp_drain.rs`). A sink around the client's socket. When a write has to wait, it reads
  tcpi_bytes_acked once a second. No new byte for three ping intervals (90 s), the heartbeat's own limit, ends the connection. Time
  the host did not run is subtracted. There is no timer while writes go through. The kernel confirms in steps of its buffer, so a client
  that reads less than about 4 KB a second is let go too. Linux only. Phones and other machines come through Pen and have no TCP
  socket here. The UI port's listener makes a second handle of each accepted socket, which the connection drops with the socket, and a layer
  puts ConnectInfo<SocketAddr> back for its readers. goat2-host/src/server.rs calls tcp_drain::serve. goat2-host-core is unchanged.
- **R2 terminals** (goat2-host-terminal). The OSC parser reads a well-formed OSC 7577 report (pid, time, argv or clear=1, 64-digit mac last)
  as "announced" or "taken back", with the program's pid and never its command. The host has no key to check the mac, so this is what a program
  said, and nothing acts on it. A prompt (OSC 133;A) ends it, and a new attach makes it unknown because output was missed. Reports over
  4 KiB are not seen. terminal/ports.rs finds listening TCP ports of a terminal's session and descendants: /proc on Linux, ps and lsof on macOS
  (ids and ports only), unknown on Windows and, on Linux, when a program belongs to another user. Both are in the answer of terminal.list as ports and
  resumeAnnounced, null when unknown, behind the same grant. goat2-host-mcp-dispatch adds them to the core crate's answer and the catalog's
  output schema names them. Mirror terminals get null.
- **R3 search repair** (`goat2-thread-store` `sqlite_space.rs`, `goat2-host-search`). `heal_fts` runs FTS5's integrity check. Damage is
  repaired in one transaction by the caller's refill and checked again, or rolled back. The search worker runs it once after its backfill, and at once, without the check, when a write reports damage. Damage that
  is reported again marks the file for the next open. The check
  has a time limit, and both stop with the host. Message text is in `messages`, so no thread is read again. Document text
  (added to this index by another change on 2026-12-25) is repaired the same way from `document_text`. When SQLite cannot even empty the
  damaged table, a mark in `meta` makes the next open recreate the file, which the backfill fills from the threads.
- **R4 backup copy.** Copies go 4 MiB at a time and ask between pieces whether to stop. A stopped or failed copy leaves nothing behind.
  The copy before a card index rebuild gives up after 30 s: the index is rebuilt from the threads anyway. The artifact copy has no limit.

### Outside this lane

Rebuilding the Android and iOS terminal libraries, which the roadmap entry also names, is not in the lane brief.

## Acceptance

| Row | Trigger | Observable result | Verifier |
|---|---|---|---|
| W1 | Two rows of plain text; styled, selected, colored, wide, inverse cells; theme change | Same object for the same letter; styled cells keep their style; new colors after the change; table bounded | `core.test.ts`, `plainCells.test.ts` |
| W2, W3 | Ratio 1.1 and 1.25; opaque and transparent; background change | One entry per letter; same pixels as the Canvas painter at phase 0; no stale background | `webglAtlas.test.ts`, `engine.browser.test.ts` |
| W4 | Compose, shrink, commit, blur, open synchronized update, hidden cursor, last column | Grid shows it at once; row restored after; DOM only as fallback; bytes sent unchanged | `preeditRow.test.ts`, `surface.test.ts`, browser test |
| W5, W6 | `f=32`, `f=24`, `t=f`, over the cap, scroll, delete, floods | Drawn at its cell; refused with a reply; memory bounded | `kittyImages.test.ts`, browser test, `build-libghostty-wasm.sh --check` and `--test` |
| W7 | A script with a non-ASCII character; the real build | Named problem; build passes | `check-entry-bundle.test.mjs`, `check-entry-bundle.mjs` |
| W8 | 65 unmounts, large texts, same text twice | Bounds hold; mounted text never evicted | `markdownRenderer.test.ts` |
| R1 | Real socket whose client stops reading; one that reads slowly | Closed after the limit; kept | `cargo test -p goat2-host-ws tcp_drain` |
| R2 | Frames split over chunks, `clear`, prompt, oversize; a process that listens, then closes | Flag only; the port, then no port | `cargo test -p goat2-host-terminal`, `-p goat2-host-mcp-dispatch` |
| R3 | FTS records damaged; an FTS b-tree page overwritten; stop during a repair | Search finds the message again without reading a thread; file recreated at the next open; stop is quick and nothing is half done | `cargo test -p goat2-thread-store`, `-p goat2-host-search` |
| R4 | Stop after the first piece; 9 MiB file | No file left; same bytes | `cargo test -p goat2-thread-store` |

Also: `cargo clippy -D warnings` and `cargo fmt --check` for the touched crates, web typecheck, `check:ratchets`, `check:parity`,
`scripts/check-discipline*`, `scripts/check-layers.py`.

## Audit (Phase A)

Independent audit (Opus 5.6, high), one round: GO-WITH-FIXES, 7 blockers. All are folded into the decisions above: images that move the cursor
4,294,967,295 rows (a 60-byte hang), limits lost on reset, memory with images plus text, pins that were never released, FTS damage that
`delete-all` cannot clear, a repair that blocks shutdown, and `ConnectInfo<SocketAddr>`. Of the other findings: one opaque canvas for all
glyphs, `e2e/terminal-ime-preedit.spec.ts` joins the change, and the artifact copy is made with mode 0600.
Reported by the audit and checked here: the core passes Kitty APC to live viewers (private hc 0.1.23), and a late attach gets no images.

## Code review (Phase C)

Independent review (Opus 5.6, high), two rounds. Round 1 at `b10335a68c`: FAIL, one P1. Images could take the memory the text needs, because freed
WASM memory is only used again for the same size class, and three P2: repair not started for damage already reported, ports hidden by one ended
child, composition repaints that read half-changed images. All fixed in `336a32e865`. Round 2 there: PASS, 0 P0, 0 P1. Its P2 and P3 are fixed after it, without a third
round: one repair per run and then a new file at the next open, larger eviction steps, room for a support query, the higher memory maximum.

## Verification

On the merge with origin/goat2 of 2026-12-25 (`ae675c51ab`), on Linux:

| Check | Result |
|---|---|
| Clippy `-D warnings`, all targets, nine touched crates; `cargo fmt --all --check` | pass |
| `goat2-host-ws` library tests | 747 passed |
| `goat2-host-search`, `goat2-host-terminal`, `goat2-thread-store` library tests | 162, 159, 144 passed |
| `goat2-host-store` artifacts; `goat2-host-mcp` and `goat2-host-mcp-dispatch` terminal, catalog, schema, describe | 117; 36 and 15 passed |
| `goat2-host` integration tests `tcp_nodelay` and `ws_host` | 1 and 19 passed |
| Web typecheck | pass |
| Web unit tests of terminal and markdown; terminal browser tests | pass |
| Real build with `check-entry-bundle.mjs`; `build-libghostty-wasm.sh --check` | pass |
| `check:ratchets`, no cap changed | pass |

Before that merge, on the same lane code: the patched library's own tests (`--test`), `check:parity`, `check:frontend`, `check:i18n`, `check-discipline`, `check-layers`.

The drain guard's test fails without the guard. Seven of the new image tests fail with the first WASM build of this lane.

`e2e/terminal-ime-preedit.spec.ts` passes against a warm dev server. 11 of the 12 specs of `e2e/terminal-drawer.spec.ts` fail on the lane machine, and the same
11 fail there with upstream's web files.

NOT RUN: macOS and Windows builds and tests, so the `ps` and `lsof` path of `ports.rs` is only parsed in tests. The packaged app. A real GPU: browser tests use a
software one. The changes after review round 2 (its own findings, document repair, build fixes) had no further review.

### Second merge with goat2

`781ff327e7` merges origin/goat2 at `b4432d48e7`. The one conflict was `markdownRenderer.ts`: `retain` replaces `remember`, and it does not
keep the provisional elements of #7359. `markdownHtmlParserState.test.tsx` now calls `retain`.

Passed on Linux: Clippy `-D warnings` for the nine touched crates, their library tests except as below (`goat2-host`: `server::` only),
`tcp_nodelay`, `ws_host`, `koreanOneWord.test.ts`, web unit tests of terminal, markdown and i18n, web typecheck, `check:ratchets`,
`lint:oxlint` and `check-entry-bundle.mjs`.

Two `headless_browser_host_tests` of `goat2-host-mcp-dispatch` fail on the lane machine, where Chromium finds no usable sandbox. They fail
there on `b4432d48e7` too.

NOT RUN after this merge: browser tests, e2e specs, macOS and Windows.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat/60d12b64` | P2-04 lane | this entry | see the PR |
