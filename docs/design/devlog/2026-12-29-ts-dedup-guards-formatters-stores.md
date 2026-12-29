# TS Deduplication: Record Guards, Luminance/UTF-8/Byte Formatters & Scoped Stores

## Goal
Deduplicate pure TypeScript guards, math/string/byte formatters, and `useSyncExternalStore` scope boilerplate across `@goat2/client` and `apps/web` with zero visual UI changes, zero wire/contract changes, and zero Rust/Cargo builds.

## Baseline & Audit Evidence
- Baseline commit: `fe74019ce3b39a95588a15278011a2475d2458b3` (`origin/goat2`, 2026-12-29).
- Work class: **C3** (shared TypeScript helpers across `@goat2/client` and `apps/web`).
- `RESEARCH-GATE-01`: Skipped as a revertible internal TypeScript deduplication with no outside facts and a known target pattern specified in the lane brief; all 26 target files and repo layer/ratchet/i18n/test constraints were audited directly prior to editing.
- Pre-build A-Gate audit findings (observed/inferred from reading code):
  1. `scripts/frontend-layers.json` classifies `apps/web/src/lib/` as `L2-kit` (`may_import`: `L0`, `L1`, `L1-lifted`, `L2-leaf`). Thus `apps/web/src/lib/records.ts` can import `isRecord` from `@goat2/client` (`L1`), while `apps/web/src/lib/scopedStore.ts` must not import `L4` modules (such as `../host/desktopHostEndpoint.ts`) and instead accepts an `onSubscribe` lifecycle hook.
  2. `apps/web/src/fleet/fleetDecommissionClient.ts:61` named its domain validator `isRecord(value): value is MachineDecommissionRecord`; renamed to `isDecommissionRecord` backed by canonical `isRecord`, and simplified `errorOf` via `asRecord`/`asNonEmptyString`.
  3. `packages/goat2-client/src/muxLayoutCodec.ts:58` uses an untrimmed type-predicate `nonEmptyString(value): value is string` with `.filter(...)`; renamed to `isNonEmptyString` to preserve exact predicate semantics while deduplicating `isRecord`.
  4. `apps/web/src/appearanceThemeImport.ts` operates on `0..1` sRGB tuples (`RgbTuple`), while `terminalColorBlend.ts`, `vscodeThemeImport.ts`, and `themePalette.ts` operate on `0..255` sRGB channels. Exporting `relativeLuminanceUnit` (0..1) and `relativeLuminance` (0..255) from zero-runtime-import `apps/web/src/terminal/ghostty/terminalColorBlend.ts` covers all four modules without dragging `culori` (`themePalette.ts`) into boot/terminal chunks.
  5. `apps/web/src/lib/formatBytes.ts`, `apps/web/src/lib/attachmentUpload.ts`, `apps/web/src/slot-features/bot-inspector/libraryItems.ts`, and `apps/web/src/desktop/snapShot.ts` each have distinct user-facing rounding/unit/locale contracts (including GOAT 1 verbatim `formatAttachmentSize` and translated French/Russian snapshot unit labels `Ko`/`Mo`/`КБ`/`МБ`). Parameterizing `formatBytes(value, options?)` with `locale`, `maxUnit`, `scaledDigits`, and `formatUnit` shares the single unit-scaling/locale loop while preserving exact user-visible strings across all 4 callers.

## Decisions
1. **Canonical record guards**: Added `packages/goat2-client/src/shared/records.ts` (`isRecord`, `asRecord`, `nonEmptyString`), re-exported `isRecord` through `packages/goat2-client/src/memoryParsers.ts` (preserving the existing `@goat2/client` barrel export without touching out-of-scope package/index barrels), wired `asRecord` into `memoryParsers.ts`, `fleetUpdateRpc.ts`, `openCodexSyncRpc.ts`, and `secretRequestExtras.ts`, and backed `apps/web/src/lib/records.ts` on `@goat2/client`'s `isRecord`. Wire string fields in `composerCatalogRpc.ts` now trim leading/trailing whitespace via canonical `nonEmptyString` (intended normalization).
2. **Luminance / UTF-8 / Byte formatters**:
   - Deduplicated `relativeLuminance` and `contrastRatio` across `appearanceThemeImport.ts`, `vscodeThemeImport.ts`, `themePalette.ts`, and `terminalColorBlend.ts` (plus reusing `contrastRatio` from `lib/cssColorParse.ts` in `appearanceThemeImport.ts`).
   - Replaced duplicate `utf8ByteLength` implementations in `packages/goat2-client/src/snapshotCache.ts` and `packages/goat2-client/src/shared/htmlRenderLinkGuard.ts` with `packages/goat2-client/src/utf8.ts` (with `stopAbove` early-exit in `htmlRenderLinkGuard.ts`).
   - Consolidated byte formatters in `apps/web/src/slot-features/bot-inspector/libraryItems.ts`, `apps/web/src/desktop/snapShot.ts`, and `apps/web/src/lib/attachmentUpload.ts` onto `apps/web/src/lib/formatBytes.ts` with zero visual/i18n changes.
