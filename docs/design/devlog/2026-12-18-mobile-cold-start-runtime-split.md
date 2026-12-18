# Mobile cold start: <80ms splash, split runtime layers, and deferred boot imports

- **Base (`origin/goat/fb640289`, stacked on #6372)**: `7a27791648`
- **Class**: C3 (splash lifecycle, persisted preference mirror, Effect runtime layers, Keychain read caching, and mobile startup module graph)
- **Goal**: reduce mobile cold-start Time-To-Interactive without theme/locale flash, breaking iOS protected-data gating, retaining credentials across re-lock, or enabling Metro `inlineRequires`.

## Root causes (read at the base commit)

1. **Splash blocked past the 80ms guard**: `apps/mobile/src/features/home/home-launch-splash.ts:92` returned `false` whenever `preferencesReady` was false even after `FRAME_ZERO_SPLASH_GUARD_MS` (80ms) elapsed. `AppearancePreferencesProvider` derived `isReady` from `mobilePreferencesAtom`, which waited on the monolithic `Runtime.layer` (Keychain + SQLite open/migration + DPoP + ManagedRelay + Tracing + HTTP/WebSocket clients + cache stores).
2. **Monolithic `Runtime.layer` and repeated Keychain IPC**: `apps/mobile/src/lib/runtime.ts:32-49` constructed every persistence, cache, HTTP, WebSocket, DPoP, Tracing, and ManagedRelay layer in a single `ManagedRuntime`. Early boot consumers (`state/preferences.ts`, `state/client-cache-state.ts`, `persistence/imperative.ts`) paid the full runtime build cost, and `MobileSecureStorage` issued uncached Keychain reads on cold start.
3. **Heavy non-first-paint modules on the root import graph**:
   - `apps/mobile/src/state/entities.ts:33` statically imported `apps/mobile/src/native/ProjectChipIconImages.tsx`, pulling `react-native-svg` into the startup graph even though `App.tsx` deferred `ProjectChipIconRasterizer` past Frame 0.
   - `apps/mobile/src/features/voice-input/VoiceInputProvider.tsx:18,28-30,224` statically imported `native/voiceTranscription` (`@react-native-ai/apple` + `expo-file-system` on iOS), `voiceGrant.ts` (Keychain + `expo-file-system`), and `voiceEnvironment.ts`, and executed `getLocalVoiceTranscriber()` synchronously on every cold root mount.

## Changes (branch `feat/opt-16-mobile-cold-start`)

1. **<80ms splash hide & synchronous boot preferences mirror**:
   - Added `apps/mobile/src/persistence/boot-preferences-cache.ts` (`goat.boot-preferences.v1` in `hot-shell-store`, outside `HOT_SHELL_EVICTION_CANDIDATES_SQL` so trims never evict it) mirroring boot-critical theme, appearance, typography, `syncHostTheme`, and `language` fields with serialized async writes, reset-epoch fencing, and retry on failed flushes.
   - Updated `apps/mobile/src/persistence/mobile-preferences.ts` (`MobilePreferencesStore.loadWithStatus`) and `apps/mobile/src/state/preferences.ts` (`mobilePreferencesConfirmedAtom`) to propagate load authority so only confirmed reads/saves update the mirror and degraded SQLite failures with empty Keychain never overwrite a valid mirror or revert locale.
   - Updated `apps/mobile/src/features/settings/appearance/AppearancePreferencesProvider.tsx` (`isBootAppearanceReady`) and `apps/mobile/src/i18n/I18nProvider.tsx` (`useLanguagePreference`) to hydrate Frame 0 synchronously from the mirror with zero theme/locale flash while staying synchronized on every confirmed load or update.
   - Updated `apps/mobile/src/features/home/home-launch-splash.ts` and `apps/mobile/src/App.tsx` so `splashCanHide` hides immediately once either full preferences or the mirrored boot appearance is ready, and never blocks past `FRAME_ZERO_SPLASH_GUARD_MS` (80ms).
2. **Three-tier `Runtime.layer` split & fail-closed Keychain read cache**:
   - Split `apps/mobile/src/persistence/layer.ts` into `secureLayer`, `bootLayer`, and `cacheLayer`, and split `apps/mobile/src/lib/runtime.ts` into `secureRuntime`/`secureLayer` (Keychain-backed storage gated by `whenProtectedDataAvailable`), `bootRuntime`/`bootLayer` (adds single shared `MobileDatabase` + `MobilePreferencesStore`), and full `runtime`/`layer` (lazily adds `cacheLayer`, HTTP/WebSocket, Tracing, DPoP, and ManagedRelay on top of the shared `bootLayer`). All tier layers use `Effect.suspend(() => ...contextEffect)` and chained `Effect.ensuring` disposal.
   - Routed `state/preferences.ts`, `state/client-cache-state.ts`, and `persistence/imperative.ts` to `bootLayer`/`bootRuntime`/`secureRuntime`.
   - Added `apps/mobile/src/persistence/keychain-read-cache.ts` (concurrent in-flight read coalescing, write/delete/clear mutation fencing) and wired it into `MobileSecureStorage.layer` with a fail-closed non-credential allowlist (`goat.preferences`, `goat.preferences.fallback`, `goat.agent-awareness.device-id`, `goat.analytics.device-id`, `goat.recent-thread-shortcuts`). All credential, token, registration, and unknown keys coalesce in-flight reads only and are never retained across re-lock. Added `subscribeSecureStoreChange` / `invalidateSecureStoreReadCache` invalidation on writes, deletes, `nativeSecretStore` mutations (`try/finally`), and cloud `signOut()`, and preserved `pairingListeners` WeakMap identity via `MobileSecureStorage.isAppSecureStorage`.
3. **Deferred non-first-paint startup imports (Metro `inlineRequires` kept disabled)**:
   - Split pure state/atom registry into `apps/mobile/src/native/projectChipIconStore.ts` so `state/entities.ts` no longer imports `ProjectChipIconImages.tsx` (`react-native-svg`).
   - Extracted `apps/mobile/src/features/voice-input/VoiceAvailabilityObserver.tsx` loaded via a module-level `import()` loader in `VoiceInputProvider.tsx` (with failure reset for retry) when `useVoiceInputController` mounts, removing `voiceTranscription.ios.ts`, `@react-native-ai/apple`, `voiceGrant.ts`, and `voiceEnvironment.ts` from cold root mount.
   - Extended `apps/mobile/src/startupModuleGraph.test.ts` to lock `ProjectChipIconImages.tsx`, `voiceGrant.ts`, `voiceEnvironment.ts`, `VoiceAvailabilityObserver.tsx`, `voiceTranscription(.ios).ts`, `highlights.ts`, `expo-audio`, and `@react-native-ai/apple` out of app start while keeping `metro.config.js` untouched.

## Independent review (`gpt-6.3-astra`, `reasoningEffort: "high"`, default tier)

- **Round 1** on `cb6b593b54`: 0 P0 / 2 P1 + P2s, fixed in `1af390c26f`:
  - P1: `state/preferences.ts` degraded failed loads to `Success {}`, overwriting a valid boot mirror and reverting locale. Added `mobilePreferencesConfirmedAtom` provenance.
  - P1: `MobileSecureStorage` cached raw credential reads across iOS re-lock (`catalog-store.ts`). Restricted retained values to the fail-closed `CACHEABLE_NON_CREDENTIAL_KEYS` allowlist; all other keys coalesce in-flight only.
  - P2s fixed: mutation-window fencing in `keychain-read-cache.ts`, serialized retryable flushes with epoch fencing in `boot-preferences-cache.ts`, `Effect.suspend` live `contextEffect` and `Effect.ensuring` chained disposal in `lib/runtime.ts`, `try/finally` native secret invalidation, awaited cache invalidation in `mobileCloudSession.ts:signOut()`, and rejected lazy observer import retry in `VoiceInputProvider.tsx`.
- **Round 2** on `1af390c26f`: 0 P0 / 1 P1, fixed in `0392671318`:
  - P1: when SQLite failed and both Keychain fallback and legacy reads returned `null`, `MobilePreferencesStore.load` still returned `Success {}`, which `state/preferences.ts` treated as confirmed. Added `MobilePreferencesStore.loadWithStatus` returning `{ preferences, authoritative }`, guarded both mirror writers on authority, removed `goat.agent-awareness.registration` from the cache allowlist, and added real store -> atom -> provider integration tests (`bootPreferencesMirror.integration.test.tsx`, verified red-first on `1af390c26f`).
- **Round 2 fix verification** on `0392671318`: **APPROVE** (0 P0 / 0 P1 remaining).

## Verification (observed on `0392671318`)

- Fail-first proofs:
  - Initial 7 new/updated suites failed on base `7a27791648` (15 failed tests across splash hide, boot mirror, split runtime, keychain cache, voice cold mount, and startup module graph) and passed after implementation.
  - Round 1 P1/P2 regression tests failed on `cb6b593b54` (5 failed tests) and passed on `1af390c26f`.
  - Round 2 P1 real-store integration test (`bootPreferencesMirror.integration.test.tsx`) failed on `1af390c26f` (`expected true to be false` on `mobilePreferencesConfirmedAtom`) and passed on `0392671318`.
- `pnpm --filter @goat/mobile typecheck`: exit 0 (`tsc --noEmit`).
- `pnpm lint:oxlint`: exit 0 (0 warnings, 0 errors across 13,225 files).
- `pnpm check:ratchets`: exit 0 (all ratchets passing; zero new files over line limits; zero frontend layer or unsafe dynamic import violations).
- `node scripts/check-discipline.ts origin/goat/fb640289 HEAD`: exit 0 (`discipline: 0 finding(s)`).
- `git diff --check`: exit 0.
- Focused mobile Vitest suites (`metro.config.test.ts`, `hermesRuntimeSafety.test.ts`, `startupModuleGraph.test.ts`, `connection/runtime.test.ts`, `home-launch-splash.test.ts`, `splash-screen-coordinator.test.tsx`, `bootPreferencesMirror.test.tsx`, `bootPreferencesMirror.integration.test.tsx`, `hostThemeCache.test.tsx`, `runtime.split.test.ts`, `keychain-read-cache.test.ts`, `mobile-preferences.test.ts`, `mobile-preferences.startup.test.ts`, `mobile-storage.test.ts`, `hot-shell-store.test.ts`, `secureStoreImporters.test.ts`, `state/preferences.test.ts`, `state/client-cache-state.test.ts`, `entities.threadLinks.test.tsx`, `streaming-frame-commits.test.tsx`, `VoiceInputProvider.test.ts`, `VoiceInputProvider.coldMount.test.tsx`, `useVoiceInputController.test.tsx`, `dpop.test.ts`, `managedRelayTokenStore.test.ts`, `mobileCloudSession.test.ts`): **26/26 files, 299/299 tests passed**.

NOT RUN: iOS Simulator Release Hermes boot and screenshot evidence (run by the coordinator).
NOT RUN: Physical iOS/Android cold-start wall-clock TTI benchmark measurements.
NOT RUN: Full `apps/mobile` Vitest suite beyond the 26 focused suites listed above.
