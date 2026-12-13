# Mobile Thread & GOAT Bot Screen Transition Animations & Perceived-Latency Polish

## Goal

Eliminate jarring blank frames and abrupt loading snaps when navigating across mobile routes — especially from **Threads** and **GOAT Bot** into detail and sub-screens (thread detail, bot hub/tasks/channels/approvals, files, diffs/review, preview, terminal, notes, decisions) — using GPU-composited Reanimated UI-thread motion (`opacity` + `translateY <= 8px`), theme-matched native-stack surfaces, matched-geometry skeletons with clean crossfade teardown, idle detail-route module warmup, and full `useReducedMotion()` compliance, while preserving 100% of NAV-01 tap-to-paint budgets, `startupModuleGraph`, `reactCompilerCoverage`, `colorClassCoverage`, and `hermesRuntimeSafety`.

## Baseline & Audit Evidence

- **Baseline commit:** `12d3a8cefa` (`origin/goat2`, 2026-12-13)
- **Work class:** **C3** (crosses shared navigation shell `Stack.tsx`, `deferred-route-screens.ts`, `features/layout/*`, new `components/motion/*` primitives, and minimal entry-shell adoption across `threads`, `goat-bot`, and detail sub-screens; zero Rust, zero web/desktop, zero i18n, zero `WorkspaceMuseDock*` edits).
- **Audit findings (inferred from reading code at `12d3a8cefa`):**
  1. **Native stack surface & transition gaps (`apps/mobile/src/Stack.tsx:1043-1061`, `apps/mobile/src/native/createV5StackNavigator.ios.tsx:263-268`, `apps/mobile/src/lib/android-workspace-navigation.ts:71-76`):**
     - `AdaptiveRootStack` only sets `animation` on Android split-view routes (`"none"` for `Thread`, `PullRequest`, `GoatBot`) and returns `{}` on iOS and non-split Android routes.
     - Neither iOS nor Android supplies a theme-matched `contentStyle: { backgroundColor }` from semantic Uniwind tokens (`--color-screen` / `--color-sheet`) at the navigator level (only `Home` explicitly sets `contentStyle: { backgroundColor: "transparent" }` at `Stack.tsx:555`). `V5CardStackView` already forwards `options.contentStyle?.backgroundColor` into `NativeColumnContent` (`createV5StackNavigator.ios.tsx:264`), so passing matched background tokens eliminates light/dark push-pop flashes on frame 0.
     - On Android non-split pushes, leaving `animation` unset falls back to stock activity fade instead of a crisp directional push (`ios_from_right`, `220ms`) or modal rise (`fade_from_bottom`, `200ms`), and does not degrade to `"fade"` (`120ms`) when `useReducedMotion()` is enabled.
     - On iOS, native UIKit `default` push transitions already respect system Reduce Motion AND preserve interactive edge-swipe back; we must NOT override iOS push `animation` to `"fade"` (which breaks interactive swipe-back) and must NOT set `fullScreenGestureEnabled: true` (which steals horizontal pans from diffs, code, and terminal).
  2. **Legacy JS-thread shimmer & abrupt skeleton-to-content swaps:**
     - `apps/mobile/src/components/ui/ShimmerSkeleton.tsx:12-43` uses legacy `react-native` `Animated.Value` + `Animated.loop`.
     - `apps/mobile/src/features/threads/ThreadScreenHost.tsx:128-140` hard-swaps `fallback` (`ThreadHydratingShell`) to `<ThreadDetailScreen>` in a single frame with no crossfade.
     - `apps/mobile/src/features/threads/ThreadFeedPlaceholder.tsx:44-52` shows a bare `AppActivityIndicator` while tail messages hydrate.
     - `apps/mobile/src/features/goat-bot/GoatBotRouteScreen.tsx:148-155` shows bare `"Loading…"` text on an empty screen while a member bot resolves.
     - `apps/mobile/src/features/goat-bot/GoatBotEmptyChat.tsx:55-66` shows only centered shimmer text while bot history loads.
     - `apps/mobile/src/features/goat-bot/MobileBotWork.tsx:634-638` shows 3 static un-animated grey bars while bot tasks load.
     - Detail sub-screens (`FilePreviewFeedback.tsx:7-22`, `ReviewSheet.tsx:896-905`, `ThreadTerminalRouteScreen.tsx:183-185,703-705`, `NotesRouteScreen.tsx:144-148`, `NoteRouteScreen.tsx:700-703`, `DecisionsRouteScreen.tsx:151-155`) display bare spinners or plain `"Loading…"` lines on empty backgrounds before data resolves.
  3. **Deferred detail-route cold evaluation (`apps/mobile/src/deferred-route-screens.ts:440-450`):**
     - Only `Thread` and `GoatBot` are warmed in idle time (`preloadConversationRouteScreen`). Opening Files, Diff/Review, Terminal, Notes, Decisions, or Preview from inside a Thread or GOAT Bot still evaluates their deferred module graphs synchronously on first tap.
  4. **Guardrail & budget constraints observed:**
     - `apps/mobile/src/startupModuleGraph.test.ts` forbids static startup imports of deferred routes (`ThreadRouteScreen`, `GoatBotRouteScreen`, `ThreadTerminalRouteScreen`, `PullRequestRouteScreen`, `ReviewCommentComposerSheet`, `DevicePreviewRouteScreen`, `react-native-webview`, etc.).
     - `apps/mobile/src/reactCompilerCoverage.test.ts` requires **zero** React Compiler bailouts (`KNOWN_BAILOUTS = {}`) across all `apps/mobile/src/**/*.ts(x)`.
     - `apps/mobile/src/colorClassCoverage.test.ts` enforces semantic color classes only, zero raw hex/rgba literals, zero `border-[lr]-` side accents, zero `<LinearGradient>`, `>= 12px` font floor, zero `sparkles`, zero em-dash (`—`) in UI string literals/JSX text.
     - `apps/mobile/src/hermesRuntimeSafety.test.ts` enforces zero Hermes-missing APIs and zero dynamic `import("react-native")`.
     - `apps/mobile/src/features/threads/ThreadScreenHost.test.tsx` enforces render isolation: header-only updates must NOT re-render `<ThreadDetailScreen>` (`screen.renders === 1`).

