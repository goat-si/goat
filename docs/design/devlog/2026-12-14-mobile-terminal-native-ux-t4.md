# Mobile Native Terminal Performance, iOS Layer-Resize Convergence & Standalone Mobile Terminals UX (Lane T4)

## Goal

Upgrade GOAT 2 Mobile's native `libghostty` terminal (`apps/mobile/modules/goat-terminal`, `apps/mobile/src/features/terminal`, `apps/mobile/src/features/workspace/ThreadsTerminalsView.tsx`, `apps/mobile/src/state/use-terminal-session.ts`, and `packages/client-runtime`) so that:

1. **iOS resize & IME reliability**: iOS `GoatTerminalView` converges `IOSurface` / `CALayer` pixel sizes across keyboard animations, split-view drags, and orientation transitions without dropped frames, with zero background Metal work, and serializes active Korean/CJK IME composition flushes ahead of hardware keys, sticky toolbar keys, paste, and compose payloads.
2. **Android native surface hygiene**: Redundant React prop updates during streaming output do not re-trigger `nativeSetTheme`, `emitResize`, or synchronous redraws; `sharedGrid` updates coalesce onto Choreographer frames; hidden/occluded views stop both cursor blink and fling scrollers.
3. **Standalone native mobile terminal UX**: `ThreadsTerminalsView` clearly separates Terminals from Chat with a connected-machines header, prominent `+ New terminal` CTA, and `All` / `Needs you` / `Running` / `Exited` status filter chips; `ThreadTerminalRouteScreen` adds Doriterm-style Read-only Browse Mode, a Herdr-style multi-line Compose Sheet (Korean IME & voice dictation friendly, sent as bracketed paste + optional CR), and a multi-viewer `Tap to fit` pill.
4. **Fast wake/roaming recovery with zero lost or duplicated keystrokes**: 2-second foreground clock-jump detector (`> 10s`) + `AppState` foreground wake trigger immediate reconnect probes using the host `TerminalCursor` (`after: { epoch, position }`), preserving prior output continuity on matching resume, holding new keystrokes in a bounded single-flight FIFO queue, and discarding queued input if the PTY exits, restarts, changes cursor epoch, or is replaced.

## Baseline & Audit Evidence

- **Baseline commit:** `deb3338fc8a7ea8a227ad40689290041c0c198ba` (branch `feat/mobile-terminal-native-ux-t4` off `goat2`; T3 `#6037` merged on `origin/goat2` at `75f3f8969170b0f2a1146a5bcfb49e70e0c85e9e`).
- **Observed baseline gaps (inferred from code inspection and verified via unit/regression tests):**
  - `apps/mobile/modules/goat-terminal/ios/GoatTerminalView.swift`: `resizeSurface()` issued a single `redrawSurface()` call during `layoutSubviews()` without verifying that the `IOSurface` sublayer settled at the target pixel size; hardware keys and sticky toolbar keys dropped/left stale Korean syllables in `inputField` / `inputMirror`.
  - `apps/mobile/modules/goat-terminal/android/src/main/java/expo/modules/goatterminal/GoatTerminalView.kt` & `TerminalCanvasView.kt`: theme/font/mode setters lacked equality guards, `applyGrid()` rendered synchronously on every `sharedGrid` change, and `setRenderingActive(false)` stopped cursor blink but left `flingRunnable` running.
  - `apps/mobile/src/features/terminal/NativeTerminalSurface.tsx`: re-created `buildGhosttyThemeConfig(theme)`, inline `onCapture`, and inline `style` on every streaming output render.
  - `packages/client-runtime/src/goat2/terminalMethods.ts` & `packages/client-runtime/src/state/terminalSession.ts`: `subscribe_terminal` never sent `after: { epoch, position }` on `resume: true`, emitted an empty `snapshot` before live frames, discarded `terminal_resume`, and stripped optional T3 `programState` and `leads` fields.
  - `apps/mobile/src/features/workspace/ThreadsTerminalsView.tsx`: rendered a flat machine list without a connected-machines header, `+ New terminal` button when terminals existed, or status filter chips.

## Decisions

