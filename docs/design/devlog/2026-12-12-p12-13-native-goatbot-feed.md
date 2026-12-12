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
  payload's ids are never trusted for routing). `onSteer` has no GOAT Bot source row (the bot chat has no subagent
  rows); it routes to the row's thread action when one exists, else nothing.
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
`appendText` (0 `resetWindow`/insert/update); renderKey swap at a run's end = lane op only; reorder -> one reset;
rejection -> reset; event routing equals the RN handlers (file -> `ThreadFile` params, thread, external, artifact,
proposal, task, event); gate false for flag `rn`, missing view, and each RN-only row; theme from shipped light/dark
variables. Then `pnpm --filter @goat/mobile typecheck`, `vp test` (`goat-bot`, `reactCompilerCoverage`,
`colorClassCoverage`, `startupModuleGraph`), `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`.
Simulator proof: the origin thread (Hermes build of this head).