## Architecture & Decisions

1. **Stack transition preset & surface matching (`apps/mobile/src/features/layout/stackTransitionOptions.ts` + `apps/mobile/src/Stack.tsx`):**
   - Pure helper `buildRootStackScreenOptions({ routeName, platform, usesSplitView, reducedMotion, screenBackgroundColor, sheetBackgroundColor })`:
     - Returns `contentStyle: { backgroundColor }` matched to the route's surface token (`--color-screen` for screen-canvas routes, `--color-sheet` for sheet/notes/decisions/files/review routes, omitted/`"transparent"` for `Home` so its workspace backdrop stays intact).
     - Preserves `gestureEnabled: true` on normal push routes (screen-level `gestureEnabled: false` on `ThreadDevicePreview`, `ThreadBrowserPreview`, `ThreadMcpApp` overrides navigator-level defaults).
     - On Android: keeps `"none"` for split-view workspace destinations (`Thread`, `PullRequest`, `GoatBot`) and `Settings`; uses `"fade"` (`120ms`) when `reducedMotion` is enabled; uses `"fade_from_bottom"` (`200ms`) for `fullScreenModal` routes; uses `"ios_from_right"` (`220ms`) for standard push routes.
     - On iOS: keeps native UIKit `default` push curve (native interactive swipe-back + OS Reduce Motion support) while injecting matched `contentStyle` so zero white/black flash appears in Light or Dark mode.
2. **Idle detail-route warmup (`apps/mobile/src/deferred-route-screens.ts` + `apps/mobile/src/features/layout/useDetailRoutePreload.ts`):**
   - Export `preloadDetailRouteGroup(group: "thread" | "goat-bot")` using lazy `require()` inside functions (keeps cold startup graph 100% unchanged).
   - `useDetailRoutePreload(group)` schedules one-shot idle warmup via `requestIdleCallback` (with safe fallback no-op if unavailable and idempotent deduplication + test reset seam) when `Thread` or `GoatBot` mounts.