1. **Pure-Swift convergence tracker (`TerminalResizeConvergence.swift`)**: Bounded `CADisplayLink` convergence (`minSettleSeconds = 0.35s` continuous layer pixel-size match, hard ceiling `maxDeadlineSeconds = 1.0s` from burst start), driven through a weak `ConvergenceDisplayLinkProxy` to guarantee zero retain cycles. Pauses and invalidates immediately when occluded, hidden, off-window, or backgrounded so idle/background Metal work stays strictly `0`.
2. **Serialized IME flush across the RN bridge**: `GoatTerminalView.flushInputComposition(emit: false)` returns the uncommitted IME delta `String` synchronously on `.main` via Expo `AsyncFunction("flushComposition").runOnQueue(.main)`. `NativeTerminalSurface` invokes `view.flushComposition()` preserving the native view receiver (`this.nativeTag`), and `ThreadTerminalRouteScreen` serializes every sticky toolbar action, modifier arm, paste, and compose payload behind `runSerializedAction`, capturing a target token synchronously before scheduling and rechecking after every `await`. If `flushComposition()` rejects, the action aborts cleanly rather than racing ahead of an unflushed syllable.
3. **Wi-Fi↔cellular / wake recovery & output continuity**:
   - `terminalMethods.ts` caches the last host `TerminalCursor` (`{ epoch, position }`) per `(environmentId, threadId, hostTerminalId)` across wire reconnects (bounded LRU map of 256 entries; cleared on exit, restart, or close).
   - On `resume: true`, `subscribe_terminal` sends `after: { epoch, position }` and emits a non-destructive `activity` frame instead of an empty `snapshot`, so a matching `terminal_resume { resumed: true }` + delta `terminal_output` appends seamlessly onto existing output (`"hi"` + `" again"` → `"hi again"`). A host-initiated `reset: true` or `gap: true` still resets and replays cleanly.
   - `TerminalPendingInputQueue` (`terminalSession.ts`) enforces strict single-flight FIFO draining (bounded 64 entries / 16 KiB). Entries are dequeued before awaiting `write()`, so any write whose network outcome is ambiguous is never automatically re-sent; `hold()` during an outstanding write never allows concurrent `flush()` overlap.
   - `useTerminalWakeReconnect` (`use-terminal-session.ts`) holds input across wake nudges and transient disconnects (`!isEnvironmentReady`) without wiping queued input, flushes only after confirmed continuity (`resumeConfirmedVersion` / same `hostTerminalId` + `cursorEpoch`), and immediately clears queued input on confirmed exit, restart, host PTY replacement, or cursor epoch change (`epoch 7 -> 8`).
4. **Battery & idle hygiene**:
   - iOS `CADisplayLink` convergence stops immediately on occlusion/background/teardown (`0` background Metal draws).
   - The 2-second wake-detector timer (`TERMINAL_WAKE_POLL_INTERVAL_MS = 2_000`) clears its `setInterval` immediately when `AppState` enters `"background"` or `"inactive"`, and restarts only on `"active"` (`0` background JS timers; verified with fake-timer unit test in `use-terminal-session.test.tsx`).
   - Android `TerminalCanvasView.setRenderingActive(false)` cancels both `cursorBlink` and `flingRunnable` (`scroller.forceFinished(true)`).
5. **OSC 7501 `programState` & T3 `#6037` alignment**:
   - `terminalMethods.ts` and `terminalSession.ts` forward optional `programState` (`idle | working | done | blocked | error`, `blockedKind`, `title`, `message`, `progress`, `revision`) and `terminal_resized.leads?: boolean` cleanly while staying 100% backward-compatible with older hosts.
   - `threadsTerminalsModel.ts` maps `programState.state === "blocked"` (or `needsYou === true`) to the `"Needs you"` filter chip and status badge (`--color-focus` dot per `DESIGN.md` `FE-COLOR-RESTRAINT-01`), `"working"` / running subprocesses to `"Running"`, and `"error"` / `"exited"` to `"Exited"`.
   - Note: `ThreadsTerminalsView` automatically surfaces live `programState` on `TerminalSummary` once the host/roster metadata stream emits `programState` (wired by T3 `#6037` on `origin/goat2`).
6. **File-disjoint scope**: Strictly zero edits to `apps/mobile/modules/goat-thread-feed/**`, `apps/mobile/src/features/threads/ThreadFeed*`, `apps/mobile/src/App.tsx`, `apps/mobile/src/deferredAppRoot.tsx`, `apps/mobile/modules/goat-pen-rs/**`, or `apps/mobile/src/connection/**`.