3. **Shared scoped store**: Extracted `apps/web/src/lib/scopedStore.ts` (`createScopedStore`: `entries`, `getOrCreateEntry`, `emit`, `getStableSubscribe`, `getStableSnapshot`, `noopSubscribe`, `noopSnapshot`) with React `<StrictMode>` subscribe-ref re-pinning and 64-key inactive cache pruning, collapsing the 3 verbatim copies in `asideDiagnosticsStore.ts`, `chromeBridgeStore.ts`, and `connectorsStore.ts`.
4. **Cross-model review (Opus 5.6 R1 on `ce826661f3`)**: Reported **0 P0/P1 findings** and 4 P2s + 2 P3s. Fixed P2 #1 (`attachmentUpload.ts` GOAT 1 rounding/unit parity), P2 #2 (`snapShot.ts` translated unit parity), P2 #3 (`libraryItems.ts` `>= 10 MB` decimal parity), and P3 #1 (`docViewerSandbox.ts` JSDoc placement), with new unit/i18n boundary tests in `formatBytes.test.ts` and `snapShot.test.ts`. Deferred P2 #4 (`apps/web/src/lib/cssColorParse.ts`) as strictly outside this lane's write scope.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ts-dedup-guards-formatters-stores` | TS dedup lane | `@goat2/client` + `apps/web` non-visual TS dedup | `ce826661f3` (R1) -> head commit below (2026-12-29) |

## Verification Proofs
- `pnpm --filter @goat2/client typecheck` -> PASS (0 errors)
- `pnpm --filter @goat2/client test` -> PASS (372 test files, incl. new `src/shared/records.test.ts`)
- Targeted `@goat2/web` Vitest suites covering every touched module (28 test files total across runs, incl. fresh post-P2-fix pass on `lib/formatBytes.test.ts`, `lib/scopedStore.test.ts`, `bot-home/botHomeRules.test.ts`, `slot-features/bot-inspector/BotLibrary.test.tsx`, `desktop/snapShot.test.ts`, `components/chat/MessageFileCard.test.tsx`, `components/files/AttachmentFilePreview.i18n.test.tsx`, `composer/{audio,video}Attachment.test.tsx`, plus pre-polish pass on unchanged theme/store/MCP/secret/PR/fleet suites) -> PASS
- `pnpm check:i18n` -> PASS (9 languages, 17111 keys, 0 problems)
- `pnpm check:frontend` -> PASS (4783 files, 0 layer violations)
- `pnpm check:ratchets` -> PASS (0 failures; 0 unwired seams; 5 ratchets improved below ceiling)
- `python3 scripts/check-layers.py --manifests` -> PASS (80 crates, 0 violations)
- `node apps/web/scripts/check-web-flat.mjs` -> PASS
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`discipline: 0 finding(s)`)
- Replacement check (`git grep` for deleted local `isRecord` / `relativeLuminance` / `themeRelativeLuminance` / `utf8ByteLength` / `formatByteSize` across all touched files in write scope) -> 0 remaining duplicates in scope.
- NOT RUN: Cargo/Rust checks (prohibited on this lane host; zero `.rs` files changed); full `apps/web` `tsc` (7 GB heap exceeds host RAM; covered by Stage 1 Fast CI); Playwright browser screenshots (zero visual UI changes).

## Open Gaps
- P2 follow-up (out of write scope): move `relativeLuminanceUnit` into `apps/web/src/lib/cssColorParse.ts` and reuse it from `terminalColorBlend.ts` and `appearanceThemeImport.ts` once `cssColorParse.ts` is in scope.
- P2 follow-up (out of write scope): reuse the shared snapshot size formatter from `apps/web/src/settings/SnapShotSettingsPage.tsx:149-156` once that file is in scope.
- Stage 1 Batch/Train policy: push branch and open PR against `goat2` (do not merge; awaits coordinator `ci:train`).
