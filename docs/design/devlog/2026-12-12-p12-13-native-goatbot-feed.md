# P12-13: GOAT Bot chat on the native thread feed (`mobile.feedBot`)

Lane: PRD Part 12, P12-13 (PABCD, `$goat-discipline`). Base: `origin/goat2` @ `eb5dc02e0d` (P12-11 native feed
module and P12-14 incremental Markdown landed). Branch: `feat/p12-13-native-goatbot-feed-adapter`. Class: C2 (a
flag-gated mobile UI path; default `rn` keeps today's LegendList feed). Owned paths:
`apps/mobile/src/features/goat-bot/goatBotNativeRowMapper.ts` (+ test), `GoatBotNativeFeed.tsx`, a minimal branch in
`GoatBotScreen.tsx`, this devlog. Not touched: `apps/mobile/src/features/threads/**`,
`apps/mobile/modules/goat-thread-feed/**` (P12-12), `crates/**`, `apps/mobile/package.json`.

## Plan (P)

### Gate (GoatBotScreen)
`nativeFeed = part12Flags()["mobile.feedBot"] === "native" && goatBotNativeFeedViewAvailable() && goatBotNativeFeedSupports(items)`.
- Flag `rn` (default): the expression short-circuits on the frozen launch flag; the LegendList tree, its props and
  every hook it uses render exactly as before. `GoatBotNativeFeed` is `lazy()` so neither it nor the module's
  `requireNativeView` joins the startup graph.
- View availability: `globalThis.expo?.getViewConfig?.("GoatThreadFeed") != null` (the pattern of
  `nativeTerminalModule.ts` / `nativeReviewDiffSurface.tsx`). Jest/Vitest and builds without the module linked fall
  back to RN. **Linking is out of this PR**: `apps/mobile/package.json` is outside the owned paths and P12-11 left the
  Expo module DSL uncompiled; the native path turns on once P12-12 autolinks the module.
- Per chat content: `goatBotNativeFeedSupports` is false while a row needs an RN-only control: an empty chat (empty
  state), an open question with answer buttons, a failed send (Retry/Discard), a bot reply holding a live visual, an
  html render (WebView bridge-secret hand-off stays with `GoatBotHtmlRenderRow`), a person's photo/video attachment
  (preview modal). Such a chat stays on RN (switches back when the row is gone; recorded as a known limit).
- Theme: built from the live palette; when `threadFeedThemeFromVariables` refuses (missing/invalid variable) the
  feed renders RN.

### Mapper (`goatBotNativeRowMapper.ts`, pure, no React Native import)
`mapGoatBotRows(items, { liveText, streaming, settledProposals, nowMs, labels }) -> { rows: FeedRow[], actions }`.
Row ids are `goatBotRenderKey(row)` (a streaming reply and the bubble that replaces it keep one id).

| GoatBot row | feed row(s) | action (row id -> RN handler) |
|---|---|---|
| `day` | `separator` (`goatBotStampParts` lead + time) | - |
| unread divider | `separator` "New" | - |
| `user` | `user` (text lane, `pending` while queued/sending, `timestamp`) + `media` `<id>:files` for file labels | - |
| `bot` reply/status/result/question | `assistant` (lane = optional `> replyTo` quote + text, live text while streaming, `streaming`, `model` = execution caption) + `user` `<id>:answer` for a picked answer | links: file/thread/external |
| `bot` failure | `status` tone `danger` (text lane) | - |
| `task` | `botActivity` (title, status from tone, machine = host, detail = status · attempt · attention) | `onOpenThread` -> `onSelectThread` (thread targets only, as `GoatBotTaskRow`) |
| `artifact` | `artifact` (title, subtitle `v<n>`) | `onOpenArtifact` -> `ArtifactViewer` (environment, machine label, id, version), as `ArtifactChip` |
| `event` bot proposal | `approval` (decisions accept/decline, labels Accept/Dismiss, `resolved` when settled, not pending or expired) | `onApprovalDecision` -> `resolveProposal({ proposalId, accept })`, failure alert as `GoatBotProposalCard` |
| `event` session cleared | `separator` (Context cleared / Bot session reset) | - |
| `event` with an openable subject | `botActivity` (title = line, status done) | `onOpenThread` -> `onOpenEvent(subject)()` |
| `event` plain | `status` tone `info` | - |

Task tone -> status: active running, attention waiting, danger failed, success/neutral done (dot colors below match
`GoatBotTaskRow`'s `STATUS_DOT`).

### Incremental batches
`GoatBotFeedBatcher` holds the last sent rows and revision. `next(rows)` returns null (no change) or one `RowBatch`:
`remove` for gone ids; kept ids must keep their relative order, otherwise one `resetWindow`; a kept id whose kind
changed is removed and inserted again; changed fields -> `updateItem` without lanes; a lane whose new value extends
the held one -> `appendText { offset: held end, base: 0 }`, otherwise `replaceText`; new ids -> `insert` runs anchored
on the previous id in the new order. First batch and rejections (`revision_gap`, ...) -> `resetWindow`. Batches go
out one at a time through `GoatThreadFeedHandle.applyRowBatch`. A streaming token therefore sends one
`appendText` and nothing else.

### Events (GoatBotNativeFeed)
- `onOpenFileLink` / `onOpenLink`: `goatBotMarkdownLinkTarget(href, environmentId, threadRefs, threadId)` exactly as
  `GoatBotMarkdown.openLink`: thread -> `onSelectThread`, external -> `tryOpenExternalUrl(href, "markdown-link")`,
  file -> `openGoatBotFileLink` (`ThreadFile`).
- `onOpenThread`, `onOpenArtifact`, `onApprovalDecision`: looked up by row id in the mapper's action table (the
  payload's ids are never trusted for routing). `onSteer` does nothing: no GOAT Bot row has a Steer.
- `onCopyCode` -> `tryCopyTextWithHaptic(code)`.
- `onScrollPositionChange` -> `newBelow.onScroll(nearBottom)` (the pill and its count, as the RN scroll handler).
  Scroll-to-newest and show-sent call `scrollToBottom` on the native handle.

### Theme
`threadFeedThemeFromVariables` over the active palette (`useAppearancePreferences().themeVariables` through
`themeColorToNativeColor`), with the bot chat's own surfaces: `--color-thread-canvas` <- `--color-screen`
(`bg-screen`), user bubble <- `--color-goat-person-message`(-foreground). Status dots: running
`--color-foreground`, done `--color-foreground-muted`, failed `--color-danger-foreground`. Typography:
`feedTypographyFromMarkdownSizes(resolveMarkdownFontSizes(baseFontSize))`.

### Verification plan
RED->GREEN `goatBotNativeRowMapper.test.ts`: every row kind maps (table above); batches replayed through the module's
reference reducer `applyRowBatch` rebuild the mapped rows; 200 streaming tokens = 200 batches of exactly one
`appendText` (0 `resetWindow`/insert/update); renderKey swap at a run's end = one `updateItem` + one lane op; reorder -> one reset;
rejection -> reset; event routing equals the RN handlers (file -> `ThreadFile` params, thread, external, artifact,
proposal, task, event); gate false for a missing view and each RN-only row (the `rn` flag path is the unchanged
LegendList element, covered by every existing GoatBotScreen suite); theme from shipped light/dark variables. Then
`pnpm --filter @goat/mobile typecheck`, `vp test` (`goat-bot`, `reactCompilerCoverage`,
`colorClassCoverage`, `startupModuleGraph`), `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`.
Simulator proof: the origin thread (Hermes build of this head).

## A-gate round 1: FAIL, plan revised

Two independent reviews of the plan before any code: Codex `gpt-6.1-terra` xhigh (thr_fe454bdbc05f36bff88dd5b7a4bfe400) and an
Opus 5.5 advisor (`aside exec`, read the files on disk). Both FAIL; every finding below was checked against source and
accepted unless it says otherwise.

1. P1, unreachable native path. The module is not autolinked, so `mobile.feedBot = native` cannot show the native feed
   in this head. **Coordinator decision (B):** this PR stays inside its owned paths; P12-12 links
   `@goat/mobile-thread-feed-native` in `apps/mobile/package.json` and compiles the Expo module DSL in Xcode. Until
   then `expo.getViewConfig("GoatThreadFeed")` is null and every chat keeps the RN feed.
2. P1, flipping renderers. Part 12 flags never flip a rendering path mid-session (`part12Flags.ts`), and switching
   lists loses scroll position and row state. **Revised:** each conversation (component keyed by environment, thread
   and task) chooses once, when its first rows arrive (an empty chat shows the RN empty state), and afterwards only
   ever goes native -> RN. Open questions and failed sends no longer force RN: their controls dock under the list.
3. P1, live text. The plan named `liveText` without a source. **Revised:** one `LiveReplyText` child per streaming
   reply with a source thread calls `useGoatBotReplyText` (as the RN row does) and reports into a map; the fallback
   check reads that live text, so a live visual still streaming is caught before its row commits.
4. P1, actions and data the native cells cannot show. **Revised:** chats with work cards (servers without task
   threads only), html renders, live visuals, tables or a person's photos/videos stay on (or go back to) RN. The rest
   are known limits below, all module API work in P12-12's paths.
5. P1, refusal loop (advisor). **Revised:** every mapped row is checked with the module's `validateRow` once when it is
   mapped (an invalid row keeps RN), and two whole windows refused in a row make the batcher give up and the chat go
   back to RN. A batch that never reached the view (not mounted, call threw) is resent as a window without counting.
6. P2, muted bubble ink dark on dark in light mode (advisor). The person bubble is `--color-goat-person-message`
   (near-black in light), so the thread's muted bubble ink (used for secondary text inside the bubble) would vanish.
   **Revised:** muted = the person bubble's own foreground at 0.78 alpha.
7. P2, per-token cost (advisor). **Revised:** mapped rows are cached per source item (WeakMap, keyed by the inputs
   each row depends on) and the diff skips identical row objects, so a token maps and compares one row.
8. P2, `newBelow` follows `pinned` (the native auto-follow rule), not `nearBottom`. Approvals: only accept/decline
   reach `resolveProposal`, buttons close while the decision is on its way and reopen with the RN card's alert on
   failure. Steer does nothing (no GOAT Bot row has one). Each tap kind answers only its own action kind. The unread
   pill is hidden while the native feed shows (it jumps to the "New" line, which needs `scrollToRow`).
9. Rejected: the plan's claim that the end-of-run bubble swap is "lane op only"; it is one `updateItem` (`streaming`
   off) plus at most one lane op, and the test says so.

### Known limits of the native GOAT Bot feed (flag-gated, default `rn`)

Each needs native module API that belongs to P12-12 (`apps/mobile/modules/goat-thread-feed/**`):
- No long-press message menu (Copy / Select text / Share) and no link long-press menu; no native text selection.
- No `scrollToRow` or viewability: the unread pill is hidden, Find in chat and alert attention cannot scroll to their
  row, and the "New" line never reports itself seen. Pull to refresh is not offered. Earlier history loads from the
  Load earlier control above the list (no drag-to-top paging).
- Bare URLs are not linked (the native Markdown links `[label](url)` only); a reply's memory report link, Library file
  cards, the proactive update label, time captions and read receipts are not drawn; a proposal shows Accept/Dismiss
  or nothing, without its outcome label; an openable event line is drawn as a done activity card.

## Build (B)

- `goatBotNativeRowMapper.ts` (pure, unit project): row mapping with per-item cache and validity, fallback reasons,
  `GoatBotFeedBatcher` (incremental ops, windows after refusals, circuit breaker), theme, event dispatcher.
- `GoatBotNativeFeed.tsx` (lazy chunk): per-conversation latch, live text children, one-at-a-time sender, handlers
  (same functions as the RN rows: `goatBotMarkdownLinkTarget`, `openGoatBotFileLink`, `tryOpenExternalUrl`,
  `ArtifactViewer`, `resolveProposal`, `tryCopyTextWithHaptic`), docked answers and Retry/Discard, header and
  progress footer.
- `GoatBotScreen.tsx`: `nativeBotFeed(<LegendList ... />)` returns the same element when the launch flag is `rn`;
  with `native` it renders the lazy feed with that element as its fallback. Plus a handle ref for scroll-to-newest
  and show-sent, a `nativeFeedShown` flag for the unread pill, and the Load earlier header moved to a const.
- The two screen suites with hand-written React Native mocks (`GoatBotScreen.events`, `.notes`) mock
  `part12Flags` to the shipped `rn`; the app resolves the launch at start (`installMobilePerfHarness`).

RED: `03202eccf7` (mapper suite, module missing). Mutation checks: lane updates forced to `replaceText` and a latch
that flips back to native each fail 6 tests across the mapper and component suites.

## C-gate round 1 (head ce771f39ce): FAIL, fixed

Codex `gpt-6.1-terra` xhigh (continued from the A-gate conversation) and the Opus advisor reviewed the built head. All findings
checked against source and accepted:

1. P1, lost sends. A send that never reached the view (handle null, or `applyRowBatch` threw) was not retried, so an
   idle chat could stay blank. Now retried as a whole window a frame later, at most 60 times, then the chat goes back to
   RN; a call that applied and then threw converges (the resent window is refused with the view's revision, the next
   lands). Tested with a view that throws before it is attached and one that loses its answer.
2. P1, scroll actions on a native chat. Find in chat, the unread pill's jump and Load earlier now send the chat back to
   the RN list (`withRnList` in GoatBotScreen) and act once it has mounted; a chat opened from an alert
   (`attentionRequest`) starts on the RN list. With the flag at `rn` they act at once, as before.
3. P1, docked questions out of context. Open questions and failed sends are no longer native rows: their own RN rows
   (the screen's `renderItem`, question text, answers, Something else, caption, Retry / Discard) draw in a strip under
   the list (at most 45% of it, scrolling).
4. P1, proposals. The mapper reads the clock when an item is first mapped (as the RN card reads it when it mounts), so
   a card first seen after it expired is closed; a tap on a closed row does nothing; the tap checks expiry again and a
   synchronous in-flight set takes one decision per proposal however fast the taps; an exception reopens the card
   with the RN card's alert.
5. P2: live text counts only while its source still streams (no stale text after the run ends); two rows with one id
   keep the chat on RN; the screen loads the native chunk only when the view is linked (no blank Suspense frame on
   builds without it); a chat that empties shows the RN empty state; links open only from the bot's rows (a link a
   person typed opens nothing, as in their RN pill); the sender revives after a development effect re-run.
6. Rejected/kept: the first choice can be made one commit before a streaming reply's live text reports (a chat opened
   while a live visual streams goes native, then RN once); kept as a known limit.