## Active Branches / SHAs

| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `feat/mobile-terminal-native-ux-t4` | Lane T4 | Mobile native terminal perf, iOS resize convergence, wake cursor resume, standalone mobile terminal UX | `c695e509eeb8` + CI fix commit (2026-12-14) |

## Verification Proofs

- **iOS pure-Swift unit tests** (`apps/mobile/modules/goat-terminal/scripts/test-ios-input-mirror.sh`): PASS (`TerminalTextInputMirror` incl. Korean/CJK `flush`, `TerminalSurfaceVisibility`, `TerminalHardwareKeyMap`, `TerminalResizeConvergence` min settle `0.35s`, strict `1.0s` burst deadline, occlusion pause/resume, cancel).
- **Client-runtime terminal tests** (`pnpm --filter @goat2/client-runtime test src/goat2/terminalMethods.test.ts src/state/terminalSession.test.ts src/state/terminal.test.ts`): PASS (3 files, 44/44 tests, including `after: { epoch, position }` cursor resume preserving output `'hi' + ' again' -> 'hi again'`, `terminal_resume`, T3 `programState` preserved across reset & `leads`, single-flight FIFO overlap protection, host PTY replacement & epoch invalidation).
- **Mobile unit, component, i18n, color, Hermes & React Compiler tests**:
  - `pnpm --filter @goat/mobile test modules/goat-terminal/android-rendering.test.ts src/state/use-terminal-session.test.tsx src/features/terminal/ src/features/workspace/threadsTerminalsModel.test.ts src/features/workspace/ThreadsTerminalsView.test.tsx src/i18n/catalogs.test.ts src/colorClassCoverage.test.ts src/hermesRuntimeSafety.test.ts`: PASS (23 files, 134/134 tests; 18 new i18n keys synced across all 9 locales; `0` background timers verified).
  - `pnpm --filter @goat/mobile test src/reactCompilerCoverage.test.ts`: PASS (2029/2029 passed, 0 bailouts).
- **Workspace static gates**:
  - `pnpm -r typecheck`: PASS across all workspace packages.
  - `pnpm check:ratchets`: PASS (0 regressions; `ThreadTerminalRouteScreen.tsx` kept at 987 lines `< 1000`; `frontend-layer-violations: 0 / 0`).
  - `pnpm check:i18n`: PASS (0 missing keys, 0 problems).
  - `node scripts/check-discipline.ts deb3338fc8a7 HEAD`: PASS (`discipline: 0 finding(s)`).
- **Cross-model C-Gate review** (`codex / gpt-6.3-astra`, `reasoningEffort: high`):
  - Round 1: `NEEDS_FIX` (0 P0, 4 P1, 6 P2) -> all 4 P1s and 6 P2s addressed with regression tests.
  - Round 2: `NEEDS_FIX` (0 P0, 4 P1, 2 P2) -> all 4 P1s (resume empty-snapshot wipe, `terminal_resume` + `cursorEpoch` confirmed continuity + transient offline hold, pre-await target token capture, receiver-bound `view.flushComposition()`) and 2 P2s (preserve `programState` across reset snapshot, append `compose`/`browse` after `TERMINAL_NAVIGATION_KEYS`) addressed and proven with dedicated regression tests.
- **iOS Release Hermes Simulator E2E (`GOAT Dev iPhone`)**: PASS (Release `GOAT2Dev.app` built with `GOAT_MOBILE_REQUIRE_CLIENT_CORE=1`, paired to an isolated scratch seeded GOAT Dev host via `scripts/mobile-paired-e2e.ts`, driven end-to-end with GOAT Phone Use `screen.phone()`):
  - Verified zero splash/Hermes crash on launch and pairing completion.
  - Verified populated `ThreadsTerminalsView`: connected machine header (`+ New terminal` CTA), 44px status filter chips (`All` / `Needs you` / `Running` / `Exited`), and machine-grouped live terminal card (`Running`).
  - Caught and fixed a real iOS `formSheet` keyboard-avoidance layout bug in `TerminalComposeSheet.tsx` where `flex: 1` pushed the `Paste` / `Send & Enter` footer behind the iOS keyboard; changed the multi-line input to a fixed scrollable `168pt` height so `Paste` and `Send & Enter` sit cleanly above the keyboard on all iPhone sizes, rebuilt Release Hermes, and verified live.
  - Verified live Compose sheet -> `Send & Enter` bracketed paste execution (`ls -la && uname -a`) rendering cleanly on the native Metal `libghostty` surface across keyboard show/hide transitions with zero dropped/blank frames.
  - Verified Read-only Browse Mode toggle: soft keyboard dismissed cleanly, Metal surface converged with zero blank frame, and recessed Browse mode bar (`Browse mode · Scroll and inspect without typing`, `Attach output`, `Type`) rendered over populated terminal output.
  - Real simulator screenshots uploaded to the PR via `scripts/pr-evidence-upload.sh` from the final pushed head SHA; `GOAT Dev iPhone` shut down cleanly by UDID after capture.
