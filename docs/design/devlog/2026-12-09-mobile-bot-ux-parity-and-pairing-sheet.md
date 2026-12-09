# Mobile Bot UX Parity (#4820) and iOS Pairing Half-Sheet Fix (#4812 P2)

## Goal
Bring `apps/mobile/` Bot Activity surfaces to parity with `#4820` and fix the `#4812` P2 iOS half-sheet pairing visibility issue:
1. `MobileBotWorkRow.tsx`: single-line title truncation (`numberOfLines={1}`), `flex-nowrap` subline with compact single-line PR chips (1 PR + `+N` overflow inline on row 2, zero 3rd-row wrapping), keeping full VoiceOver spoken labels.
2. `MobileBotTaskList.tsx` (+ `MobileBotWork.tsx` `leavePeek`): align finished-task collapse cutoff (`MOBILE_COLLAPSED_FINISHED = 2`) and compact row density with `#4820` (`BOT_TASKS_DONE_LIMIT = 2`) without mutating v1-lifted `packages/v1/`.
3. `MobileBotPeek.tsx` (+ pure `mobileBotPeekPresentation.ts`): anchor the activity `ScrollView` to the bottom on open and on new activity while respecting manual scroll-up (<= 24px re-pin threshold), and group tool steps into default-collapsed folds with humanized step labels (stripping `/bin/zsh -lc`, `cd ... &&`, `goat-direct.goat_call`, `mcp__*`, snake_case built-ins).
4. `ConnectionsNewRouteScreen.tsx`: render `<PairingViewCard>` (6-digit SAS code / dialling / error status) ABOVE `<PairingScanCard>` + instructions whenever Pen pairing is active/present (including `goat2://pair?pen=...` deep links in a half-height sheet), scrolling to top when pairing starts from below.

## 4-Layer Vertical Wiring Table (Class C2)

| Layer | Surface / File | Change | Verification |
|---|---|---|---|
| Logic | `apps/mobile/src/features/goat-bot/mobileBotPeekPresentation.ts` | Pure step humanization & contiguous tool-batch grouping from `OrchestrationV2ProjectedTurnItem` using `@goat/client-runtime/work-log/command-label` and `@goat/shared/goatMcpToolPresentation` | Red-first unit tests in `mobileBotPeekPresentation.test.ts` |
| Logic | `apps/mobile/src/features/goat-bot/MobileBotTaskList.tsx` | Export `MOBILE_COLLAPSED_FINISHED = 2` and `isMobileWorkRowCollapsed(...)` for `leavePeek` parity | `MobileBotTaskList.test.tsx`, `MobileBotWork.details.test.tsx`, `MobileBotWork.home.test.tsx`, `goatBotHomeThreadHiding.test.tsx` |
| Client UI | `apps/mobile/src/features/goat-bot/MobileBotWorkRow.tsx` | `numberOfLines={1}` title, inline host chip on row 1, `flex-nowrap` row 2 with inline compact 1-PR + `+N` chip, zero 3rd row | `MobileBotTaskList.test.tsx` (red-first prop/layout assertions) |
| Client UI | `apps/mobile/src/features/goat-bot/MobileBotPeek.tsx`, `MobileBotWork.tsx` | Pin header above bottom-anchored `ScrollView` (respecting manual scroll-up), default-collapsed humanized `MobileBotPeekWorkFold` + live step row; wire `isMobileWorkRowCollapsed` in `leavePeek` | Red-first `MobileBotPeek.test.tsx` + `MobileBotWork.home.test.tsx` |
| Client UI | `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx` | Hoist `<PairingViewCard>` above `<PairingScanCard>` + notes when `penPairingView !== null || penPairingError !== null`; scroll to top on `startPenPairing` | Red-first DOM-order test in `ConnectionsNewRouteScreen.test.tsx` |
| App / Runtime | `apps/mobile/` Release Hermes iOS Simulator (`GOAT Dev iPhone`) | Boot Release Hermes build, open `goat2://pair?pen=...` half-sheet before/after, verify 0 JS errors, upload evidence via `scripts/pr-evidence-upload.sh` | `hermesRuntimeSafety.test.ts`, `colorClassCoverage.test.ts`, `pnpm run test`, `tsc --noEmit`, `pnpm check:ratchets`, `v1-lift.py --check`, `check-discipline`, simulator boot gate |

## Baseline
- `origin/goat2` at `d04009cf6be` (includes `#4820` `bb963b1a82e` and `#4821` `708558a655a`).
- `scripts/disk-preflight.sh`: PASS (`1042 GB free`, `kache 2.4.0`).
- Zero overlap with `SettingsServerControls`, `goat-terminal`, or `SettingsEnvironmentDetail`.