### More known limits (from the C-gate)
- A person's own words are drawn through the native Markdown (`*`, `#`, `>` change how they look; links in them do not
  open). The native parser has no backslash escapes, so the mapper cannot escape them.
- File chips under a person's message look tappable but open nothing (`onOpenMedia` has no GOAT Bot target; photos and
  videos keep the chat on RN).
- The feed view stringifies its theme on each parent render (module code); the mapper and diff touch one row per token.

## C-gate round 2 (head 937017f32d): FAIL, fixed without a third round

Terra round 2 (the last review round the rules allow) found two P1s, both checked against source and fixed here:

1. P1, unread pill unreachable in a native chat. `useGoatBotUnread` turns the pill on only from the RN list's viewability,
   which the native feed does not report, and the "New" line is never seen. A chat that opens with a "New" line now
   stays on RN (component test). A native chat that receives later messages relies on its pinned tail and the
   newer-below pill, as the RN list does while at the end.
2. P1, an alert-opened chat could lose its focus scroll. With the native chunk still loading (Suspense fallback
   null), `useMobileAttentionScroll` marked the request focused with no list mounted. GoatBotScreen now skips the native
   feed for a chat an alert opened (sticky for the visit, evaluated only when the flag is `native`). Red first: the new
   screen suite `GoatBotScreen.nativeFeed.test.tsx` fails its alert test with the round-1 gate and passes with the fix.
