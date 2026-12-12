# P12-12: ThreadFeed on the native feed behind `mobile.feedThread`

Base: `origin/goat2` at `eb5dc02e0db` (P12-0a flags #5477 and P12-11 module #5481 merged).
Branch: `feat/p12-12-native-threadfeed-wiring`.

## Plan

Goal: `ThreadFeed` renders through `@goat/mobile-thread-feed-native` when `part12Flags()["mobile.feedThread"] === "native"`
and the native module is linked; every other case keeps the existing RN list unchanged (flag default `rn`).

1. **Linking.** Add `"@goat/mobile-thread-feed-native": "file:./modules/goat-thread-feed"` to `apps/mobile/package.json`
   (the same pattern as the review-diff, highlights and terminal modules) so Expo autolinking builds the pod and the
   Android module. `expo-module.config.json` already names both modules.
2. **Shared presentation.** Move the presented-row derivation (`deriveThreadFeedPresentation` +
   `appendPendingThreadMessages` + pending turn + guest pending) out of `ThreadFeed.tsx` into
   `thread-feed/usePresentedThreadFeedRows.ts`, so the RN list and the adapter present identical rows.
3. **Pure mapper** `threadFeedNativeRowMapper.ts`:
   - `mapThreadFeedRows(rows, context) -> FeedRow[]`: user and assistant messages (text lane, `streaming`, pending
     for queued / dispatching / guest-pending), `activity-group` -> one `tool` row per activity (summary title,
     lifecycle status, detail as the `output` lane, collapsed unless expanded), `work-toggle` -> `tool` row (group
     summary, collapsed = !expanded), `run-fold` -> `tool` row (label, collapsed = !expanded), `thinking` ->
     `reasoning` row (localized label, no text), `sent-message` -> `status` row, a `checkpointSummary` -> a
     `diff` row after its entry (`turnId` for `onOpenTurnDiff`), status lines -> `status` rows at the end.
     Every visible string comes from the caller's localized labels.
   - `supportsNativeThreadFeed(rows)`: false while the window holds a row the native path cannot draw with parity
     yet (`html-render`, `mcp-app`, `viewed-images`, messages with attachments, `pending-fold`). The adapter then
     renders the RN feed for the rest of that mount (sticky; no flip back and forth).
   - `planRowBatch(held, next, revision) -> RowBatch | null`: first batch `resetWindow`; otherwise `remove`, then
     `insert` runs in new order (each `afterId` already present), then `updateItem` for changed fields (lanes left out
     so held text stays), then text: a lane whose new value extends the held one at the same `base` is
     `appendText { offset: base + utf16(held), text: suffix, base }`; any other change is `replaceText`. A kept-row
     reorder or a kind change falls back to `resetWindow`. Unchanged input returns null (no batch).
4. **Adapter** `ThreadFeedNativeAdapter.tsx`: derives rows (step 2), maps, and sends batches one at a time (latest
   target wins while one is in flight). A rejection resends `resetWindow` from the native revision. Theme from
   `threadFeedThemeFromVariables` (active appearance variables through `themeColorToNativeColor`, sizes from
   `resolveMarkdownFontSizes`); an invalid theme or a native error falls back to the RN feed. Events:
   `onToggleRow` -> work group / work row / turn fold toggles, `onOpenTurnDiff` -> review screen (as the RN feed),
   `onOpenFileLink` / `onOpenLink` -> the existing markdown link handlers, `onOpenThread` -> linked thread,
   `onCopyCode` -> copy with haptic, `onScrollPositionChange` -> `onEndFollowEnabledChange`; `resetEndFollow` ->
   `scrollToBottom`. Approvals and Steer are not feed rows in the thread screen (docked above the composer), so the
   adapter emits none. Insets: top `contentTopInset`, bottom `contentBottomInset + keyboardOffset`; keyboard lift
   `persistent` while sending, else `whenAtEnd`; dismiss `none`.
5. **ThreadFeed.tsx**: the current component becomes `ThreadFeedRn` (unchanged body); `ThreadFeed` picks the adapter
   only when the flag is `native` and `requireOptionalNativeModule("GoatThreadFeed")` is present.

Tests (red first): mapper parity per entry kind; streaming growth yields exactly one `appendText`; a property test
that applies every planned batch to the module's reference reducer and gets the mapped rows back; flag off / module
missing picks the RN feed.

Known gaps behind the flag (RN path keeps them): RN header/footer content (worktree setup card, load-earlier control,
placeholder), jump-to-message, html renders / MCP apps / images (fallback above).


## A-gate (Codex gpt-6.1-terra; Grok returned HTTP 402 earlier this wave): FAIL, dispositions

The aside advisor could not run: the local Aside account is signed out (sign-in is a person's step).

1. Guest pending, handoff / secret request / compaction cards: the native feed falls back to the RN list
   (`nativeThreadFeedBlocker`), as do system, attributed, intent-badge, review-comment and workflow-opening messages.
2. Queued Edit, message copy, status actions: queued messages and message copy are native footer actions (below);
   status lines, a pending handoff and worktree setup fall back to the RN list.
3. History, jump, placeholder: while earlier history remains (or loads, or failed) the RN list keeps the thread; jump
   scrolls once the native feed holds the row and unfolds its run first; loading and empty states show the RN list.
4. resetEndFollow did not re-pin: native `repin` (TS reference, Swift, Kotlin, shared fixture) re-arms the tail.
5. Lanes that disappear reset the window; a lane that appears is sent explicitly.
6. Sender: one batch in flight, held rows move only on acceptance, one resetWindow recovery, then fallback.
7. Collapse overrides: the native echo of a toggle updates the RN state; the next updateItem clears the override.
8. Autolinking: Expo picks the module up from `apps/mobile/modules` (checked with `expo-modules-autolinking search`
   for apple and android); no package dependency is needed (a `file:` dependency would copy a stale module).

## Module fixes folded in (coordinator audit)

All red first (test commit, then fix): scrollToBottom re-pins; Android `onTrimMemory` at UI_HIDDEN or worse releases every
WebView; Android follows streamed growth; `contentPaddingLeft` / `contentPaddingRight`; `scrollToRow` (unpins);
`onVisibleRangeChange`; `onBackgroundTap`; iOS releases a terminated WebView instead of reloading it in a loop; link
routing follows `crates/goat2-client-markdown/src/links.rs` (blocks `javascript:`, `vbscript:`, `data:` and unknown
schemes, routes `goat-thread://` to `onOpenThread`, keeps `path:line` as a file link; shared 30-case fixture);
an unchanged theme reconfigures nothing (and the prop is memoized); text keys split at the last colon (ids hold colons);
message rows carry `meta` and footer `actions` (`onRowAction`).

## C-gate round 1: FAIL, dispositions

1. Live stream frozen: streaming replies subscribe to the live text store (one probe per streaming reply) and stream
   as `appendText` (`overlayLiveTexts`).
2. Colon ids: fixed in Swift (red first).
3. Jump: waits for the accepted batch holding the row; unfolds the hiding run.
4. History: RN list while earlier history remains.
5. Message actions: native footers with time / Pending, Copy, Edit (queued), Fork (the RN fork rules through
   `useAssistantFork`), status badge; turns with thread or artifact cards and queued messages with delivery banners
   fall back to the RN list.
6. Jump-to-end button: the screen's list handle answers `scrollToEnd` and `getState().isAtEnd` from the native feed.
7. P2 lane appearing: sent as `replaceText`. P2 lazy tool detail: an expanded row uses `getFullDetail`; fetch-on-expand
   for `fetchesDetail` rows is not wired (known gap).

Known gaps behind the flag: long-message collapse in user bubbles, copied-state feedback, and pull-to-refresh are not
drawn natively; history loading needs prepend anchoring before the native feed can own long threads.

## C-gate round 2: FAIL, fixed (no third round)

1. Child-thread (subagent) groups and 2. proposed plans mapped as generic tool rows: these groups, prominent items and
   answered questions now keep the RN list (red first). P2 carried forward: opening rich tool detail switches to the RN
   list without carrying the tapped expansion over.

## Verification at the final head

- `pnpm --filter @goat/mobile typecheck`: exit 0. `pnpm --filter @goat/mobile test`: 9522 passed, 1 skipped.
- `apps/mobile/modules/goat-thread-feed/tests/run-ios.sh`: simulator SDK compile; Catalyst harness 341/341 (streaming
  append on a 22,100-unit message p50 1.05 ms). `tests/run-kotlin.sh`: 336/336. `tests/compile-android.sh`: 11 files.
- The Release Dev app (Hermes) built in Xcode with the module linked (the Expo module definitions compile; one Swift 6
  isolation warning on the `scrollToRow` view function), installed on GOAT Dev iPhone and reached the live UI with
  `mobile.feedThread` set to `native`.
- `pnpm check:ratchets`: exit 0. `pnpm check:i18n`: 0 new. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0.

NOT RUN: Android build and runtime (no Android SDK on this Mac); adapter-level rendered integration tests (the adapter
pieces are covered as pure functions); the paired simulator run stopped at the system "Open in" prompt (agent device
access is off for this lane); Aside advisor (signed out).
