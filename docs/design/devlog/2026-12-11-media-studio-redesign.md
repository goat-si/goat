# 2026-12-11: Media Studio redesign (visual-first studio, persistent library, lightbox)

## Goal

The owner's verdict on the first Media Studio (#5143): too much text, the place to view and save images did not
really work, and it should fit on one page with the left sidebar. Done means: a first-class **Media** destination on
the rail opens a full page whose sidebar holds the library filters and create options and whose well is the gallery
edge to edge with a floating prompt bar; every image or video opens full size in a lightbox with real Download, Save,
Edit, Reuse, Use as reference, Copy prompt and Delete; a chat's generated media opens in the thread's right panel
with the same actions and **Open in Studio**; generations no longer need a thread and land in a persistent host
library (chat generations too); mobile gets the same studio (gallery, prompt capsule, options sheet, viewer).

## Baseline

- Base: `origin/goat2` @ `4198e75c17f` (2026-12-11). Observed: the studio was a form docked above the chat composer
  (`apps/web/src/media-gen/MediaGenStudioPanel.tsx`), scoped to a thread, with path text fields for references,
  masks and keyframes; generation outputs existed only as chat attachments; no library, no lightbox, no download.
- Observed while verifying: `MessageMediaGrid.test.tsx` "promotes completed image_gen.imagegen" already failed on the
  base (#5143 attached `mediaGen` to image rows); fixed forward here. The web API client called `fetch` as a method
  of another object, which a real browser refuses ("Illegal invocation"); jsdom hid it. Fixed here with a test.

## Plan (vertical wiring)

| Layer | Pieces |
|---|---|
| Contract | `crates/goat2-contracts/src/media_gen.rs`: `MediaLibraryItem`, `MediaLibraryPage`, `MediaLibraryUpdateArgs`, `MediaInputUploadResult`, `MediaLibraryOrigin`, `MediaGenerationResult.libraryItemId` (TS + schema regenerated) |
| Core | `crates/goat2-host-media-gen`: `library.rs` (index, blobs, thumbs, inputs; cap 5000 keeps saved), `file_tokens.rs` (1 h capability tokens), `service_persist.rs` (records studio and thread outputs), studio context = no thread, input confinement, idempotent recovery of a paid output that could not be stored |
| HTTP | `crates/goat2-host-ws/src/media_gen_library_http.rs`: `GET /api/media-gen/library` (kind, saved, cursor, attachmentId), `PATCH`/`DELETE` (+ `POST …/delete` for the Pen tunnel), `POST /api/media-gen/inputs`, `GET /api/media-gen/file/<token>` (Range); thread-less generate routes; `goat2-host-kit` http_guard treats the file route like `/api/assets/<token>` and redacts the token |
| Shared client | `packages/goat2-client/src/{mediaLibrary,mediaStudioStore,mediaStudioDraft}.ts`: filters and queries, masonry balancing, one studio store (paging, optimistic save/delete, pending jobs, cancel, retry with the same key), the prompt draft and its validated request |
| Web | `apps/web/src/media-gen/`: `MediaStudioMode` (rail destination `media`), `MediaGallery`, `MediaPromptBar`, `MediaLightbox`, `MediaInspector`, `MediaMaskPainter`, `MediaPanelSurface` (right panel kind `media`), slimmer `MediaGenCard`; composer button opens the page |
| Mobile | `apps/mobile/src/features/media-gen/`: `MobileMediaStudioScreen` (route `media/:environmentId`, Library entry), `MobileMediaPromptCapsule`, `MobileMediaOptionsSheet`, `MobileMediaViewer` (share sheet save), the old form sheet removed |
| Copy | 9 web locales (`mediaGen.json`) and 9 mobile catalogs; labels of one or two words |

## Decisions

- Thread-less studio: a studio generation has no workspace; `outputPath` is refused; the library owns its blob.
  Chat (MCP) generations are recorded as thread-origin items pointing at the thread blob; deleting such an item
  removes the record only.
- Files are served by capability token (like asset URLs) so `<img>`/`<video>` load without headers; the hosted web
  loads them as blobs over the Pen session.
- Input confinement: a thread caller reads only its own thread's blobs; library files, uploads and other threads'
  blobs are reachable only in studio scope (the owner on loopback or a paired phone with operate scope).
- A studio output whose record fails is an error; its provider output is kept in memory for one hour under its
  request key so Retry (same key) stores it again without a second paid call.
- The page renders outside the v1 boundary: icons carry explicit width and height and the page uses its own CSS
  classes (`media-studio.css`), with media-only tokens for tiles and the lightbox; controls stay monochrome.
- Mobile delete uses `POST …/delete` because the Pen tunnel cannot send `DELETE`; no native bridge change.

## Reviews

- Independent review round 1 (Terra, high): FAIL with three P1 (cross-thread input reads, unrecorded studio output
  reported as success, retry minting a new key) and two P2 (link expiry on an open gallery, blob URLs not revoked).
  Fixed in `ba44d45ff6f`.
- Round 2: FAIL with one P1 (retry after a storage failure still called the provider again) and two P2 (link
  refresh dropped loaded pages, preview URLs on draft replacement). Fixed forward in `13ec49114de` with a test
  that counts provider calls; no third round (rule: at most two).

## Verification (observed)

- `cargo fmt` check, `cargo clippy -p goat2-host-media-gen -p goat2-host-ws --all-targets -- -D warnings`: clean.
- `cargo test -p goat2-host-media-gen -p goat2-host-ws`: 22 + 302 passed. `goat2-host-kit` tests: 201 passed.
  `cargo check -p goat2-host`: ok. `git diff origin/goat2 -- crates/goat2-host-core`: empty.
- `packages/goat2-client` media tests 18 passed; web media-gen unit 9 passed; web Media page browser test light + dark
  2 passed; mobile media-gen + coverage suites 1820 passed; full mobile suite 931 files passed (mobile lane).
- `pnpm --filter @goat2/web typecheck`, `pnpm --filter @goat/mobile typecheck`, `node scripts/check-ratchets.ts`,
  `node scripts/check-surface-parity.ts`, `node scripts/check-web-i18n.ts` (0 missing, 0 new hard-coded), `python3
  scripts/v1-lift.py --check` (0 problems; `rightPanelStore.ts` adaptation re-pinned): pass.
- Rendered against a real scratch GOAT Dev host seeded with library items: Media page light and dark, hover
  actions, lightbox with Before/After, prompt bar menu; mobile Media screen on the iOS Simulator (Dev build of
  this head, Hermes).

NOT RUN: Windows and Linux host runs; a real paid provider generation (no keys on the scratch host); hosted web over
Pen; Android emulator; mobile share sheet save to Photos on a device.
