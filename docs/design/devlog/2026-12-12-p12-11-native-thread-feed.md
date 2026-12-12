# P12-11: pure-native shared thread feed module (`apps/mobile/modules/goat-thread-feed`)

Lane: PRD Part 12, P12-11 (PABCD). Base: `origin/goat2` @ `deb64069d477c7b2e7723712f6c5dc7db221fe17` (P12-6
`crates/goat2-client-core` merged). Branch: `feat/p12-11-native-goat-thread-feed`. Class: C3 (new native surface
and a TS contract later consumed by `apps/mobile/src`; no wire, store or permission change). Owned paths:
`apps/mobile/modules/goat-thread-feed/**` and this devlog. `apps/mobile/src/**` and `apps/mobile/package.json` are
untouched: the module is not autolinked until P12-12/13 add it behind `mobile.feedThread` / `mobile.feedBot`, so this
PR changes no app behavior.

## Plan

As first written; the A-gate revision below supersedes it where they differ (text lane ops, WebView
policies, keyboard modes), and the bullets here are corrected to match what was built.

### Contract (`index.ts`, pure TS, no `src` imports)
- 15 row kinds. 13 native cell families: `user`, `assistant` (prose/markdown), `reasoning` (collapsible),
  `tool` (call/output fold), `diff` (patch summary), `plan` (checklist), `approval` (Needs You:
  Approve/Decline/Steer), `subagent`, `artifact`, `media`, `status` (system banner), `separator` (date/turn),
  `botActivity` (followed work). 2 WebView kinds sharing one sandboxed pool: `htmlRender`, `mcpApp`.
- `RowBatch { fromRevision, revision, ops, hasMore }`, shaped like `goat2-client-core` `ChangeBatch`
  (`crates/goat2-client-core/src/changes.rs`): a consumer that applies every batch in order rebuilds the snapshot.
  Ops: `insert { afterId | null, rows }`, `appendText` / `replaceText` (`TextAppended` / `TextReplaced` lane arithmetic,
  see the A-gate section), `updateItem { row }`, `remove { ids }`, `resetWindow { rows }`.
- Rejections never half-apply: `revision_gap` (`fromRevision` != held revision), `offset_mismatch`,
  `unknown_id`, `duplicate_id`, `invalid`. The native side answers `{ accepted, revision, reason? }`; on a
  rejection the caller sends `resetWindow` (the client-core `ResyncNeeded` analogue).
- One pure reference reducer `applyRowBatch(state, batch)` in TS; Swift `FeedModel` and Kotlin `FeedModel` implement
  the same semantics. A shared fixture `tests/fixtures/row-batches.json` (batch sequences, expected rows, expected
  diff, expected rejections) is run by all three (TS vitest, Swift harness, Kotlin harness).
- Theme payload `GoatThreadFeedTheme` (colors as CSS hex/rgba strings + typography sizes), built by
  `threadFeedThemeFromVariables(vars)` from the existing `--color-*` variable names, so P12-12 passes the live
  mobile theme; the TS test pins light/dark defaults to `apps/mobile/generated-uniwind-default-theme-variables.json`.
  Typography follows `apps/mobile/src/lib/typography.ts` (`body` 16/23, `footnote` 14/19, `caption` 12/16,
  code 12).
- Events back to RN: `onApprove`, `onDecline`, `onSteer`, `onOpenFileLink`, `onOpenArtifact`, `onOpenThread`,
  `onCopyCode`, `onScrollPositionChange` (pin-state and near-bottom changes only, never per frame).

### iOS (Swift, UIKit)
- `UICollectionView` + compositional list layout, self-sizing programmatic cells (no RN-hosted views, no
  `UIHostingConfiguration`), `UICollectionViewDiffableDataSource<Int, String>` keyed by row id.
- Batch apply: `FeedModel.apply` (pure, no UIKit) returns a diff; inserts/removes go through one snapshot apply
  without animation; `updateItem` uses `reconfigureItems` (keeps the cell instance); streaming text (`appendText` / `replaceText`) writes the new
  text into the visible cell directly and invalidates only that item's layout; `resetWindow` applies a fresh
  snapshot. Never `reloadData()`.
- `PinnedTailAnchor` (pure): pinned while the user is within 24 pt of the bottom; a drag past that unpins, returning
  re-pins; content growth and keyboard inset changes keep the tail visible only while pinned.