- **CI fix follow-up (`PR Mobile (opt-in) (1-of-2)` on `c695e50`)**:
  - `apps/mobile/src/freezeGuard.test.ts`: added `"goat-terminal/android view-async-main flushComposition"` and `"goat-terminal/ios view-async-main flushComposition"` to `REVIEWED_NATIVE_ENTRIES` (constant-time in-memory IME composition flush on main, zero I/O or blocking locks). Verified PASS (`4/4`).
  - `apps/mobile/src/features/threads/ThreadRouteScreen.resolved-creation.test.tsx`: reproduced locally (`ReferenceError: __DEV__ is not defined` inside `expo`). Root cause: moving `useTerminalAccess`/`readLiveTerminalSessions` into `terminalRouteHelpers.ts` pulled `state/session` -> `expo-crypto` -> `expo` transitively into `ThreadRouteScreen.tsx` (which imports pure `firstRouteParam`). Fixed by keeping `terminalRouteHelpers.ts` 100% pure and moving session helpers into `apps/mobile/src/features/terminal/terminalRouteSession.ts` (imported only by `ThreadTerminalRouteScreen.tsx`). Verified PASS locally.
  - `apps/mobile/src/features/goat-bot/MobileBotLibrary.test.tsx`: passed `23/23` locally (no overlap with Lane T4 files; CI runner flake).
  - **Web entry bundle check (`apps/web/scripts/check-entry-bundle.mjs`)**: moved mobile-only `createTerminalWakeDetector` and `createTerminalPendingInputQueue` out of shared `packages/client-runtime/src/state/terminalSession.ts` into `apps/mobile/src/state/terminalWakeRecovery.ts` (`terminalWakeRecovery.test.ts`, 5/5 PASS) and compacted `terminalSession.ts` continuity helpers, cutting T4's gzip delta in `first-frame JS (threads with a terminal drawer)` to `+789 B` (`2,961,649 B` vs `origin/goat2` `344f96a0a0f`). Measured `origin/goat2` `344f96a0a0f` (`#6032`) directly with zero T4 changes: **`2,960,860 B / 2,960,000 B gzip` (+860 B already over budget on base `origin/goat2`)**. Kept T4 strictly file-disjoint (zero edits to `apps/web/**` or budget ceiling).

### NOT RUN

- `NOT RUN: real-device cellular handoff (Wi-Fi <-> 5G physical iPhone/Android field roaming)` — covered by unit/wire/hook tests simulating clock-jump wake, transient offline hold, and `after: { epoch, position }` cursor resume; physical carrier handoff requires field device testing.
- `NOT RUN: long-duration battery profiling (Instruments Energy Log / Android Battery Historian)` — static/unit verification confirms `0` background Metal draws (`CADisplayLink` invalidated on occlusion/background) and `0` background JS timers (`setInterval` cleared on `AppState` background/inactive).
- `NOT RUN: Android Gradle JVM tests / Android emulator E2E` — Android builds run on the Linux build host, not this macOS workstation; Kotlin source invariants are verified via `apps/mobile/modules/goat-terminal/android-rendering.test.ts`.
- `NOT RUN: GitHub Actions CI (ci:mobile / ci:web)` — queued upon PR creation; coordinator owns merge gate.

## Open Gaps

- Follow-up (non-blocking): once T3 `#6037` is merged into the PR base or this PR lands on `goat2`, `watchTerminal` / terminal roster metadata will automatically populate `programState` on `TerminalSummary` rows in `ThreadsTerminalsView` without further mobile UI changes.
