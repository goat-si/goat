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

