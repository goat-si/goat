# Mobile freeze exhaustive audit (2026-12-10)

## Goal

Find every vector that can freeze GOAT Mobile, starve a shared native queue or block the main or JS thread, after the
foreground-resume freeze in which `GoatPen.evictPenTunnelSessions` waited in Go on Expo's shared AsyncFunction queue.
Fix the P0/P1 vectors that lie outside the files of the other active mobile lanes, add a static guard, and hand the rest
to their owners.

## Baseline & Audit Evidence

Baseline: `origin/goat2` 079b1487826. Branch `goat2_mobile-freeze-exhaustive-fix`.
Sources: my reading of the code (inferred), three read-only Codex `gpt-6.1-terra` xhigh audits (goat-pen and Go
penbridge; JS persistence, streaming and retry; the other nine native modules), and measurements labelled below. Audit C
stopped before it was exhaustive; I closed its open items (sync Functions, view functions, highlight callers) myself.

Dispatch model (observed in expo-modules-core 58.0.22): an `AsyncFunction` without `runOnQueue` runs on one
process-wide serial queue on iOS (`ios/Core/Functions/AsyncFunctionDefinition.swift:20`, `expo.modules.AsyncFunctionQueue`)
and one `HandlerThread` per AppContext on Android (`android/.../kotlin/AppContext.kt:70`). A view's AsyncFunction runs on main
(`ios/Api/Builders/ViewDefinitionBuilder.swift:55`, `android/.../views/ViewDefinitionBuilder.kt:57`). A sync `Function` runs
on the JS thread. Correction to the brief's premise: expo-sqlite on iOS routes init and close to its own queue, so not
every SQLite call shares the default queue.

Measurement (observed, Node/V8 with the WebAssembly build of the same lexer, `highlights.testing.ts`): a 1 MiB
TypeScript file has 24,409 lines and 201,397 tokens. The lexer takes 4.3 ms; expanding all lines takes 15.4 ms; the JSON
stringify takes 13.6 ms and produces 10.5 MB. 256 KiB: 3 / 4.5 / 3.2 ms. 16,000 characters: under 1 ms. Hermes has no JIT,
so I estimate the 1 MiB path at a few hundred ms to about 1 s on a phone (inferred, not measured on a device). The lexer
itself is cheap; the cost is the JS expansion and what is built from it.

## Findings (severity-ranked)

P0 = user-visible freeze of seconds or a watchdog risk on a hot path; P1 = likely stall over 100 ms on a common path, or
starvation or a wedge under a realistic failure; P2 = latent, rare or small.