- Keyboard: `contentInsetBottom` prop from RN; `keyboardDismissMode` defaults to `none`, `keyboardLiftMode` follows the
  current feed.
- `WebViewLru` (pure): at most 2 live WebViews (1 after a memory warning, 0 in the background); an evicted row shows a
  restore control. Each row keeps its existing policy (see the A-gate section).
- Markdown: small pure block parser shared in shape with Kotlin (paragraph, heading, bullet, fenced code, quote) plus
  inline runs (bold, italic, code, link); links to files/threads/artifacts raise typed events.

### Android (Kotlin)
- `RecyclerView` + `ListAdapter`/`DiffUtil` (stable ids), 13 view holders + 1 WebView holder; tail updates
  through a payload (`notifyItemChanged(pos, TAIL)`) so the holder is rebound in place; same `FeedModel`,
  `PinnedTailAnchor`, `WebViewLru`, markdown core as pure Kotlin. WebViews keep the current RN sandbox and navigation
  rules (see the A-gate section).

### Verification plan
- TS: `pnpm --filter @goat/mobile exec vp test run modules/goat-thread-feed` (reducer + fixture + theme parity +
  source invariants: no `reloadData`, pool cap 2, CSP in both platforms), `pnpm --filter @goat/mobile typecheck`.
- Swift: `tests/run-ios.sh` compiles the real `ios/*.swift` (Expo stubbed) for the iOS 26 simulator SDK and for Mac
  Catalyst and runs the harness: fixture parity, tail in-place (same cell object, no reload), cell reuse across kinds,
  LRU cap 2, anchor lock under streaming and user scroll.
- Kotlin: pure core compiled and run with a scratch `kotlinc` (no Gradle/Android SDK on this Mac): fixture parity,
  LRU, anchor, markdown. Android UI classes: NOT RUN unless an SDK is available.
- `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`.
- PR evidence: the module's real UIKit feed rendered in the iOS Simulator through a scratch host (the app itself does
  not link the module yet).

## A-gate round 1 (Grok 4.7, thr_f50b396a100746e4a2332fe340b72275): FAIL, plan revised

All six findings were checked against source and accepted. Changes to the plan above:

1. Text lanes follow `ChangeBatch` exactly. A row holds per lane (`text`, and `output` for tool rows; lanes are
   independent like `StreamLane::Text` / `ToolOutput`, `crates/goat2-client-core/src/scope.rs`) a `{ base, value }`.
   `appendText { id, lane, offset, text, base }` requires `offset == base + utf16(value)`, appends, then drops
   `newBase - oldBase` front UTF-16 units (never splitting a surrogate pair, `base` never moves back).
   `replaceText { id, lane, base, text }` covers the first delta, `replace` and tail cuts past the held end
   (`TextReplaced`). Mapping kept in the client: `ToolOutputFinished` -> `updateItem` (`finished: true`),
   `ResyncNeeded` -> the transport resyncs (no native op), `SourceReset` -> `remove` of that source's rows,
   `ScopeRemoved` -> `resetWindow`. Fixtures add a trimmed command tail, a surrogate cut and a first delta.
2. WebView rows keep their existing policies; only the LRU pool is shared. `htmlRender`: loads the host URI (served
   with host `HTML_CSP`, `crates/goat2-host-assets/src/assets/mod.rs`), only that URL (fragment ignored) may load,
   the caller's bridge-secret preload script runs at document start, the theme script is injected after load, popups
   become `onOpenLink` only after a recent touch (`HtmlRenderWebView.tsx`). `mcpApp`: the caller's outer document,
   navigation by the same rule as `shouldAllowMcpAppNavigation` (`about:blank`, exact app URL, https
   `frameDomains` subframes; `McpAppWebView.tsx`). Both get a `window.ReactNativeWebView.postMessage` shim so the
   existing secret-checked envelopes pass through unchanged as `onWebViewMessage { rowId, data }`; secret checks stay
   in the existing TS. No cookies, file access, mixed content or multiple windows. Caps 2 / 1 after a memory warning /
   0 in the background (`widgetWebViewLru.ts`); an evicted row shows a restore control, never a snapshot.