3. **GPU-composited Reanimated motion primitives (`apps/mobile/src/components/motion/`):**
   - `motionTokens.ts`: Single source of truth for timing & curve tokens (`180ms` ease-out `Easing.bezier(0.22, 1, 0.36, 1)`, `<= 6px` `translateY`, `90ms` reduced-motion opacity-only crossfade, `24ms` stagger step capped at `96ms`, `1200ms` calm shimmer pulse, critically damped spring with `overshootClamping: true`). Zero `shadow*`/`elevation` animations; `transform` + `opacity` only.
   - `PerceivedLatencySkeleton.tsx`: Reanimated UI-thread `MotionShimmerBar` (`useSharedValue` + `withRepeat` + `cancelAnimation` cleanup) gated by `!useReducedMotion() && useAppActive() && shimmerActiveContext`. Includes matched-geometry variants: `"conversation"`, `"bot-hub"`, `"file-tree"`, `"code-file"`, `"terminal"`, `"notes"`, `"decisions"`, `"preview"`. Uses semantic Uniwind tokens only (`bg-grouped-card`, `bg-card`, `bg-user-bubble`, `border-border`).
   - `ScreenContentReveal.tsx`: Optimistic chrome + smooth skeleton-to-content crossfade:
     - When `loading === false` on initial mount and `revealOnMount` is `false` (default): renders live children immediately at `opacity: 1, translateY: 0` with zero delay (protects NAV-01 cached tap-to-paint budgets and keeps `ThreadScreenHost` render isolation intact!).
     - When `loading === true`: renders matched-geometry `skeleton` immediately at `opacity: 1`.
     - On `loading: true -> false`: mounts live content animating `opacity: 0 -> 1` + `translateY: 6 -> 0` (`180ms` ease-out; `90ms` opacity-only `translateY: 0` under `useReducedMotion()`), while fading the exiting skeleton overlay out (`140ms`, `pointerEvents="none"`, wrapped in `<MotionShimmerActiveContext value={false}>` so shimmer loops cancel on frame 0!) and unmounting the overlay completely once finished (`cancelAnimation` + cleanup on unmount).
   - `StaggeredSectionReveal.tsx`: Subtle `opacity` + `translateY <= 6px` section entrance with capped delay (`<= 96ms`), instant/opacity-only under `useReducedMotion()`, never used on virtualized chat feed rows.
4. **Minimal 1-to-5-line adoption at top-level screen entry points (disjoint from Lanes 1, 3, 6 and NO_REPLY logic):**
   - `apps/mobile/src/Stack.tsx`: wire `buildRootStackScreenOptions` in `AdaptiveRootStack`.
   - `apps/mobile/src/deferred-route-screens.ts`: add `preloadDetailRouteGroup`.
   - `apps/mobile/src/features/threads/ThreadRouteScreen.tsx`: call `useDetailRoutePreload("thread")`.
   - `apps/mobile/src/features/threads/ThreadScreenHost.tsx`: wrap `fallback` -> `<ThreadDetailScreen>` transition in `<ScreenContentReveal>` (keeping header separate so header-only updates never re-render `<ThreadDetailScreen>`).
   - `apps/mobile/src/features/threads/ThreadFeedPlaceholder.tsx`: render `<PerceivedLatencySkeleton variant="conversation" />` when `props.loading` is true.
   - `apps/mobile/src/features/goat-bot/GoatBotRouteScreen.tsx`: call `useDetailRoutePreload("goat-bot")` and show `<PerceivedLatencySkeleton variant="conversation" />` while a member bot resolves (no copy rewrite, zero touch to `useGoatBotReplyText.ts` / `NO_REPLY`).
   - `apps/mobile/src/features/goat-bot/GoatBotEmptyChat.tsx`: add `<PerceivedLatencySkeleton variant="conversation" />` in the `historyLoading` branch while preserving `accessibilityRole="progressbar"`, `accessibilityLabel`, and `GoatBotShimmerText`.
   - `apps/mobile/src/features/goat-bot/MobileBotWork.tsx`: swap the 3 static grey boxes in `tasks-loading` for `<PerceivedLatencySkeleton variant="bot-hub" />`.
   - `apps/mobile/src/features/files/FilePreviewFeedback.tsx` & `apps/mobile/src/features/files/ThreadFilesRouteScreen.tsx`: show `<PerceivedLatencySkeleton variant="code-file" />` / `<ScreenContentReveal>` for file/tree loading states.
   - `apps/mobile/src/features/review/ReviewSheet.tsx`: show `<PerceivedLatencySkeleton variant="code-file" />` in the `Loading diff…` branch (preserving copy).
   - `apps/mobile/src/features/terminal/ThreadTerminalRouteScreen.tsx`: show `<PerceivedLatencySkeleton variant="terminal" />` while connecting/bootstrapping terminal.
   - `apps/mobile/src/features/notes/NotesRouteScreen.tsx` & `NoteRouteScreen.tsx`: wrap loading states with `<ScreenContentReveal>` + `<PerceivedLatencySkeleton variant="notes" />` (preserving all existing copy/empty/offline states).
   - `apps/mobile/src/features/decisions/DecisionsRouteScreen.tsx`: wrap initial loading state (`current === null && (state.loadingRefs.length > 0 || loadingHandoff)`) with `<PerceivedLatencySkeleton variant="decisions" />` (preserving existing status copy).