3. P2s: a batch the view does not answer within 5 s counts as not delivered (retried, bounded); the revive effect
   runs before the send effect and restarts a sender a development re-run disposed (StrictMode test passes; the
   restart path itself is not isolated by a test, as the first send is still in flight when React re-runs effects).

Screen-level coverage (`GoatBotScreen.nativeFeed.test.tsx`, flag `native`, the shared screen harness): the alert row
scroll on the RN list with the view linked, the RN list on the first render in a build without the view, and the RN
list when the native theme refuses the palette (the harness palette names two colors).

Opus advisor on 937017f32d (same two P1s, plus): an emptied chat kept sending to a missing view until it gave up for
good. Now nothing is sent while the native view is not shown and a returning view starts from a whole window at
revision 0 (red with the old effect: the emptied-chat test fails). A quoted reply's links keep only their labels, so
nothing the person typed opens from the bot's row. The Find / Load earlier release applies to that conversation only
(keyed like the native feed); another chat on the same screen chooses afresh.

### Remaining known limits (recorded, not blocking)
- Load earlier on a native chat goes back to the RN list, which opens at the end with the older messages above.
- A repeated row id (even a passing one) keeps the chat on RN for the visit.
- An old failed send or several open questions stay in the strip under the list (it scrolls, at most 45% of it).
- No screen-level test drives `withRnList` with the native feed showing (the shared harness palette makes the native theme
  refuse); its pieces are covered by the component suite and the alert screen test.

## Done (D)

Code head `079f77acb6` (later commits on the branch are this devlog only). Fresh on that head: `pnpm --filter @goat/mobile typecheck`
exit 0; `vp test` on `src/features/goat-bot`, `reactCompilerCoverage`, `colorClassCoverage`, `startupModuleGraph`: 154 files, 3256 tests
passed; `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: iOS Simulator / Android emulator (the coordinating thread captures the Hermes Simulator proof of this head;
with the module unlinked it shows the unchanged RN feed); the native feed on a device (needs P12-12's link); the Expo
module DSL compile (P12-12).