3. Kinds map the current feed (`renderFeedEntry.tsx`): `thinking` -> `reasoning`; `run-fold` / `work-toggle` /
   `pending-fold` -> `tool` folds; `sent-message` / `guest-pending` -> `user` with `pending`; `viewed-images` ->
   `media`; compaction and context handoff -> `status`. Explicit non-goals for this PR (stay RN docked cards):
   secret request and human handoff cards, the file chip context menu, playback controls. Approvals use the real
   decisions: `onApprovalDecision { rowId, requestId, decision: accept | acceptForSession | decline | cancel }`.
   Steer is a separate subagent action (`onSteer { rowId, threadId }`). Added events: `onOpenLink`, `onOpenMedia`,
   `onOpenTurnDiff`, `onUseArtifactTemplate`, `onWebViewMessage`. Markdown images render as media links.
4. Theme payload names the source variables (`--color-thread-canvas`, `--color-foreground*`, `--color-icon-subtle`,
   `--color-user-bubble*`, `--color-md-*`, `--color-border*`, `--color-separator`, `--color-card`,
   `--color-danger-foreground`, `--color-warning-foreground`, `--color-attention-surface`) and takes typography
   already scaled by `resolveNativeMarkdownTypography` / `resolveMarkdownFontSizes` (body, h1-h6, code 13/19 at the
   default size). Colors must be sRGB hex or `rgba()` (the caller runs `themeColorToNativeColor`); anything else is
   rejected, not guessed.
5. `applyRowBatch(json)` is an `AsyncFunction`: decoding runs off the main thread, the model apply and list update run
   on main. iOS unpins only while the user drags or decelerates; programmatic offset changes and self-sizing never
   unpin. Android uses a plain `RecyclerView.Adapter` driven by the model's exact diff (stable ids, `notifyItem*`);
   tail updates are `notifyItemChanged(position, TAIL)` and never go through `submitList`; `resetWindow` uses
   `DiffUtil` once.
6. `keyboardDismissMode` defaults to `none`; `keyboardLiftMode` is `persistent` or `whenAtEnd` like the current
   feed. The runnable Swift harness is a Mac Catalyst binary (as in `goat-review-diff`); the same sources are also
   compiled for the iOS 26 simulator SDK. Android UI classes: NOT RUN without an Android SDK.

## Build (B): what landed

- `src/contract.ts` (types, 15 kinds, ops, 13 events), `src/reducer.ts` (reference reducer and row schema),
  `src/policies.ts` (navigation, `WebViewLru`, `PinnedTailAnchor`), `src/theme.ts` (named variables, pre-scaled
  typography, sRGB-only colors), `src/GoatThreadFeedView.tsx` (lazy `requireNativeView`, JSON batches through
  `applyRowBatch`).
- iOS: `FeedModel` / `FeedPolicies` / `FeedMarkdown` (pure), `FeedTheme`, `FeedMarkdownView`, `FeedCells`
  (13 kinds; subagent and bot activity share one card class with kind-specific parts), `FeedWebViewPool`,
  `GoatThreadFeedView`, `GoatThreadFeedModule`.
- Android: the same pure core in Kotlin (`FeedJson` replaces `org.json` so the core runs on a plain JVM),
  `FeedTheme`, `FeedHolders`, `FeedWebViewPool`, `GoatThreadFeedView` (`RecyclerView` + stable ids,
  `stackFromEnd`), `GoatThreadFeedModule`.
- Localized strings stay in TS: approvals carry `labels`, subagents `steerLabel`, artifacts `templateLabel`, WebView
  rows `restoreLabel`; the native side shows no English of its own.

### Measured decisions

- Streaming cost (iOS harness, one append on a 22,100-unit assistant message, model + list + layout on main):
  first build 22.8 ms p50 (Auto Layout over every block, Character-indexed markdown slicing). Fixed by manual layout
  with per-block height cache, a UTF-8 `memcmp` stable-prefix cache that reports an unchanged-block prefix, lanes
  that keep their UTF-16 count, and label-backed text blocks (`UITextView` rebuilt its text system on every
  token: 0.38 ms per assignment vs 0.003 ms for a label). Now 1.0 ms p50 / 1.3 ms p95 (reported by the harness,
  not asserted). Trade-off: no native text selection inside prose (links still tap through TextKit hit-testing).
