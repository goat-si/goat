# Origin report length diagnostics & timeline retry-error spam

Base `goat2` @ `926720eed4` (2026-12-26). Work Class: C3 (MCP precheck diagnostics + MCP catalog + Web timeline row derivation and `×N` badge; native mobile audited).

## Goal

1. Include the actual UTF-16 length `(got N)` in `precheck_origin_report` validation errors and advertise the 1–4000 UTF-16 character limit directly in the `origin.report` MCP catalog entry (`description`, `inputSchema.properties.summary`, and `guide`).
2. Eliminate live timeline spam of consecutive red `Failed to report to the origin` rows by:
   - keeping failed tool retries folded inside their work group (and turn fold) once the same tool succeeds later in the same turn;
   - coalescing consecutive identical unresolved failed rows into a single row with a `×N` count badge while preserving visibility of single and genuinely unresolved failures.

## Baseline & Audit Evidence

- **Observed live bug (reported by owner during Audit #3):** Timeline rendered 11 consecutive red rows of `Failed to report to the origin` while an agent retried `origin.report` without knowing how many characters over the 4000 limit its summary was.
- **Backend precheck (observed in code):** `crates/goat2-host-ports/src/mcp/remote_dispatch.rs:616-628` returned `"summary must be 1 to 4000 characters"` without `(got N)`.
- **MCP catalog (observed in code):** `origin.report` lives in `crates/goat2-host-mcp-catalog/src/catalog/remote_dispatch.json:475-528` (disjoint from `registry.json`, which holds `request.ask` and `handoff.withdraw`). Its `description` and `inputSchema.properties.summary` omitted `minLength`, `maxLength`, and the 4000 UTF-16 limit.
- **Web timeline (observed in code):** `apps/web/src/timeline/messages-timeline/deriveRows.ts:461-505` broke every `tone === "error"` or failed `itemType === "error"` entry out of work groups as individual rows with no dedupe and no superseded-retry folding; `turnFolds.ts:516` left trailing failed tool calls unfolded after a final assistant reply even after a later retry succeeded.
- **Native mobile parity check (observed in code):**
  - iOS (`apps/mobile-ios/Sources/Features/Threads/Detail/ThreadFeedPresenter.swift:371-435`, `GoatCoreThreadFeedModels.swift:289-295`, `ThreadWorkLogGrouping.swift:320-335`): only `isSevereProviderError` (`kind == .error && lifecycle == .failed`) and `isProminentItem` break out of work groups; failed `dynamic_tool` calls (`origin.report`) already stay folded inside work groups.
  - Android (`apps/mobile-android/app/src/main/java/si/goat/mobile/features/threads/detail/ThreadFeedPresenter.kt:177-190`, `ThreadFeedModels.kt:84-85`, `ThreadRunFolds.kt:125-136`): same — failed `dynamic_tool` calls already stay folded inside `WorkGroup`.
  - Decision: no native mobile production edits needed.

## Decisions & Independent Audits

- **Phase A Pre-Build Plan Audit** (independent `antigravity` / `gemini-4-neon`, `thought_level: high`): returned 0 P0 / 5 P1 / 3 P2; all 5 P1 and 3 P2 findings were incorporated before build:
  - P1-1: Scan unfiltered `input.timelineEntries` in `deriveSupersededFailedToolEntryIds` so `toolCallVisibility: "hideSuccessful"` does not erase later successes before superseded detection.
  - P1-2: Pass `supersededFailedToolEntryIds` in `turnFoldLookup.ts` as well as `deriveRows.ts` so Thread Find and citations agree with turn folds.
  - P1-3: Never collapse unlisted `goat_call` paths to `goat:goat_call`; key by normalized `goatCallTarget(input).path` (`goat_call:<path>`), returning `null` when absent.
  - P1-4: Include normalized `failure.message`, `failure.resetAt`, and `failure.log` in `failedRowCoalesceKey` for `itemType === "error"` so distinct provider errors never merge.
  - P1-5: Align `activeTailWorkBlock` in `timelineStreamingRows.ts` with `deriveRows.ts` on superseded `tone === "error"` entries.
  - P2-6/7/8: Coalesce before `markMemoryAndWorkLogRows` and `attachRunEndTurnDiffSummaries`; include `hasRepeatCount` in `labelClassName`, avoid colon before `×N` in `accessiblePreview`, key coalesced standalone row by `anchorKey`, include search queries in search identity keys, and exclude non-tool item types.
- **Phase C Code Review** (independent `antigravity` / `gemini-4-neon`, `thought_level: high`): returned **0 P0 / 0 P1 — APPROVED** with 2 non-blocking P2 suggestions, both fixed forward:
  - P2-1: Guard `hasFailure` and `latestToolFailed` in `deriveRows.ts` against superseded failed tool entries under `toolCallVisibility: "hideSuccessful"`.
  - P2-2: Reuse existing `timelineEntryById` map in `coalesceConsecutiveFailedWorkRows` instead of allocating a second map.
- **Ratchet hygiene:** Placed `origin_report_tests.rs` in `crates/goat2-host-ports/src/mcp/remote_dispatch/` so `remote_dispatch.rs` stays at 990 lines (< 1000-line Rust ratchet); avoided non-null assertions (`!`) and orphan exports in `retryCoalescing.ts`.

## Verification Proofs

- **Red-first proofs (observed failing on baseline `926720eed4` before implementation):**
  - `cargo test -j 2 -p goat2-host-ports --lib origin_report_precheck_reports_actual_utf16_length` → FAILED (`"summary must be 1 to 4000 characters"` != `"... (got 0)"`).
  - `cargo test -p goat2-host-mcp-catalog origin_report_catalog_advertises_4000_utf16_summary_limit` → FAILED (`origin.report` description lacked 4000 UTF-16 limit).
  - `pnpm --filter @goat2/web exec vitest run --project unit src/timeline/messages-timeline/deriveRows.retryCoalescing.test.tsx` → FAILED (5 failed: 4 work rows instead of 0, 11 work rows instead of 1, 3 provider error rows instead of 1).
- **Green proofs (observed passing on exact implementation):**
  - `cargo test -j 2 -p goat2-host-mcp-catalog` → PASS (38 unit + 4 `output_schema_conformance` + 2 `strict_schema_catalog` = 44 passed, 0 failed).
  - `cargo test -j 2 -p goat2-host-ports --lib` → PASS (726 passed, 0 failed; re-verified `origin_report_precheck_reports_actual_utf16_length` after extracting `origin_report_tests.rs`).
  - `cargo fmt --all -- --check` → PASS (exit 0).
  - `cargo clippy -j 1 -p goat2-host-ports -p goat2-host-mcp-catalog --all-targets -- -D warnings` → PASS (0 warnings, 0 errors).
  - `pnpm --filter @goat2/web typecheck` → PASS (0 errors).
  - `pnpm --filter @goat2/client typecheck`, `pnpm --filter @goat2/contracts typecheck`, `pnpm --filter @goat2/shared typecheck`, `pnpm --filter @goat2/features typecheck`, `pnpm --filter @goat2/desktop typecheck` → PASS.
  - `pnpm --filter @goat2/web exec vitest run --project unit src/timeline/messages-timeline/ src/timeline/rowsFilter.test.ts src/timeline/timelineWorkEntryRowAdaptation.test.ts src/timeline/workLogPhase09_10.test.tsx src/timeline/projectThread.test.ts src/timeline/toolCallDisplay.test.ts src/timeline/childSubagentRows.test.ts src/components/chat/timelineStreamingRows.test.ts` → PASS (9 files, 153+ tests passed; final `deriveRows.retryCoalescing.test.tsx` 8/8 passed after P2 polish).
  - `node scripts/mcp-catalog-codegen.ts --check`, `pnpm check:i18n`, `pnpm check:frontend`, `pnpm check:regex-linear`, `pnpm check:parity`, `node scripts/audit-unwired-seams.ts`, `python3 scripts/check-layers.py --manifests`, `node apps/web/scripts/check-web-flat.mjs`, `measureRecessedPrecisionRatchet` (0 findings) → PASS.
- `NOT RUN:` Playwright browser tests (`apps/web` `--project browser`: no Playwright browser binaries installed on this container; React component DOM rendering of `×N` badge and `aria-label` is verified in jsdom unit tests); full workspace `cargo test --workspace` (scoped to touched crates `goat2-host-ports` and `goat2-host-mcp-catalog` per worktree/RAM budget).
