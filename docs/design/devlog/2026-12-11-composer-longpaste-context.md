# 2026-12-11 — Composer Long-Text Paste `.txt` Chips, Reverse-State Unwrap & Context Input Optimization

## Status

- **Phase**: D (Done — C-Gate R2 passed with 0 P0/P1, Web Light/Dark & Mobile iOS Simulator Hermes paired E2E verified)
- **Work Class**: C3 (shared `@goat2/client` policy + Web & Mobile composer parity + hot-path latency + i18n)
- **Base SHA**: `613edc4b4b0` (merged `origin/goat2` @ `13ac81a0e8b`)

## Objective

Unify long-text paste classification, `.txt` attachment chip metadata, 1-click reverse-state inline unwrap, attachment path/dedup routing, and composer typing/context-budget ergonomics into a pure, platform-neutral single source of truth in `packages/goat2-client/`, consumed identically by Web/Desktop (`apps/web/`) and Mobile (`apps/mobile/`).

## Non-Overlap Boundaries

Untouched by design:
- `apps/web/src/hosted/hostedPenTransport.ts`
- `apps/web/src/v1/seam/goat2/timeline/assetUrl.ts`
- `crates/goat2-host-assets/src/assets/thread_media.rs`
- `crates/goat2-host-core/src/`
- `packages/v1/`
- `scripts/ratchets.json`
- `apps/web/src/v1/components/chat/workspaceFileDrop.ts` (v1-lifted verbatim)

## 4-Layer Vertical Wiring Table (Updated Post A-Gate R1)

