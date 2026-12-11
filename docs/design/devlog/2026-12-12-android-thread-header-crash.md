# 2026-12-12 — Android `ThreadHeader` P0 Crash Fix (`20261211.3`)

## Symptom
Users on Android release `0.1.0-beta.20261211.3` (built from `goat2` commit `853902ddd3c`), including Galaxy Z Fold8 in both folded (compact) and unfolded (split-view) states, crashed inside `ThreadHeader` when opening any thread.

## Root Cause
1. Commit `4809ad261f4` (`#5112`) enabled `gitControls.terminalButton` on every Android device via `usesOneTapTerminalButton(Platform)` (`platform.OS === "android"` — true both folded and unfolded) in `apps/mobile/src/features/threads/ThreadRouteScreen.tsx`.
2. `apps/mobile/src/features/threads/ThreadHeader.tsx` imported `{ terminalButtonActive, terminalButtonLabel }` from `"./ThreadGitControls"` and called them inside `androidHeaderActions` whenever `hasWorkspaceRoot && canOpenTerminal && terminalButton`.
3. Under Metro Android module resolution, `"./ThreadGitControls"` resolves to `apps/mobile/src/features/threads/ThreadGitControls.android.tsx`, which did not export `terminalButtonActive` or `terminalButtonLabel`. TypeScript and Vitest resolved `"./ThreadGitControls"` to `ThreadGitControls.tsx` (which did export them), so `typecheck` and unit tests missed the runtime crash.
4. Static AST scan of every non-test file under `apps/mobile/src/` across both Android and iOS Metro resolution orders confirmed these 2 static relative imports were the only broken platform-resolved runtime imports in `apps/mobile`.
5. Independent R8/ProGuard and secondary Android `ThreadHeader` audit across `apps/mobile/modules/*/android/`, `@expo/ui/jetpack-compose`, `expo-modules-core`, `@react-native-menu/menu`, and `react-native-screens` confirmed all JNI symbols (`GhosttyBridge`, `HighlightsNative`, `goatpen.aar`) and Expo `Module`/`ExpoView`/`Record`/`ComposeProps` classes are kept and no secondary R8 or `ThreadHeader` crash was found.

## Fix
- Moved `TerminalButton`, `terminalButtonActive`, and `terminalButtonLabel` into `apps/mobile/src/features/threads/ThreadGitControls.logic.ts`.
- Re-exported them from both `apps/mobile/src/features/threads/ThreadGitControls.tsx` and `apps/mobile/src/features/threads/ThreadGitControls.android.tsx` for Metro parity.
- Imported `terminalButtonActive` and `terminalButtonLabel` directly from `./ThreadGitControls.logic` in `apps/mobile/src/features/threads/ThreadHeader.tsx`.
- Added static invariant test `apps/mobile/src/platformExportsCoverage.test.ts` validating static relative ES runtime imports/re-exports under both Metro Android and Metro iOS resolution orders.
- Added `apps/mobile/src/features/threads/ThreadHeader.android.test.tsx` exercising `ThreadHeader` with `ThreadGitControls.android` and `useThreadHeaderOptions.android` in both folded (`usesSplitView: false`) and unfolded (`usesSplitView: true`) states.

## Verification
- RED before fix:
  - `pnpm --dir apps/mobile exec vp test run src/platformExportsCoverage.test.ts` failed with the exact 2 missing Android exports in `ThreadHeader.tsx` -> `ThreadGitControls.android.tsx`.
  - `pnpm --dir apps/mobile exec vp test run src/features/threads/ThreadHeader.android.test.tsx` failed at `ThreadHeader.tsx:151` (`terminalButtonLabel` missing on Android module).
- GREEN after fix:
  - `pnpm --dir apps/mobile exec vp test run src/platformExportsCoverage.test.ts src/features/threads/ThreadHeader.android.test.tsx src/features/threads/ThreadHeader.memory.test.tsx src/features/threads/ThreadGitControls.terminalButton.test.tsx src/features/threads/ThreadGitControls.logic.test.ts src/reactCompilerCoverage.test.ts src/colorClassCoverage.test.ts` — 7/7 files, 1,846/1,846 tests passed (0 React Compiler bailouts).
  - `pnpm --dir apps/mobile typecheck` — passed.
  - `pnpm run check:i18n` — passed.
  - `pnpm run check:ratchets` — passed.
  - `APP_VARIANT=production pnpm --dir apps/mobile exec expo export --platform android --output-dir ~/.cache/goat2/scratch/android-thread-header-bundle` — passed (`index-...hbc`, exit 0, React Compiler enabled, scratch folder cleaned).
  - `node scripts/check-discipline.ts origin/goat2 HEAD` — `discipline: 0 finding(s)`.
  - Independent C-Gate review: Codex `gpt-6.1-terra` (`high`) **APPROVE** on `e9eb98d20ba` (0 P0/P1; P2 Metro `.ts`/`.tsx` precedence, `export *` default exclusion, destructuring and devlog wording addressed in follow-up commit).
- `NOT RUN: physical Galaxy Z Fold4 smoke` — waiting for physical device connection / standalone Android release build from coordinator.
