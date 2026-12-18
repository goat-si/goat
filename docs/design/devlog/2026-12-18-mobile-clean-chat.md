# 2026-12-18 — Mobile Clean Chat & Normal Thread Internal/Watchdog/NO_REPLY Hardening

- **Base:** `origin/goat2` (`d23ee581b5c`)
- **Scope:** `apps/mobile/` + `packages/client-runtime/src/goat2/threadProjection.ts` (provider-echo attribution parity on normal threads). Zero edits to `apps/web/` or Wave 5F/5G files.

## Root Causes

1. **Bot Chat right-aligned user bubbles for watchdog/internal inputs (`IMG_3449.png`):**
   - Host watchdog notices (`crates/goat2-host-bot/src/bot/watchdog.rs`) enqueue `InputSource::System` (`createdBy: "system"`, `creationSource: "web"`, `senderThreadId: undefined`) with `[GOAT watchdog: ...]`, `[GOAT work queue]`, `[GOAT work ledger: ...]`.
   - `@goat2/client/bot-input-notice` did not match `createdBy: "system"` non-decision inputs or watchdog/runtime-note prefixes, so `buildGoatBotTimeline` projected them as `kind: "user"` rows with `Read · <time>` receipts, leaked them into `useMobileBotPreview` and `useMobileGoatBotFace` reading state, and rendered cross-thread updates as inline `"Update from another thread"` noise rows.
2. **Normal threads rendering internal/cross-thread/watchdog turns as right-aligned user bubbles:**
   - `renderMessageEntry.tsx` rendered `presentation.attribution === "agent"` / `"t3code"` and unhandled `createdBy === "system"` / `<remote_reports>` turns inside `items-end` right-aligned bubbles with `userBubbleColor`.
   - `packages/client-runtime/src/goat2/threadProjection.ts` only restored `createdBy: "agent"` / `senderThreadId` across provider echoes when `isBotThread === true`, dropping agent attribution on normal threads and overwriting human `creationSource` with `"provider"`.
3. **Leaked `NO_REPLY` + `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` assistant bubbles:**
   - Assistant bubbles starting with `NO_REPLY` / `[SILENT]` followed by echoed `user\n<USER_REQUEST>...\n<ADDITIONAL_METADATA>...` (or raw leaked protocol blocks) were not suppressed or sanitized in mobile Bot Chat or Normal Threads (RN or native streaming `overlayLiveTexts`).
4. **Wide bot chat bubble Copy accessibility:**
   - Wide live-visual bot bubbles suppressed long-press wrapping (`plainWords` returned `undefined` so embedded WebViews kept touch gestures), leaving no Copy affordance.

## Changes

- `apps/mobile/src/lib/mobileInternalTurnNotice.ts` (+ `mobileInternalTurnNotice.test.ts`):
  - Single mobile classifier (`classifyMobileInternalTurn`, `isHiddenInMobileBotChat`, `filterMobileBotTurnItems`, `isNonUserInternalThreadMessage`, `stripMobileInternalEnvelope`) handling `<remote_reports>`, `[GOAT watchdog: ...]`, `[GOAT work queue]`, `[GOAT work ledger: ...]`, `[GOAT runtime note: ...]`, space-joined double host sender notes (`started.rs`), `createdBy: "system"` / `"agent"` / `senderThreadId` / `creationSource: "mcp"`, while preserving human-typed/pasted text and runtime-note-prefixed decision deliveries.
  - Linear line-state-machine sanitizer & suppressor (`sanitizeMobileAssistantText`, `isSuppressedMobileAssistantMessage`) handling `NO_REPLY` / `[SILENT]` + leaked `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` (including fenced code blocks containing `</USER_REQUEST>` inside an open protocol block), settled backtick/fenced `NO_REPLY` parity, while preserving streaming parity (66/66 Rust vectors, zero code-fence/backtick stream stalls), external fenced code blocks, and inline prose mentions.
- `apps/mobile/src/features/goat-bot/useMobileGoatBotSession.ts`, `useMobileBotPreview.ts`, `useMobileGoatBotFace.ts`, `useGoatBotReplyText.ts`:
  - Filtered hidden internal user turns and suppressed/sanitized assistant turns across Bot Chat timeline, Home tile previews, Bot Face `replyingSince`, and live streaming text.
- `apps/mobile/src/features/threads/thread-feed/InternalSystemMessageRow.tsx`, `renderMessageEntry.tsx`, `useThreadFeedPresentation.ts`, `LiveAssistantMarkdownContent.tsx`, `threadFeedNativeRowMapper.ts`:
  - Rendered cross-thread, watchdog, runtime-note, and other internal/system turns in normal threads as compact, left-aligned neutral recessed cards (`bg-card`, `border-subtle`, `rounded-[18px]`, zero `items-end`, zero `userBubbleColor`, zero side accent stripes, `>=12px` text, unified `>=44pt`/`>=48dp` disclosure target, expanded attachments + Open thread + Copy).
  - Blocked internal user turns from native `kind: "user"` mapping, kept streaming assistant rows mounted so live subscriptions never drop on `NO_REPLY` prefix tokens (`응`, `No`, `**`, `(`), and sanitized live native text in `nativeMessage` and `overlayLiveTexts`.