| Layer | Target Files | Wiring & Invariants |
|---|---|---|
| **L1 — Shared Pure Core (`@goat2/client`, `goat2-client-impure-imports: 0`)** | `packages/goat2-client/src/terminalChatBridge.ts` (upgrade `utf8Length` to zero-alloc `charCodeAt` surrogate-pair loop), `packages/goat2-client/src/composerPaste.ts`, `packages/goat2-client/src/composerAttachmentPolicy.ts`, `packages/goat2-client/src/exports/composer.ts`, `packages/goat2-client/src/index.ts`, `packages/goat2-client/package.json` | Reuse `utf8Length` from `./terminalChatBridge.ts` (do NOT re-export it from `exports/composer.ts` to avoid `TS2308`). Unified constants: `COMPOSER_PASTE_COLLAPSE_MIN_BYTES = 5 * 1024`, `COMPOSER_PASTE_COLLAPSE_MIN_LINES = 25`, `COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS = 25_000`, `COMPOSER_PASTE_MAX_INPUT_CHARS = 120_000`, `COMPOSER_PASTE_PREVIEW_MAX_CHARS = 120`, `COMPOSER_DRAFT_NEAR_LIMIT_CHARS = 96_000`. `sanitizePastedText(raw)` strips BOM, normalizes EOL, strips hidden bidi/tag chars. `classifyComposerPaste(input)` accepts `wouldExceedInputLimit` (or `currentDraftChars` + `selectionChars` + `maxInputChars`) so wire-limit overflow (`> 120,000` chars) overrides `below_threshold`, `single_url`, and `inside_code_block` — returning `disposition: "attachment", reason: "input_limit"` when attachable or `exceedsInputLimit: true` when unavailable. `nextPastedTextFileName`, `buildPastedTextChipMeta`, `canUnwrapPastedTextInline`, `unwrapPastedTextInline`, `cyrb53`, `composerAttachmentDedupKey`, `deduplicateAttachmentBatch`, `classifyLocalDropPath` (strict separator-bounded `workspaceCwd` containment, traversal reject, macOS `TemporaryItems/NSIRD_*` forced copy-upload, UNC/SMB guard, remote-host forced upload), `summarizeComposerContextBudget` (`normal < 80%`, `warning 80–89%`, `danger >= 90%`). |
| **L2 — Web Composer & Hot-Path Latency (`apps/web/src/`)** | `apps/web/src/v1/seam/goat2/composer/largePaste.ts`, `composerEditorPerf.ts` (new — keeps `ComposerPromptEditor.tsx < 950` lines), `LargePasteStrip.tsx`, `ComposerPromptEditor.tsx`, `composerDraftStore.ts`, `useThreadComposerState.ts`, `folderDrop.ts`, `V1ThreadComposer.tsx`, `useComposerAttachmentUploads.ts`, `composerAttachmentDrafts.ts`, `surfaces.composer.types.ts`, `apps/web/src/threads/thread-mode/ThreadColumn.tsx`, `apps/web/src/app/BotChat.tsx`, `apps/web/src/threads/ContextUsageRing.tsx` | 1. **Wire parity without loss or leaks**: Tag pasted-text uploads with `pasteChipId?: string` on `ComposerAttachmentDraftEntry` and `ComposerUploadItem`. `V1ThreadComposer` filters `pasteChipId === undefined` when rendering `ComposerAttachmentStrip` (no double rendering), while `uploads.items`/`pending`/`hasFailed`/`attachments` stay intact for send/slash guards. `buildSubmitPayload(textOverride?, uploadedPasteChipIds?)` omits inline expansion **if and only if** that chip's live `"ready"` upload is in `sentAttachments` for that exact send (`useMainComposerBridge.sendToMain` passes none and side-chat drafts do not auto-upload pastes). Never persist upload IDs in `localStorage`; release linked uploads via `uploads.removeByPasteChipId` **only** on unsent discard paths (`removeLargePaste`, `expandLargePaste`, `stashCurrentDraft`, `restoreStashEntry` swap). On send success, let `uploads.clearSent(sentAttachments.map((a) => a.id))` clear sent pasted-text entries locally without calling `releaseAttachmentUpload` (preventing a `deletePendingUpload` race on host-queued sends).<br>2. **Sync upload dedup & local workspace drop**: Keep `uploads.add()` synchronous (metadata key + pasted-text `contentHash` dedup, zero async `arrayBuffer()` blocking). Pass `workspaceCwd` (`providerCwd`) into `V1ThreadComposer` so local non-media workspace file drops insert zero-copy `@` mention chips while external / `NSIRD_*` / UNC / media / remote drops copy-upload.<br>3. **Hot-path perf & IME safety**: Debounce (`300ms`) high-frequency typing/chip updates in `composerDraftStore.ts`; flush synchronously on discrete writes (`clearComposerDraft`, `setComposerDraft`, `add/remove/expandComposerLargePaste`) and `beforeunload`/`pagehide`/`visibilitychange`, export `flushComposerDraftPersistence()`, cancel timers on test reset. In `composerEditorPerf.ts` + `ComposerPromptEditor.tsx`: single-pass `WeakMap` doc extraction, `lastSerializedRef` short-circuit guarded by `editor`/`richText`/`hasChipExtensions`/`identityChanged`, IME `view.composing` deferral that never defers empty↔non-empty transitions (no placeholder overlap), guards `setContent` while composing (unless `identityChanged`), flushes on `compositionend`, plus `font-kerning: none` plugin for `>256`-char unbreakable runs.<br>4. **UI & Design restraint**: `LargePasteStrip.tsx` shows `.txt` filename/preview, `size · lines · ~tokens`, upload progress/retry (only when `retryable === true`), scrollable preview + Copy, 1-click `"Paste inline"` (using `aria-disabled` + guarded click when `> 25K` so `HintTooltip` works), `×` remove, and monochrome budget pill. `ContextUsageRing.tsx` uses neutral tonal stepping (`--goat2-muted` / `--goat2-ink`) for normal/warning tiers, `--goat2-danger` only for `>= 90%`, `data-context-tier`, and an auto-compact tick mark. Zero native `title=`, zero raw hex, zero new `useMemo`/`useCallback`, zero React Compiler bailouts. |
| **L3 — Mobile Composer Parity (`apps/mobile/src/` + `modules/goat-composer-editor/`)** | `apps/mobile/src/features/threads/ThreadComposer.tsx`, `apps/mobile/src/state/use-thread-composer-state.ts`, `apps/mobile/src/state/use-composer-attachment-actions.ts`, `apps/mobile/src/state/use-composer-drafts.ts`, `apps/mobile/src/state/composerAttachmentDedup.ts`, `apps/mobile/src/native/GoatComposerEditor.ios.tsx`, `apps/mobile/src/native/GoatComposerEditor.native.tsx`, `apps/mobile/src/features/files/AttachmentFileScreen.tsx`, `apps/mobile/modules/goat-composer-editor/ios/{GoatComposerEditorModule.swift,GoatComposerEditorView.swift}`, `apps/mobile/modules/goat-composer-editor/android/src/main/java/expo/modules/goatcomposereditor/{GoatComposerEditorModule.kt,GoatComposerEditorView.kt}` | 1. Consume `@goat2/client` directly for `classifyComposerPaste` (with `wouldExceedInputLimit`), `nextPastedTextFileName`, `COMPOSER_PASTE_COLLAPSE_MIN_BYTES`, `COMPOSER_PASTE_COLLAPSE_MIN_LINES`, `deduplicateAttachmentBatch`, and `unwrapPastedTextInline`.<br>2. Add backward-compatible `textPasteThresholdLines` prop (default `0`) to Swift and Kotlin native composer views so `>= 25`-line pastes under `5 KiB` are intercepted natively too, passing `25` from `GoatComposerEditor.ios.tsx` and `.native.tsx` when `onPasteText` is set.<br>3. Add atomic, idempotent `unwrapComposerDraftPastedText(draftKey, attachmentId, text, maxInputChars)` in `use-composer-drafts.ts` (replaces first `goat-context://` token in place, strips duplicates, falls back to `unwrapPastedTextInline`, rejects `> maxInputChars` without mutating, prunes context, removes attachment + schedules file cleanup). Wire 1-click `"Paste inline"` in `AttachmentFileScreen.tsx` strictly when `draftKey !== null && localAttachment?.type === "file" && localAttachment.source?._tag === "pasted-text" && content !== null && !content.truncated && canUnwrapPastedTextInline(content.text)`. |
| **L4 — i18n, Tests, Ratchets & Evidence** | All 9 locales in `apps/web/src/i18n/translations/{de,en,es,fr,ja,ko,pt-BR,ru,zh}/composer.json`, RED-first unit/component tests across `@goat2/client`, `apps/web`, `apps/mobile`, native Swift/Kotlin paste tests, Web + Mobile iOS Simulator screenshots | Full 9-locale coverage (`pnpm check:i18n` 0 problems), zero ratchet regressions (`pnpm check:ratchets`), `pnpm -r typecheck`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`, Web browser screenshots + `GOAT Dev iPhone` Hermes paired E2E screenshot uploaded via `scripts/pr-evidence-upload.sh`. |

## A-Gate R1 Resolutions Summary

All 4 P0 and 7 P1 findings from Round 1 (`thr_fc649f1cd035a3dd9b83acfb32788d7a`) addressed above:
- P0 #1 (Side chat send-to-main): `uploadedPasteChipIds` derived strictly from live `sentAttachments` in that send; side-chat pastes stay inline-only.
- P0 #2 (Reload / Prompt Stash desync): never persist upload IDs; live-ready-set gate on send; release linked uploads on remove/unwrap/stash/swap/clear.
- P0 #3 (Mobile native 25-line pastes): optional backward-compatible `textPasteThresholdLines` prop added to Swift & Kotlin views + tests.
- P0 #4 (Mobile `AttachmentFileScreen` unwrap): gated to `draftKey` + `source._tag === "pasted-text"` + `!content.truncated` + `<= 25K` + `<= 120K` total, atomic idempotent `unwrapComposerDraftPastedText`.
- P1 #5 (Double strip render): `pasteChipId` tag filters `ComposerAttachmentStrip`; status/retry rendered in `LargePasteStrip`.
- P1 #6 (Ratchets & 1000-line cap): extract `composerEditorPerf.ts`, keep `workspaceFileDrop.ts` untouched, zero compiler bailouts / native tooltips / extra memo hooks.
- P1 #7 (Sync `uploads.add()`): keep synchronous metadata + pasted-text `contentHash` dedup, zero async `arrayBuffer()` blocking.
- P1 #8 (`composerDraftStore` debounce): debounce only typing/chip/context updates; sync flush on discrete writes + lifecycle events; cancel timers on test reset; explicit `flushComposerDraftPersistence()`.
- P1 #9 (IME deferral): never defer empty↔non-empty transitions; guard `setContent` during `view.composing` unless `identityChanged`; flush on `compositionend`; full guard on `lastSerializedRef` short-circuit.
- P1 #10 (`workspaceCwd` in `V1ThreadComposer`): pass `providerCwd` from `ThreadColumn` and `BotChat`; strict path-separator boundary check in `classifyLocalDropPath`.
- P1 #11 (GOAT 1 `wouldExceedInputLimit`): `classifyComposerPaste` overrides `below_threshold`/`single_url`/`inside_code_block` when input exceeds 120K wire limit.

## Review & Visual Verification

- **A-Gate R1 & R2**: All 4 P0 + 7 P1 (R1) and 1 P1 (R2 `clearAfterSend` upload race) resolved before Build.
- **C-Gate R1**: 2 P1 findings (`LargePasteStrip.tsx` hard-coded fallback string in JSX + `DESIGN.md` `FE-TYPO-FLOOR-01` sub-12px classes) + 2 P2 + 3 P3 polish notes fixed.
- **C-Gate R2**: **PASS (0 P0/P1)**.
- **Web Visual Verification (Dark & Light modes)**: Verified live composer collapse of 30-line CJK/English text into `pasted-text.txt` chip (`2 KB · 30 lines · ~574 tok`), expandable preview panel (`>= 12px` neutral monochrome typography, Korean + English rendering, Copy + Paste inline + Remove), monochrome budget pill, and 1-click "Paste inline" restoration.
- **Mobile iOS Simulator Paired E2E (`GOAT Dev iPhone`, Hermes Release build)**: Built PR head natively (`GOAT2Dev.app`, ad-hoc signed, `codesign --verify --deep --strict`), paired to isolated scratch GOAT Dev host via `scripts/mobile-paired-e2e.ts --platform ios --open-thread fix`, drove 100% via GOAT Phone Use (`device.open` + `screen.phone()`): pasted a 30-line (`< 5 KiB`) CJK/English block -> collapsed natively into `pasted-text.txt` (proving Swift `textPasteThresholdLines` + `@goat2/client` parity), opened `AttachmentFileScreen`, verified `File actions -> Paste inline`, unwrapped atomically back into live thread composer, `0` React JS errors (`com.facebook.react.log`).

## Verification

- Full exact-HEAD checks run after this devlog commit:
  - `pnpm --filter @goat2/client test`
  - Affected `apps/web` vitest suites (unit + unit-compiled)
  - Affected `apps/mobile` vitest suites + `bash apps/mobile/modules/goat-composer-editor/tests/run-ios.sh`
  - `pnpm -r typecheck`
  - `pnpm check:ratchets`
  - `pnpm check:i18n`
  - `pnpm check:parity`
  - `python3 scripts/v1-lift.py --check`
  - `node scripts/check-discipline.ts origin/goat2 HEAD`
- NOT RUN: Android Gradle `ComposerPasteTest.kt` (no Android emulator/Gradle run in this local iOS-focused lane; Kotlin parity audited in C-Gate and mirrors Swift `countNormalizedLines` + `textPasteThresholdLines`).