- A pinned feed follows content size changes from self-sizing too (`FeedCollectionView.contentSize`), found by the
  keyboard-inset test failing before the fix.

## Verification (head before review)

- `pnpm --filter @goat/mobile exec vp test run --project unit modules/goat-thread-feed`: 1 file, 20 passed.
- `apps/mobile/modules/goat-thread-feed/tests/run-ios.sh`: iOS 26 simulator SDK compile ok; Mac Catalyst harness
  260/260 checks (fixtures, markdown cache property, real `GoatThreadFeedView`: all 13 native kinds dequeue their
  own cells, tail appends keep the same cell instance with no reconfigure, an append restyles one block, rejection
  leaves list and revision unchanged, `updateItem` reconfigures the same cell, pinned tail across streaming,
  programmatic offset and keyboard inset, WebView cap 2 with one restore control and 0 in background, approval and
  Steer events reach their dispatchers).
- `KOTLINC=<kotlinc 2.5.0> tests/run-kotlin.sh`: Kotlin core 255/255 checks (same fixtures).
- `tests/compile-android.sh`: Android sources compile against `android.jar` (API 35), `recyclerview` 1.3.2,
  `webkit` 1.11.0, `core` 1.13.1 with Expo view stubs (11 files).
- `pnpm --filter @goat/mobile typecheck`: exit 0. `pnpm check:ratchets`: exit 0.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: `GoatThreadFeedModule.swift` / `.kt` (Expo module DSL) compile, which needs the full `expo-modules-core`
build; Android runtime behavior (no Android SDK or emulator on this Mac; Gradle/Robolectric not run); the module
inside the app (not linked until P12-12/13); a real device frame-time trace.

## C-gate round 1 (Grok 4.7): FAIL, fixed

1. P1: a batch that removes rows and inserts them again applied inserts and reloads in the diff's list order, not
   by new position (iOS showed [I, A, B] for model [A, B, I]; Android would announce an insert past the adapter end).
   Red first (`8d670d9174`: iOS harness and a Kotlin notification replay), then `FeedModel.listInsertions` (Swift
   and Kotlin) sorts inserts and reloads by new position and both views use it; fixture step added.
2. P2: approvals now require `labels`, one per decision (TS, Swift, Kotlin; two negative fixture steps), so a button
   never shows a wire token.
3. P2: the preload script is applied to html renders only; Android skips document-start injection unless the render's
   http(s) origin is known (it no longer falls back to `*`).
4. Known limits, recorded instead of changed: per token the markdown cache compares the settled prefix and re-parses
   the open tail, so a long message with no blank line re-parses that tail each time (22,100 units: 1.0 ms p50);
   native URL equality keeps dot segments where WHATWG `URL` resolves them, which only fails closed (a navigation
   the RN view would allow through `/a/../b` is refused).

Verification after the fixes: TS 20/20; iOS harness 269/269 (simulator SDK compile ok); Kotlin core 269/269;
Android sources compile (11 files).

## C-gate round 2 (Codex gpt-6.1-terra; Grok returned HTTP 402): FAIL, fixed

1. P1 (iOS): a row removed and inserted again in one batch kept its diffable identifier, so the old cell stayed on
   screen with the old content and kind; `resetWindow` reconfigured kept ids even when their kind changed, which
   UIKit aborts on (the harness crashed with an NSException). Red first (`0a281a5546`: 3 failed checks plus the
   abort). Fix: reloaded ids are `reloadItems` after their reinsert; on reset, kept ids whose kind changed are
   reloaded (fresh cell of the new class), same-kind ids are still reconfigured.
2. P1 (Android): html renders shared the app's default WebView cookie jar and storage, while the RN view runs them
   incognito. The RN `incognito` prop clears every cookie in the app, so the native pool instead puts renders in their
   own WebView profile (`goat-thread-feed-render`, cleared once per feed, third-party cookies off, no cache) and gives
   no WebView (restore control) on a WebView without profile support. MCP apps keep the default profile, as their RN
   view does. `FeedWebViewIsolation.plan` is covered by the Kotlin core test; its red (`0a281a5546`) is a compile
   failure because the policy did not exist yet.

Verification after the fixes: iOS harness 276/276 (simulator SDK compile ok); Kotlin core 274/274; Android sources
compile (11 files).

NOT RUN: profile isolation on a real Android WebView (no emulator on this Mac).

