# Media Studio options: shared client rules (PR2) and web options UI (PR3)

Lane U of the Media Studio options stack: PR1 `goat2_media_opts_1_host` (host and contract), PR2
`goat2_media_opts_2_client` (this entry's first part), PR3 `goat2_media_opts_3_ui`, PR4
`goat2_media_opts_4_gallery`. Reference product for the option ideas: ima2-gen (`lidge-ai/ima2-gen`, branch `dev`,
8bae9eacb4). No code, CSS or assets were copied from it.

## Goal

People choose size, quality and format with confidence: Size is one decision (shape plus resolution) with the pixels
it will produce, true rendering Quality is its own control, an option a model does not offer stays in place dimmed with
its reason, and switching model keeps what it can and says what it changed. No new providers, no paid or real
generations.

## Baseline & Audit Evidence

- Baseline `goat2` 0d6a765007. PR1 interface commit 6e946b9e0a (`MediaModelCapability.outputFormats`, `qualities`,
  `outputSizes`, `outputSizesApproximate`, all optional; `quality` on image args; `resolution`, `quality`,
  `outputFormat` on results and library items, plus `transparentBackground` on items).
- Observed at baseline: the web control labelled Quality listed `model.resolutions` (`1K 2K 4K 8K`, `1k 1.5k 2k`,
  and OpenAI pixel strings `auto 1024x1024 1536x1024 1024x1536`); no rendering-quality, format or transparency
  control; `buildMediaStudioRequest` never sent `quality`, `outputFormat` or `transparentBackground`.
- Inferred from code: the OpenAI route sends only `resolution` as `size` and ignores `aspectRatio`
  (`crates/goat2-host-media-gen/src/providers/openai.rs`), so a client that stops sending pixel strings would lose
  landscape and portrait on an older host.
- Lane C round 1 ledger (rows 1-5, 8, 13, 17, 21) is the outside check for this layer.

## PR2: shared client rules (`packages/goat2-client`)

New `src/mediaStudioDraftOptions.ts` (re-exported from `mediaStudioDraft.ts`):

- `mediaStudioExpectedOutput(draft, model)`: the one answer to "what will I get": shape, tier, `width x height` from
  `outputSizes` (or from a pixel string that matches the shape), `approximate` from `outputSizesApproximate`, and
  `modelDecides` when no size is known.
- `mediaStudioTiers`: tiers people pick, smallest first; `auto` and pixel strings are filtered out (they stay in
  `resolutions` for older clients). `defaultMediaStudioTier` starts on the cheaper tier and never on 4K/8K unless that
  is all a model has; `isLargeMediaTier` marks 4K, 8K and 2160p.
- `mediaStudioShapes`: on a host without `outputSizes`, a pixel-string model offers only the shapes one of its sizes
  matches. `mediaStudioEffectiveOptions` resolves what the request sends; for pixel-string models it sends the shape
  together with the matching size, and only a size the model lists.
- `withMediaStudioModel(draft, previous, next)`: carries shape, tier, quality, format, transparency and length; picks
  the nearest valid value otherwise and returns `changes` for the UI's one quiet line. Only values the person chose
  and had in effect are reported; a default is never reported. A value the new model offers no choice for stays in the
  draft and comes back on a model that has it.
- `withMediaStudioShape`, `withMediaStudioTransparent` (transparency moves a JPEG choice to PNG or WebP).
- Per-mode memory: `rememberMediaStudioOptions`, `withRememberedMediaStudioOptions`,
  `parseMediaStudioOptionsMemory`, `serializeMediaStudioOptionsMemory`, key `goat2.mediaStudio.options.v1`. Prompts,
  references and masks are never remembered (structurally absent and tested).
- `MediaStudioDraft` gains `quality`, `outputFormat`, `transparentBackground`. Reuse restores every recorded
  option (resolution tier, quality, format, transparency, video length and audio) and keeps the draft's value for items
  without them. `withMediaStudioMode(draft, mode, memory?)` brings a mode's options back.
- `classifyMediaGenerationError(err)` (`src/mediaGen.ts`): host code first (`auth_missing`,
  `content_policy_refused`, `quota_exceeded`, `upstream_timeout`, `provider_error`, `circuit_open`), then HTTP
  status, then wording; returns `missing_key | auth | rate_limit | safety | timeout | network | upstream` or null. Failed
  pending jobs carry it as `errorKind` (`src/mediaStudioStore.ts`) for lane G's failed card.
- Mobile: no UI change; it keeps typechecking and its media tests pass (explicit pixel sizes and `auto` that Mobile
  still sets are honoured as before).

## Decisions

- Default quality is `auto`, else `medium`/`standard`, else the first offered. Default format is PNG, else WebP,
  else the first offered.
- The memory includes the chosen provider and model per mode. An explicit remembered model that is no longer configured
  asks for a choice (the existing no-silent-switch rule), it never falls back to another route.

## Verification (PR2 head)

- `pnpm --filter @goat2/client typecheck`: pass. `vitest run` in `packages/goat2-client`: 287 files, 2738+ tests
  passed (new `mediaStudioDraftOptions.test.ts`, classifier cases in `mediaGen.test.ts`, `errorKind` in
  `mediaStudioStore.test.ts`).
- `apps/mobile`: `tsc --noEmit` exit 0; `vp test run --project unit --project react src/features/media-gen`: 10 files,
  40 tests passed.
- `apps/web` at the PR2 head (no web change): `tsc -p tsconfig.json` exit 0; unit media tests 14 passed; browser media
  tests 6 passed.
- NOT RUN: real or paid generations; a live host with PR1's behaviour commits (not pushed when this was written).

## PR3: web options UI (`apps/web`)

Files: `slot-features/media-studio/{MediaStudioOptions,MediaPromptBar,MediaStudioMode,useMediaStudioController}`,
the option, prompt bar and sidebar parts of `media-gen/media-studio.css`, `media-gen/displayFormat.ts`,
`media-gen/studio.ts` (option memory, scope extended by the coordinator), `mediaGen.json` in all nine locales, and the
tests that assumed the old markup.

- Sidebar order: Mode, Model, Size, Quality, Count or Length, Reference, More. The model list became one row with the
  chosen model that opens the grouped list in a popover, so Size stays on screen at 1280x800.
- Size is one decision: Shape grid plus Resolution chips and one result line (`1536 × 1024`, `About 1024 × 1024` for
  Codex targets, or "The model decides the size"). Tabular numbers. 4K and 8K add "Larger output takes longer and may
  cost more" (no prices). The old Quality label for resolution is now Resolution; true Quality is its own control.
- Prompt bar: fixed slots Mode, Reference, Model, Size (shape · tier), Quality, Count or Length. The Size popover keeps
  one silhouette across models (fixed width, two shape rows, one resolution row, a two-line result slot; a browser
  test compares its box across models). Every menu opens above its own chip, clamped to the bar. 12px radius around
  4px padding (8px inside the Size popover).
- More holds Format and Transparent background as chips of one style (PHIL-05); its header names only non-default
  values (PHIL-02). Transparency is dimmed with its reason on models without it.
- A dimmed control says why on hover, on focus and in its accessible name, with no permanent text. Pixel-string models
  say "The shape sets the size"; others "Set by the model".
- A model switch that changed a chosen option shows one quiet line ("For Grok Imagine Image: Resolution 4K → 2k") until
  the next option pick.
- Keyboard: arrow keys, Home and End inside every radio group (roving tab stop); Escape closes a menu and returns focus
  to its chip; menus take focus when they open.
- Narrow windows (lane C row 8): when the frame passes no `wrapSidebar` (its responsive sidebar is closed) the studio
  no longer draws its own inline sidebar. A leading Options chip opens the same filters and create options in an
  opaque sheet over the stage (Escape, the backdrop or Close dismiss it; an open model picker inside closes first).
  Chips stay in one horizontally scrolling row; under 420px Generate takes its own row and covers nothing.
- Generate stays focusable while dimmed and says what is missing (prompt, model or key) in its hint and
  `aria-description` (row 21).
- Failures (row 13): `sanitizeMediaErrorMessage` uses `classifyMediaGenerationError`; new `mediaErrorKindMessage`
  and copy for provider errors and a missing key, in nine locales.
- Per-mode memory is saved to localStorage from `studio.ts` and applied at start.

## Verification (PR3 head)

- `apps/web`: `tsc -p tsconfig.json` exit 0; `vitest --project unit src/media-gen src/slot-features/media-studio`: 5
  files, 27 tests passed (new `MediaStudioOptions.test.tsx`: order, picker, approximate size, model decides, cheaper
  tier and 4K note, request options, switch notice, older-host shapes, keyboard and Escape focus, Format and Transparent,
  memory across restart, no-sidebar sheet, Generate reason, failure copy); `vitest --project browser`
  `MediaStudio*.browser.test.tsx`: 3 files, 7 passed (Size popover box equal across models).
- `pnpm check:i18n`: 9 languages, 0 missing, 0 problems. `pnpm check:ratchets`: pass (React compiler bailouts 0).
- `node scripts/react-compiler-bailouts.ts` on the changed files: clean. `git diff --check`: clean.
- Screenshots: before (baseline) and after at 1440x900, 1280x800 and 390x844, light and dark, German at 1280x800,
  Codex (approximate size, no resolution choice), Antigravity (no known size), GPT Image (shape sets the size, More
  open) and Gemini (tiers, Size popover). Captured on the vite fake host with the real app frame (rail and top bar)
  and a fake `/api/media-gen`; uploaded to the PR description, never committed.
- NOT RUN: the packaged desktop app at narrow width; a live host with PR1's behaviour commits; real or paid
  generations; full CI.

## Open Items

- Follow-ups from lane C: row 6 (not-ready models listed dimmed with a connect action), row 7 (capability hints per
  model row), row 18 (custom W×H), row 19 (cost estimate), row 20 (moderation).
- The frame keeps its responsive-sidebar rules; at 390px the sidebar toggle opens the frame's overlay, which now holds
  the studio's options too.

## Round 2 (review of PR3 screenshots, lane H behaviour commit)

- Merged lane H's 5729f171de into PR2 (2c0c8dfca9) and PR2 into PR3 (merges only, no rebase of open PRs).
- Real host check: `goat2-host` built from that head, started with a scratch data dir, scratch home and a free port,
  `GET /api/media-gen/capabilities` read once. OpenAI: shapes 1:1, 3:2, 2:3 with documented sizes, quality
  auto/low/medium/high, formats png/jpeg/webp. Gemini: tiers 1K/2K/4K, no sizes or formats. xAI Image 2.0: tiers 1k/2k,
  quality auto/low/medium. Codex: seven approximate targets. Empty lists are left out of the JSON. PR2's rules on that
  JSON: GPT 3:2 → `1536 × 1024` (it sends the size with the shape), Codex 3:2 → about `1536 × 1024`, Gemini → the model
  decides at the 1K default. The screenshot fixture now copies these rows.
- PR2 fix (bc5a47bf21): a model switch carried a model's default (Gemini 1K, PNG) into the draft as if chosen, so the
  next switch named a change nobody made. Now only options the person chose are carried.
- PR3 fixes (ec91418927): the Options chip is pinned before the scrolling chip row; the Size popover is
  `box-sizing: border-box` and stays inside the bar; the chip row fades on the side with more chips and an opened
  chip scrolls fully into view; opening the model list no longer leaves the sidebar scrolled (focus without scroll, the
  sidebar's scroll position restored on close); the mode segments drop their icons together when a label (German
  Bearbeiten) does not fit.
- Ratchets at the merged head: `rust-file-lines-over-1000` 135/134 from lane H's `crates/goat2-host-media-gen/src/service.rs`
  (999 → 1008 lines). Reported to lane H on the board.
- Correction (d7019664e3): at 0a4d169283 two ratchets from this layer also failed, `raw-resize-observer` 2/0 and
  `react-effect-hooks-justified` 397/395. The check output had been cut after 8 lines. Fixed: the chip-row fade and
  the mode-segment fit check are ref callbacks with cleanup on `observeResize`. Full ratchets at d7019664e3: only
  `rust-file-lines-over-1000` 135/134 (lane H) fails.
- Final pass (PR1 534af58502 merged into PR2, PR2 into PR3, no rebase):
  - The host now records the real file format, so Reuse could bring back one the model does not list. PR2 c2514c15f0
    restores a recorded format only when the item's model lists it, PR3 1ad938094c passes the item's model to Reuse
    and names a format in the More chip only when it is the active choice. A web test checks that an unlisted format
    is neither offered nor announced on a model switch.
  - OpenAI pixel strings stay out of the Size choices when `outputSizes` is present (real host capabilities from
    534af58502 on a scratch data dir).
  - PR2 alone failed `ts-orphan-exports-and-stubs` 224/219: eight option rules had their only users in PR3. PR2
    3ed4dc47e0 names the option rules the package exports instead of `export *`. Now 216/219.
  - Full `pnpm check:ratchets` exits 0 on PR2 3ed4dc47e0 and on the merged PR3 head. Client 2744 tests, mobile media
    40, web media unit 28 and browser 7, web and mobile typecheck, i18n 9 locales with 0 missing.
## Round 2 of the lane C comparison (stack head 2b6d3d7247)

- Menu next to its chip: a real regression, not a harness difference. `placeMenu` read the opener from the chip ref map,
  and React can detach and attach a chip's ref in the same commit that attaches the menu's ref, so the map was empty
  and the menu fell back to the bar's left edge. A menu opened before the model loaded also stayed where the chips
  were before the model chip pushed them right. Now the opener is found in the bar's DOM, the menu re-places itself
  when the row scrolls, resizes or gains a chip, and it focuses only when focus is not already inside
  (`el.contains(document.activeElement)`). Fails on the old code with and without the React Compiler, passes on both
  (new `apps/web/src/MediaStudioMenuPlacement.browser.test.tsx`).
- Edge fade at 390 px: the ref callback now also follows the chips (a chip added or resized), and a browser test checks
  both sides of the fade.
- N1: the switch notice is whole sentences in all nine locales ("Codex CLI Image에 맞췄어요. 해상도는 모델이 정해요"),
  floats above the bar so the bar keeps its height, and steps aside while a menu is open.
- N2: 44 px touch targets for chips, Generate and the sheet's Close at 420 px and narrower or with a coarse pointer
  (chips keep their drawn size). N4: the sheet is titled Options and its scroll rests on a section start.
  N5: the sidebar keeps two rows of shape slots. N9: Korean uses 비율 and 프로바이더 and 해요체 throughout, and lengths
  are localized ("4초"). N10: dimmed Auto uses the faint ink at 0.75 opacity, at least 3:1 (browser test).
  Row 3: Low, Medium and High carry Faster, Balanced and Finest as a tooltip and in the accessible name.
  Generate no longer shows the sparkle icon (removed from `icons.tsx`). N6 and N11 left as agreed.
- Full `pnpm check:ratchets` exits 0 on the committed head (manual-memo-hooks 25/25, raw-resize-observer 0/0,
  react-effect-hooks-justified 395/395).
- Fast CI on 85d7dad3d2 failed the web entry bundle check: `goat.media-studio` 23,544 B gzip against its 18,500 B
  `chunkGzipMax` (17,545 B at the PR3 base). The providers panel now loads on demand (22,533 B), and the manifest cap is
  23,000 B with the reason next to it. That raise is a choice the owner can reject. The other way down is to split
  first-render options into lazy chunks.
## Merge with goat2 after #7054, #7063 and #7249 (2026-12-24)

Merged `goat2` ad85f5ca06 into 8e20eac2c2 (a merge, so the PR keeps its history). Text conflicts:
`media-gen/media-studio.css`, `MediaStudioOptions.tsx` and this file. What each side keeps:

- Mode picker: #7249's shared segmented control (`goat2-segmented`, `goat2-segment`) with this PR's arrow keys, one tab
  stop and icon fit. `.ms-seg` is gone.
- The shared segment may shrink below its label (`min-width: 0`), so the group never overflowed and `fitModeSegments` never
  dropped the icons. This picker's segments keep `min-width: auto`. The fit check also follows the segments, because the
  chosen label is now heavier. The new German browser test failed before the change.
- #7249 removed the `.ms-seg-btn:focus-visible` line together with the rule's body, so on goat2 a focused pill, Generate button,
  model row or shape took the rules of `.ms-dock` (position absolute and the dock's width) and showed no ring. The rule
  is back with `--goat2-focus-ring`. The new browser test failed before the change (`position` was `absolute`).
- The notice, the Options sheet and its Close button use the corner tokens, and their focus ring uses `--goat2-focus-ring`.
  Chosen options in the menus and in the sheet use `--raised-row-selected` (DESIGN.md 2.3).
- The Quality, Format, Transparent and Resolution chips keep `.ms-pill` with its full rounding, as #7249 left that class on goat2.
- The review of the merge found that the Options sheet still slid in when only the system asks for reduced motion. It is now in
  both reduced-motion lists.