## Dual A-Gate Review & Plan Revisions (2026-12-13)

Both independent A-Gate reviewers (`codex / anthropic/claude-opus-5-5` in `thr_cde85ece2afbfd2ba89bad3233b3ba28` and `antigravity / gemini-4-neon` in `thr_e9592dedcbb98faaa2d7c344d5cd8a15`) converged on three blocking P0/P1 architectural flaws. All three are resolved before Phase B:

1. **No dual-editor overlay in `ThreadScreenHost` (Opus P1 #1 / Neon P0 #1):**
   - `ThreadHydratingShell` (`thread-route-fallback.tsx`) mounts a live `<TextInput>` composer + outbox queue, `NewTaskDraftScreen` mounts a fallback with `KeyboardStickyView` + `ComposerEditor`, and `ThreadUnavailableScreen` also publishes via `ThreadScreenFallback`.
   - **Revision:** Never retain a fading `fallback` overlay over `<ThreadDetailScreen>`. Add an explicit `hydrating?: boolean` prop to `ThreadScreenFallback` (set `true` only by `ThreadHydratingShell`, never by `ThreadUnavailableScreen` or `NewTaskDraftScreen`). On `hydrating fallback -> ThreadDetailScreen`, unmount `fallback` immediately and apply a subtle opacity-only GPU reveal (`180ms` ease-out, `90ms` under Reduce Motion) to the `<ThreadDetailScreen>` wrapper while keeping `<ThreadDetailScreen>` at a stable tree position (zero remounts, zero delay on cached or draft->live handoff, `ThreadScreenHost.test.tsx` `screen.renders === 1` preserved + new fallback->props test).
2. **Presentation-aware `buildRootStackScreenOptions` without breaking iOS glass sheets or Android `formSheet`s (Opus P1 #2 / Neon P0 #2):**
   - `modalEnvelopeOptions` forwards `contentStyle` onto iOS `formSheet`s (making Liquid Glass sheets opaque), iOS `NativeColumnContent` already paints `bg-screen` when `contentStyle` is `undefined`, Android `formSheet`s must not inherit horizontal push animations or opaque backgrounds over `sheetCornerRadius: 28`, and `animationDuration` is iOS-only.
   - **Revision:** Derive each route's `presentation` (`"card" | "formSheet" | "fullScreenModal"`) from `RootStackConfig.config.screens`.
     - **iOS:** Omit `contentStyle` on `Home`, `formSheet`, `fullScreenModal`, and `bg-screen` cards (native `NativeColumnContent` already uses `bg-screen`). Pass `contentStyle: { backgroundColor: sheetBackgroundColor }` ONLY on iOS `card` routes that render `bg-sheet` surfaces (`Notes`, `Note`, `Decisions`, `ThreadFiles`, `ThreadFile`, `ThreadReview`), and forward `options.contentStyle?.backgroundColor` in `ColumnScreen` (`createWorkspaceStackNavigator.ios.tsx`) for non-primary columns so split view matches. Leave iOS `animation` `undefined` (native UIKit default preserves interactive swipe-back and OS Reduce Motion).
     - **Android:** Omit `animation` and `contentStyle` for `Home` and `formSheet` routes. Keep `"none"` for split-view `Thread`/`PullRequest`/`GoatBot` (and leave `Settings`'s screen-level `"none"` untouched). Apply `animation: reducedMotion ? "fade" : "slide_from_right"` on Android `card` push routes and `reducedMotion ? "fade" : "fade_from_bottom"` on `fullScreenModal` routes, with matched `contentStyle` (`--color-screen` / `--color-sheet`) on `card` routes only. Never pass iOS-only `animationDuration` on Android.
3. **WebView-free, lazy-native-free idle detail preloading (Opus P1 #3 / Neon P0 #3):**
   - `ThreadFilesRouteScreen`, `NoteRouteScreen`, `BrowserPreviewRouteScreen`, and `DevicePreviewRouteScreen` statically import `react-native-webview` and/or `expo-video`.
   - **Revision:** Exclude Files, Note, BrowserPreview, and DevicePreview from idle preloading. Limit `preloadDetailRouteGroup` strictly to verified lightweight detail routes (`ReviewSheet`, `ThreadTerminalRouteScreen`, `NotesRouteScreen`, `DecisionsRouteScreen`), wrap every idle loader in `try/catch` (matching `useSelectWorkspaceDetail.ts`), and add a static AST module-graph test asserting zero transitive reach to `react-native-webview`, `expo-video`, or any `LAZY_NATIVE_PACKAGES`.
4. **P2 refinements folded in:**
   - Gate perf budgets on **NAV-02, NAV-03, NAV-04** (`routeInventory.ts:131-139`) in addition to NAV-01.
   - Build `useMotionReduced()` combining synchronous `useReducedMotion()` on frame 0 with live `AccessibilityInfo.addEventListener("reduceMotionChanged", ...)` updates + `ReduceMotion.System` on all Reanimated calls.
   - Keep `ThreadFeedPlaceholder` within its `max-w-[320px]` centered card with `title`, `detail`, and `progressbar` label intact, and keep `"Loading…"` / `"This bot isn't available."` visible in `GoatBotRouteScreen`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/b53fedb9` | Polish-L2 | Mobile Thread & GOAT Bot transition animations & perceived-latency polish | base `12d3a8cefa`, merged `origin/goat2` `a85b3151df` (2026-12-13) |

## Verification Proofs

- Fresh runs on current code:
  - `LC_ALL=C vp env exec --node 26.12.1 --package-manager pnpm@12.14.0 -- pnpm --filter @goat/mobile test` (full suite on `e9a57b5d60`) -> `1,084/1,084` test files passed, `10,055` passed, `1` pre-existing skipped, `0` failed.
  - Guard & focused suites + P2 polish rerun (updated on final head commit below).
  - `pnpm -r typecheck` -> exit 0 across all 22 workspace packages.
  - `pnpm lint:oxlint` -> `0 warnings, 0 errors` across 12,316 files.
  - `pnpm check:ratchets` -> exit 0 (`frontend-layer-violations: 0 / 0`).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`.
- Dual C-Gate Reviews:
  - `codex / anthropic/claude-opus-5-5` (`thr_155bfd65313177f9ffdd7857d48ad8fe`): **APPROVE** (0 P0/P1; 5 P2 notes; folded in `opacityOnly` transform omission, safe theme token guard, and iOS+Android/require graph walker).
  - `codex / gpt-6.1-terra` xhigh (`thr_4ccd688ca2ec6d3c421d37bcaba6a245`, fallback during temporary Antigravity quota window): confirmed merge-base diff is strictly mobile + devlog; folded in shared live `AccessibilityInfo` state in `useMotionReduced.ts` and merged latest `origin/goat2` (`a85b3151df`).
  - Re-running `antigravity / gemini-4-neon` C-Gate check on final merged head after quota reset.
- `NOT RUN:` Release Hermes iOS Simulator proof and Light/Dark UI screenshot capture (owned by coordinator via `thr_9e715430` per Lane Packet handoff; PR opened Ready with 0 `ci:*` labels and `authority.merge = false`).

## Open Gaps

1. Final verification run + `antigravity / gemini-4-neon` C-Gate confirmation on the final merged commit.
2. Push branch, open Ready PR against `goat2` (0 `ci:*` labels, do not merge), link via `pull_request.link`, watch Fast CI to green, and send `origin.report`.
