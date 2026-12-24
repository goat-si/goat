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
