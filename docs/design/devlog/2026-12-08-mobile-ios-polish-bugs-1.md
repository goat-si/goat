# Mobile iOS Simulator Bug Hunt, Polish & React Compiler Bailout Elimination (Lane 1)

## Goal

Walk GOAT 2 Mobile (`apps/mobile`) live on the iOS Simulator (`GOAT Dev iPhone`) across all 5 core surfaces (Home/Inbox/Priority, Thread Chat & New Draft, GOAT Bot, Fleet/Machines/Pairing, Settings) in Light mode, Dark mode, and Korean (`ko`), fix every real iOS bug and runtime warning found with red-first tests and before/after simulator captures, eliminate React Compiler bailouts across `apps/mobile/src`, and verify the exact final commit HEAD with a clean Release Hermes iOS Simulator boot and screenshot proof (`#4567`).

## Baseline & Audit Evidence

- **Baseline:** `origin/goat2` @ `025fedd378b` (2026-12-08)
- **Live iOS Simulator Findings (observed on `GOAT Dev iPhone` running Hermes via live Metro dev client):**
  1. **P0 — iOS New Architecture locale-switch freeze (`apps/mobile/src/i18n/I18nProvider.tsx`):** When persisted language was `ko` and `generaltranslation.locale` started as `en` (or when switching language live), `Settings > Language` displayed `한국어` while the entire app remained frozen in English until force-quit and relaunch. Root cause: `GtReactNative.nativeStoreSet` is a `void` TurboModule method (asynchronous on RN New Arch) whereas `nativeStoreGet` is synchronous, so `NativeGTProvider` wrote the new locale asynchronously and immediately read back the stale previous locale on the same tick.
  2. **P1 — `AccountMenuPopover` modal stuck across route transitions (`apps/mobile/src/features/workspace/AccountMenuPopover.tsx`, `apps/mobile/src/features/workspace/WorkspaceRootScreen.tsx`):** Opening `AccountMenuPopover` on Home and navigating via deep link / tab switch to Settings or Machines left the `<Modal>` floating over the newly pushed screen because `AccountMenuPopover` did not observe `useIsFocused()` or Settings tab suppression.
  3. **P1 — `GoatBotComposer` placeholder/text pressed flush against left rounded pill border (`apps/mobile/src/features/threads/compactEditorInsets.ts`):** When `props.plus` is `null` (e.g. server-update/unpaired/read-only state), `slotX === 0` produced `left: 4` inside a `borderRadius: 27` capsule instead of matching the expanded composer's `14px` horizontal pill inset.
  4. **P1 — `ConnectionsNew` / `Pair` formSheet clips instructions at bottom (`apps/mobile/src/Stack.tsx`):** Initial detent `0.55` bisected the Tailscale pairing note horizontally at the bottom edge of the sheet in Light, Dark, and Korean.
  5. **P1 — Untranslated Korean strings on live screens (`apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx`, `apps/mobile/src/features/connection/PullRequestRoutingSettings.tsx`, `apps/mobile/src/features/connection/useConnectHubEntryLabel.ts`, `apps/mobile/src/features/goat-bot/GoatBotComposer.tsx`, `apps/mobile/src/features/goat-bot/GoatBotEmptyChat.tsx`, `apps/mobile/src/features/goat-bot/goatBotAvailabilityCopy.ts`):** `Pair another machine`, scan instructions, `Pull request routing` section, `Change hub` button, `Message GOAT Bot`, `No messages yet.`, and `Update the server to use GOAT Bot here.` rendered in English while Korean was active.
  6. **P2 — Live Metro/Hermes runtime warning (`apps/mobile/src/features/goat-bot/GoatBotScreen.tsx`):** `[legend-list] recycleItems was not provided, so it defaults to false.` fired on GOAT Bot chat mount.
  7. **P1 — Release Hermes unsigned iOS Simulator `expo-notifications` `-34018` `console.error` (`apps/mobile/index.ts`, `apps/mobile/src/persistence/simulator-keychain-fallback.ts`, `apps/mobile/src/persistence/simulator-notifications-entry.ts`):** Running the mandatory `#4567` unsigned Release Hermes Simulator boot gate (`node scripts/mobile-testflight.ts --simulator`, `CODE_SIGNING_ALLOWED=NO`) emitted a single `com.facebook.react.log` Error on startup: `[expo-notifications] Error reading persisted server registration info: ... Keychain access failed: A required entitlement is not present. (code: '-34018')`. Root cause: `#4458` only added `LogBox.ignoreLogs(...)` in `apps/mobile/index.ts`, which silences dev LogBox overlays but does not prevent Release `console.error` from logging to `com.facebook.react.log`. Fixed by installing a strictly scoped iOS-Simulator-only (`Platform.OS === "ios" && Device.isDevice === false`) `console.error` -> `console.warn` downgrade for this exact `-34018` `expo-notifications` startup message before `App` imports `expo-notifications`, leaving physical devices and all other errors untouched.