- `apps/mobile/src/features/goat-bot/GoatBotMessageActions.tsx`, `GoatBotReplyCards.tsx`:
  - Added neutral `>=44pt`/`>=48dp` `GoatBotMessageCopyButton` (`testID="goat-bot-wide-copy-button"`) on wide live-visual bot cards.
- `packages/client-runtime/src/goat2/threadProjection.ts` (+ `threadProjection.hostNotices.test.ts`):
  - Restored `createdBy: "agent"` / `senderThreadId` / `creationSource` across provider echoes on all threads (not only bot threads) and preserved `createdBy: "user"` + `creationSource` on human echoes.

## Verification

- **Red -> Green proofs:**
  - `renderMessageEntry.internal.test.tsx`: 4/5 failed before fix -> 9/9 passing after fix.
  - `MobileBotCleanChat.test.tsx`: verbatim `NO_REPLY\nuser\n<USER_REQUEST>...` leak failed before fix -> 3/3 passing after fix.
- **Automated gates:**
  - `pnpm --filter @goat2/client-runtime exec vp test run src/goat2/threadProjection.hostNotices.test.ts src/goat2/threadProjection.test.ts src/goatBot/rowsCrossThread.test.ts` — 3/3 files, 49/49 tests passed.
  - `pnpm --filter @goat2/client-runtime typecheck` — 0 errors.
  - `pnpm --filter @goat/mobile typecheck` — 0 errors.
  - `pnpm --filter @goat/mobile exec vp test run ...` (14 files incl. `colorClassCoverage.test.ts`, `mobileNativeBoundaryContracts.test.ts`, `nativeHeaderTopInset.test.ts`, `mobileInternalTurnNotice.test.ts`, `MobileBotCleanChat.test.tsx`, `GoatBotMessageActions.test.tsx`, `renderMessageEntry.internal.test.tsx`, `ThreadFeedNativeAdapter.test.tsx`) — passed.
  - `pnpm check:ratchets` — 0 violations across 12,766 source files.
  - `node scripts/check-discipline.ts origin/goat2 HEAD` — 0 findings.
- **C-Gate Review (Astra 6.3, `reasoningEffort: "high"`):** 6 rounds (reused `continueFrom`) -> **PASS** (0 P0, 0 P1), including Round 6 streaming every-prefix audit (287/287 prefixes suppressed, 4/4 settled leaks hidden, 66/66 Rust streaming vectors matched, 9/9 normal reply transitions preserved).
- **Tier 4 Release Hermes iOS Simulator (`GOAT Dev iPhone`):**
  - Built dev-channel `GoatPen.xcframework` + `GoatClientCoreFFI.xcframework` (`goat-pen-rs`) + Release Hermes `GOAT2Dev.app` (`xcodebuild -configuration Release -sdk iphonesimulator`, `** BUILD SUCCEEDED **`).
  - Paired `GOAT Dev iPhone` via `scripts/mobile-paired-e2e.ts` to an isolated, seeded scratch GOAT Dev host (Replay dev provider) over a real Pen invite link.
  - Verified splash-to-live-UI boot, populated GOAT Bot Chat (untouched resting `y = 0`), populated Normal Thread with live visual (`Pairing report visual`, untouched resting `y = 0`), and Bots Home tile preview via GOAT Phone Use (`screen.phone()`) with **`JS_ERROR_EVENTS=0`**.
- **BOT-VERIFIER-ASTRA Follow-up (merged `origin/goat2` incl. `#6341`):**
  - Registered all 8 new `InternalSystemMessageRow` i18n keys (`Hide details`, `Show details`, `Watchdog notice`, `Runtime note`, `Thread report`, `Decision update`, `System update`, `Sent by {title}`) across all 9 mobile locale catalogs (`en`, `es`, `zh`, `pt-BR`, `fr`, `de`, `ja`, `ko`, `ru`) and passed `gt: SafeGTFn` directly to `titleForKind` so `catalogs.test.ts` guards every key (`11/11` pass + `pnpm check:i18n` 0 problems).
  - Hardened streaming suppression for completed wrapped markers (`` `NO_REPLY` ``, ```` ```\nNO_REPLY\n``` ````, ```` ```text\nNO_REPLY\n``` ````) followed by `\n<remote_reports>` / `\nuser\n<USER_REQUEST>` tails across every streaming prefix, while guarding non-plaintext code/live-visual fence starts (```` ```ts ````, ```` ```live-html ````) so normal code streaming is never stalled after `#6341`.
  - Preserved normal prose starting with `<USER_REQUEST>` (e.g. `'<USER_REQUEST> is the tag used for input.\nHere is the explanation.'` and `'<USER_REQUEST> opens a block and </USER_REQUEST> closes it.'`) via structural protocol-opener checks.
- `NOT RUN:` Android emulator run (iOS Simulator is the primary local verification target on this macOS host).