## Audit & Review Notes
- **A-Gate Audit (local read-only `research` subagent — `goat_call` `task.create` MCP permission denied by approval gate)**: Verdict **REVISE** -> folded 1 P0 + 4 P1 + P2 notes before Build:
  - **P0 (`MobileBotPeek.tsx` bottom-anchoring):** Gate `scrollToEnd({ animated: false })` in `onContentSizeChange`/`onLayout` behind an explicit `pendingAnchorRef` armed ONLY on mount/`threadKey` change and when `activitySignature` changes while `pinnedToBottomRef.current === true` (never on fold `open` toggles); clear `pendingAnchorRef` in `onScrollBeginDrag`; set `scrollEventThrottle={16}`; guard short content (`contentSize.height <= layoutMeasurement.height || distanceFromBottom <= 24`).
  - **P1 (`goat_run` / `code.run`):** Mobile resolves `@goat/shared/goatMcpToolPresentation` directly to `packages/v1/shared/...` which lacks Universal Code Mode; handle `goat_run`/`goat_code_run`/`code.run` explicitly in `mobileBotPeekPresentation.ts`.
  - **P1 (`OrchestrationV2TurnItem` & GOAT 1 parity):** Support `file_search`, `command_execution.commandActions`, all `RuntimeItemStatus` values, exclude `REPORT_TOOLS` (`goat_thread_report_result`, `channel_task_report`) and `user_message`, handle minimal mock items defensively, preserve `"No messages yet."` when zero messages and zero tool steps.
  - **P1 (`MobileBotWorkRow.tsx`):** Render counted-only PRs (`chips.length === 0 && more > 0`), keep VoiceOver `mobileBotTaskLabel()` at `VISIBLE_PULL_REQUESTS = 2` while visual row 2 renders 1 PR + `+N` inline (`min-w-0`, `flex-nowrap`, `overflow-hidden`, `max-w-[124px] shrink-0` host chip on row 1).
  - **P1 (`MOBILE_COLLAPSED_FINISHED = 2` & `ConnectionsNewRouteScreen.tsx`):** Wire `isMobileWorkRowCollapsed` in `MobileBotWork.tsx` `leavePeek`, update `goatBotHomeThreadHiding.test.tsx`, and call `Keyboard.dismiss()` + `scrollViewRef.current?.scrollTo?.({ y: 0, animated: true })` across `startPenPairing`, `handlePenLinkSubmit` invalid-link error, and malformed `params.pen` deep link.
  - **P2:** Plain-arithmetic durations (Hermes-safe), update doc comment in `MobileBotTaskList.tsx:376`, keep `ConnectionsNewRouteScreen.tsx` and `MobileBotWork.tsx` under 1000 lines.
- **C-Gate Review (local read-only `research` subagent — `goat_call` `task.create` MCP permission denied by approval gate)**: Round 1 **REVISE** -> folded 3 P1s + 5 P2s + 1 P3 -> Round 2 **PASS** (0 P0, 0 P1):
  - **P1-1 (`MobileBotPeek.tsx`):** Removed stale-height synchronous `flushAnchorIfReady()` from `useEffect` (arming `pendingAnchorRef` only so `onContentSizeChange`/`onLayout` scrolls against freshly measured height), wired `onToggle` on `MobileBotPeekWorkFold` to clear `pendingAnchorRef`, and added async-load (`hasData: false -> true`) and same-height fold-toggle tests.
  - **P1-2 (`mobileBotPeekPresentation.ts`):** Preferred server-classified `commandActions` ahead of raw `presentCommand` when `!failed` (GOAT 1 parity for piped read/search/list commands).
  - **P1-3 (`mobileBotPeekPresentation.ts`):** Resolved `resolveGoatMcpShippedToolId(resolveGoatMcpItemCall(...).toolName)` plus `goat_call` `path`/`name` normalization to exclude all report-tool variants (`goat_thread_report_result`, `channel_task_report`, `goat_channel_task_report`, wrapped `goat_call`).
  - **P2s folded:** Skip empty/whitespace `assistant_message` text, support `input.name` in `resolveCodeModeCall`, bound PR chip with `max-w-[140px]` and `shrink` in `MobileBotWorkRow.tsx`, call `revealPairingCardAtTop()` on held-link re-submit in `ConnectionsNewRouteScreen.tsx`, and guard `limit <= 0`.

## Verification Proofs
- Red-first proof (before implementation): all 5 targeted suites (`mobileBotPeekPresentation.test.ts`, `MobileBotPeek.test.tsx`, `MobileBotTaskList.test.tsx`, `MobileBotWork.details.test.tsx`, `ConnectionsNewRouteScreen.test.tsx`) failed on baseline `d04009cf6be` for the expected missing behaviors, then passed after implementation.
- Full `apps/mobile` test suite (`pnpm --filter @goat/mobile run test`): PASS (`845/845` files, `8,102` passed, `1` skipped, including `hermesRuntimeSafety.test.ts` 4/4, `colorClassCoverage.test.ts` 7/7, and `reactCompilerCoverage.test.ts` 1700/1700).
- Typecheck (`pnpm --filter @goat/mobile run typecheck`): PASS (`0` errors).
- Ratchets (`pnpm check:ratchets`): PASS (`0` failures across 8,380 scanned files; `file-lines-over-1000` 4/4, `casts-to-any` 0/0, `non-null-assertions` 224/224).
- Lift integrity (`python3 scripts/v1-lift.py --check`): PASS (`1571 lifted, 228 bridges, 68 externals, 0 problems`).
- Discipline (`node scripts/check-discipline.ts d04009cf6be HEAD`): PASS (`0 finding(s)`).
- Release Hermes iOS Simulator gate (`node scripts/mobile-testflight.ts --simulator --variant production --build-number 29947051` on `GOAT Dev iPhone`): PASS (`BUILD SUCCEEDED`, ad hoc signature + `keychain-access-groups` verified, booted past splash into live UI with 0 JS errors, `goat2://pair?pen=...` deep link verified `<PairingViewCard>` above `<PairingScanCard>` in the half-height sheet). Simulator shut down and build artifacts removed.
- `NOT RUN:`
  - External Grok 4.7 `xhigh` review via `goat_call` (`task.create` MCP permission was denied by the approval gate in this session; independent A-Gate and C-Gate Round 1/2 reviews were run via local read-only `research` subagents).
  - Pre-change Release Hermes Xcode rebuild for a before-screenshot (after-change Release Hermes live UI + half-height pairing sheet screenshots captured on `GOAT Dev iPhone` and uploaded via `scripts/pr-evidence-upload.sh`).