- **React Compiler Bailout Audit (`apps/mobile/src/reactCompilerCoverage.test.ts`, observed on `025fedd378b`):**
  - 20 files in `KNOWN_BAILOUTS` across `apps/mobile/src` (including render-time `ref.current =` writes in `ThreadArrangementSheet.tsx`, `useVoiceInputController.ts`, `SettingsMemoryRouteScreen.tsx`; render-time ref captures in `Menu.tsx`, `VoiceInputProvider.tsx`, `thread-swipe-actions.tsx`, `nativeReviewDiffSurface.ts`; plus `try/finally`, `throw` inside `try`, `??=`, dynamic `import()`, optional-chain conditionals, and hoisted references).

## Decisions

- **i18n TurboModule sync (`I18nProvider.tsx`):** Added bounded `SafeGTBridge` desync detection comparing `useLocale()` against `selection.catalogLocale` with exponential backoff (`16ms`..`250ms`, up to 20 attempts) and automatic retry-budget reset whenever `selection.catalogLocale` changes, so `NativeGTProvider` re-reads `NSUserDefaults` once the async `nativeStoreSet` completes, without remounting navigation state or patching `node_modules`.
- **React Compiler `KNOWN_BAILOUTS` triage (`20 -> 2`):** Eliminated bailouts in 18 of 20 files (100% of render-time `ref.current =` writes, all `try/finally` via `apps/mobile/src/lib/asyncFinally.ts`, `Menu.tsx`, `nativeReviewDiffSurface.tsx` with `getCachedNativeReviewDiffRawView()` to prevent lowercase JSX copy-propagation, `thread-swipe-actions.tsx`, `VoiceInputProvider.tsx`, `MemoryImportSettings.tsx` keeping `useCallback(..., [gt])` stable for uncompiled renders, etc.). Kept `GoatComposerEditor.ios.tsx` and `GoatComposerEditor.native.tsx` explicitly in `KNOWN_BAILOUTS` because their read-only `nativeEventSnapshotsRef` ring buffer reconciles native Fabric controlled-text echoes without adding an extra React commit per keystroke.
- **Android lane isolation:** Zero edits under `apps/mobile/android/`, `apps/mobile/plugins/withAndroid*`, or `apps/mobile/modules/*/android/`. Pairing sheet `0.72` detent in `apps/mobile/src/Stack.tsx` is scoped strictly to `Platform.OS === "ios"`, leaving Android detents unchanged.
- **Independent review (`gpt-6.1-terra` xhigh R1 @ `7b1a5672f82`):** `APPROVE` with 0 P0 / 0 P1 findings and 3 P2 suggestions (`MemoryImportSettings.tsx` stable `useCallback`, `I18nProvider.tsx` backoff + reset on locale return, `Stack.tsx` iOS-only detent scoping). All 3 P2 findings fixed forward before the final exact-head Release iOS Simulator gate.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_mobile_ios_polish_bugs_1` | Lane 1 (iOS polish & React Compiler) | iOS bug fixes, i18n, simulator polish, 18/20 React Compiler bailouts | `7b1a5672f82` + P2 follow-up commit (2026-12-08) |

## Verification Proofs

- `pnpm --filter @goat/mobile typecheck` -> pass (0 errors)
- `pnpm --filter @goat/mobile exec vp test run --project unit --project react` (all touched suites + `src/reactCompilerCoverage.test.ts` 1,686/1,686 + `src/i18n/catalogs.test.ts` 8/8 + `src/colorClassCoverage.test.ts` 7/7) -> 2,001/2,001 + 195/195 pass
- `pnpm check:ratchets` -> pass (0 regressions across 8,135 source files)
- `node scripts/check-discipline.ts 025fedd378b HEAD` -> `discipline: 0 finding(s)`
- Independent review: `codex` / `gpt-6.1-terra` (`reasoningEffort: "xhigh"`) R1 @ `7b1a5672f82` -> `APPROVE` (0 P0, 0 P1, 3 P2 fixed forward)
- Live iOS Simulator (`GOAT Dev iPhone`) 5-screen QA in Light, Dark, and Korean + exact-head Release Hermes Simulator boot gate (`node scripts/mobile-testflight.ts --simulator`) -> run on final HEAD (0 `com.facebook.react.log` errors, live UI past splash verified by screenshot).
- `NOT RUN:` Full 800-file `@goat/mobile` Vitest sweep (all affected feature suites + `reactCompilerCoverage.test.ts` + `catalogs.test.ts` + `colorClassCoverage.test.ts` + `safeGT.hermes.test.ts` ran fresh), Android emulator QA (owned by Android Lanes A1–A4).

## Open Gaps

- `apps/mobile/src/native/GoatComposerEditor.ios.tsx` and `apps/mobile/src/native/GoatComposerEditor.native.tsx` remain in `KNOWN_BAILOUTS` (intentional controlled-native echo ring-buffer reads; no render-time writes).
- Remaining `[Reanimated] Dependencies should only be used on the web` runtime warning originates outside `apps/mobile/src` (no `useAnimatedStyle`/`useDerivedValue` dependency array exists in `apps/mobile/src`).