| id | sev | where (at 079b1487826) | vector | owner | state |
|---|---|---|---|---|---|
| A0 | P0 | `modules/goat-pen/*/GoatPenModule.*` `evictPenTunnelSessions` | Go WebSocket close (5 s + 5 s per dead tunnel) on Expo's shared queue on every resume | macmini, PR #5025 | fixed there |
| F1 | P1 | `apps/mobile/src/features/files/SourceFileSurface.tsx:161`, `sourceHighlightingState.ts:24-34` | opening a file highlights all of it synchronously on the JS thread; files reach 1 MiB (`WORKSPACE_FILE_CONTENTS_MAX_BYTES`); the preload already stopped at 256 KiB (`preload-workspace-file.ts:18`) | this lane | **fixed** |
| F2 | P1 | `features/threads/ReplCodeText.tsx:19,36`, `thread-workflow-opening.tsx:158`, `review/ReviewCommentCard.tsx:80-97` | REPL cells, tool commands (heredocs carry whole files), workflow scripts and review snippets highlighted with no cap; each token is a nested Text. Chat fences cap at 16,000 for this reason (`native/codeBlockMarkdown.ts:40-44`) | this lane | **fixed** |
| F3 | P1 | `apps/mobile/src/connection/directReRace.ts:41,50-54`, `packages/goat2-client/src/directReRace.ts:75-86` | the VPN/Tailscale re-race waits with no bound on native calls that queue behind the shared/Pen queues: `forgetRelayWinners` before its wakeup (one that never answers leaves `running` true, so no later re-race runs), and `localTailnet`, `networkPathSummary` and expo-network's state before it observes the path (review round 1) | this lane | **fixed** |
| F5 | P1 | `features/review/highlightReviewSelectedLines.ts:94-97`, `reviewCommentSelection.ts:191-202`, `ReviewCommentComposerSheet.tsx:95-106,250-274` | a review-comment selection can span a whole file, and the sheet highlighted all of it and rendered each token as a nested Text (review round 1) | this lane | **fixed** |
| A1 | P1 | `modules/goat-pen/android/.../GoatPenModule.kt:206,323-325,479-482,722` | module lock held across socket close, pairing close and room stop; `OnDestroy` takes the same lock | macmini | follow-up |
| A2 | P1 | `modules/goat-pen/go/session_pool.go:520-540`, `socket.go:265-267`, `pairing.go:42-44`, `media_proxy.go:100-104`, `open.go:97-105,136-152` | open, pair and media proxy run a synchronous sequential `closeIdleForNode` before dialing; cancel frees the caller but the worker still dials | macmini | follow-up |
| A3 | P1 | `pen/mobile/direct_addrs.go:211-235,269-275,293-309,373-392`; `GoatPenModule.swift:182-185`, `.kt:171-172` | the direct-address cache lock is held across file I/O; `OnCreate` loads the file synchronously | macmini | follow-up |
| B1 | P2 | `features/threads/thread-route-fallback.tsx:82-85,99-106` → `persistence/hot-shell-store.ts:482-512` | the hydrating shell reads, parses, compacts and writes the hot-shell snapshot (≤ 256 KiB) synchronously per keystroke, and reads it per render. Hermes JSON is native code, so this costs a few ms, for the short hydration window. Coalescing would change an existing test expectation (`thread-route-fallback.test.tsx:200`), which needs coordinator sign-off | open | follow-up |
| B2 | P2 | `persistence/hot-shell-store.ts:130-168` | sync SQLite on the JS thread with `busy_timeout = 5000`; only this connection opens `goat-hot-shell.db`, so contention is limited to its own async batch flushes | open | follow-up |
| B3 | P2 | `connection/platform.ts:306`, `connection/cursor-persistence.ts:111-121` | backgrounding writes pending cursor keys synchronously (small values, on purpose before suspension) | — | accepted |
| B4 | P2 | `persistence/shell-cold-index.ts:433-467` via `connection/runtime.ts:413` | cold index up to 4 MiB read and parsed synchronously at boot, only past a 512 KiB baseline | macmini file | follow-up |
| B5 | P2 | `features/threads/LiveAssistantMarkdownContent.tsx:46-50`, `AssistantMarkdownBlocks.tsx:141-173` | streaming rescans the whole reply per update; frames are batched natively (`goat-pen/ios/InboundBatcher.swift`) and the settled prefix is cached (`lib/markdownDocument.ts:958-1026`); needs a device trace before changing | open | follow-up |
| B6 | P2 | `features/devices/PhysicalIosDevicePreview.tsx:27,272` | the iOS device mirror base64-encodes each screenshot in JS every 600 ms; a native-encoding fix needs device validation | open | follow-up |
| B7 | P2 | `packages/v1/client-runtime/src/goat2/wire.ts:375-389` | subscribed frame buffers have no bound | open | follow-up |
| C1 | P2 | `modules/goat-highlights/*/GoatHighlightsModule.*` | sync `tokenize` on the JS thread; measured cheap, and F1/F2 bound what is expanded | — | guarded |
| C2 | P2 | `modules/goat-agent-notifications/android/.../GoatAgentNotificationsModule.kt:22-56`, `AgentNotifications.kt:57-94` | sync Functions do NotificationManager binder calls under a monitor that the FCM receive path also takes | open | follow-up |
| C3 | P2 | `modules/goat-widget-expiry/android/.../GoatWidgetExpiryModule.kt:9` | sync AlarmManager and SharedPreferences per usage snapshot | open | follow-up |
| C4 | P2 | `modules/goat-native-controls/ios/GoatImageViewerController.swift:592-609`; `GoatNativeControlsModule.kt:37-41` | image save copies the file on main; `openFile` checks the path on the shared queue | open | follow-up |
| C5 | P2 | `modules/goat-terminal/*/GoatTerminalModule.*` `writeOutput` | a large output burst is fed and redrawn on main in one pass | open | follow-up |
| C6 | P2 | `modules/goat-composer-editor/android/.../GoatComposerEditorModule.kt:15-43,85-87`, `GoatComposerEditorView.kt:250-265` | fragment parse and clipboard on the shared queue; document JSON parsed in a UI prop | PR #5024 lane | follow-up |
| A4-A6 | P2 | `pen/mobile/account_room.go:451-468`, `modules/goat-pen/go/pairing.go:93-130`, `pen/mobile/sleep_ingress.go:583-611` | `stopAccountRoom` waits with no deadline; the pair timer starts after the lock; drain decrypts under the lock | macmini | follow-up |

Checked and judged safe for this concern: review-diff JSON decodes off main (`GoatReviewDiffView.swift:448-529`; Android
`payloadDecodeExecutor`); the review-diff highlighter expands visible rows only (`nativeReviewDiffHighlighter.ts:34,46-90`);
`setThreadOnScreen` writes one volatile field; the chat fence cap (`codeBlockMarkdown.ts:69`); no module source uses
main-queue sync, `runBlocking`, sleeps, semaphores or latches (guard below).

## Decisions

- Cap the expansion rather than make `tokenize` asynchronous: the measurement shows that the lexer is not the cost.
- F1 reuses the preload's 256 KiB limit as `MAX_SOURCE_HIGHLIGHT_CHARACTERS`, and a larger file shows the existing
  "Plain text" strip. F2 reuses `MAX_CHAT_HIGHLIGHT_CHARACTERS` inside `useMarkdownCodeHighlight` and for tool commands.
- F3 waits at most `FORGET_RELAY_WINNERS_WAIT_MS` (3 s) for the forget and then sends the wakeup anyway. Each path read
  waits at most `PATH_READ_WAIT_MS` (3 s); a read that times out keeps its last answer, so a blocked queue alone does not
  change the signature, while the summary from the native monitor's event still counts at once. The forget only gives
  direct candidates a head start, so a later dial loses nothing it needs. A plain Wi-Fi/cellular type change still
  wakes at once through expo-network (`platform.ts:201-208`); F3 matters for VPN and Tailscale changes.
- F3 also lets the native monitor's event decide connectivity when the network read timed out, so a stale "offline"
  answer cannot hold the re-race back; the cached answers are recorded only by the latest refresh (review round 2).
- F5 caps the selection's highlighting at `MAX_CHAT_HIGHLIGHT_CHARACTERS` (a larger selection renders plain rows), and
  the sheet's preview is a fixed-row `FlatList` that mounts about ten rows plus its window instead of every selected row
  (review round 2). Small selections render as before.
- No edits in the files of PR #5025, PR #5024 or the cc-03 lane, or in `scripts/ratchets.json`.

## Commits

- `eba973c4c5f` red: large files and work-log code stay plain (fails on the baseline: the 1 MiB file is lexed and
  reported highlighted; 64,000-character REPL and command code is lexed)
- `45aa905b3de` fix: cap synchronous highlighting of opened files and work-log code
- `8fe3b35281e` red: a stuck `forgetRelayWinners` must not wedge the re-race (fails on the baseline: `["forget"]`, no wakeup)
- `ae284ea13d5` fix: bound the direct re-race wait on `forgetRelayWinners`
- `a938411b549` freeze guard (`apps/mobile/src/freezeGuard.test.ts`): every native entry point outside GoatPen lists the
  thread it runs on and why it cannot stall it; shared-queue entries must be recorded P2 exceptions; module sources may not
  park a thread; every JS caller of `highlightCode`/`highlightCommand`/`tokenizeCode` lists its bound. GoatPen keeps its
  own guard from PR #5025. Mutation check: a new sync `Function`, a `DispatchQueue.main.sync` and an unlisted highlight
  caller each fail it.
- `634c4026e1b` red: stuck path reads and large review selections (fails on the previous head: no re-race with the
  reads stuck; a 5,000-line selection is lexed)
- `5d103a4d572` fix: bound the re-race path reads and review-selection highlighting
- `57e071e1abb` red: stale offline read, multi-thousand-line comment preview (fails on `a7ed9e11900`: no wakeup; 5,000
  rows mounted)
- `dde55ac75da` fix: trust the native path event over a stale read; virtualize the comment preview

## Review

Round 1 (Codex `gpt-6.1-terra` xhigh, on `ed3e9475b9c`): FAIL with two P1s, both fixed above: the re-race path reads
were unbounded, and review selections were highlighted with no bound. P2 notes taken: the late-forget test resolved the
wrong promise (fixed); the guard's regex scanner can miss unusual spacing or aliased imports (accepted: it is an
inventory ratchet, and the unit tests cover the caps themselves).

Round 2 (same reviewer, on `a7ed9e11900`): FAIL with two P1s, fixed in `dde55ac75da`: a timed-out network read kept a
stale "offline" that outvoted the native monitor's "satisfied" event, and the comment sheet still mounted every selected
row. Its note that a superseded read could overwrite the cache is fixed in the same commit. Pre-existing and unchanged: when
the native event supersedes the first read, the first observed signature only seeds (P3). The two-round limit is reached;
the round 2 fixes were verified by red/green tests and the full suite, without a third review.

## Verification

See the PR for the final-head run.

NOT RUN: device or Hermes timing measurements; Xcode or Gradle builds (no Swift or Kotlin source changed).
