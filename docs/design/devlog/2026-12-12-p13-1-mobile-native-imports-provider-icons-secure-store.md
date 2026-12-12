# P13-1: mobile native import() burn-down, provider-icons leaf fix, one secure-store importer

## Goal

Part 13 slice P13-1, on top of P13-0 (#5502, which added the `mobile-unsafe-dynamic-imports` ratchet at 92 and
`scripts/check-frontend-layers.py`). Three deliverables:

1. `mobile-unsafe-dynamic-imports` 92 -> as low as the slice boundary allows (target 0; see "Floor" below).
2. `@goat2/provider-icons` becomes a pure L2-leaf: no dependency on `@goat2/client` (L1).
3. One production importer of `expo-secure-store` in `apps/mobile/src`: `persistence/namespaced-secure-store.ts`.

Out of scope (other lanes): `apps/mobile/modules/goat-pen*`, `apps/mobile/src/connection/penSocket.ts`,
`packages/client-runtime/src/goat2/wire.ts` (P12-9); `apps/web/**`, `packages/contracts/**`, `packages/i18n/**`
(P14-4b). Part 12 freeze: `ThreadFeed.tsx`, `GoatBotScreen.tsx`, `hot-shell-store.ts` get no change;
`mobile-database.ts` gets only what its one counted site needs (the loader import and that call).

## Baseline & Audit Evidence

Baseline `origin/goat2` `b8656ced1c` (2026-12-12). Class C3 (mobile-wide module loading, a workspace package
boundary, ratchet baselines); no wire, contract or persisted-format change.

- Observed (`perfSafetyFindings` over `git ls-files apps/mobile packages`): 92 findings in 38 files. By package:
  `expo-file-system` 49, `@goat/mobile-pen-native` 17, `expo-secure-store` 6, `expo-crypto` 4,
  `expo-image-picker` 2, `expo-document-picker` 2, `expo-clipboard` 2, `expo-device` 2, and one each of
  `expo-sharing`, `expo`, `expo-haptics`, `expo-image-manipulator`, `expo-image`, `expo-video`, `expo-sqlite`,
  `expo-web-browser`.
- Observed (the `startupGraph` of `apps/mobile/src/startupModuleGraph.test.ts`, run from a scratch copy, iOS and
  Android): these packages already load at app start through other static importers on both platforms:
  `expo-file-system`, `expo-secure-store`, `expo-crypto`, `expo-device`, `expo`, `expo-clipboard`,
  `expo-haptics`, `expo-image`. Not at app start: `@goat/mobile-pen-native`, `expo-image-picker`,
  `expo-document-picker`, `expo-sharing` (guarded off start by the test), `expo-image-manipulator`, `expo-sqlite`,
  `expo-web-browser`; `expo-video` starts on iOS only. 23 of the 38 files are themselves on the start graph
  (`lib/composerImages.ts`, `lib/attachmentDownload.ts`, `connection/platform.ts`, ...).
- Observed (probe test in the mobile `unit` project): a module-scope `require("expo-crypto")` loader is not
  intercepted by `vi.mock("expo-crypto")` and loads the real package in Node, which fails
  (`ERR_MODULE_NOT_FOUND ... expo/build/Expo.fx`). 40+ test files `vi.mock` these packages, so a `require()` loader
  (the pattern of `deferred-route-screens.ts`) cannot replace them.
- Observed: `lib/reactNativeRuntime.ts` is the existing bridge shape: a module of static named re-exports that
  `composerImages.ts` loads with a relative `import()`; the named re-exports keep Metro's interop read to those names.
- Observed: `expo-secure-store` production importers: 11 files (`namespaced-secure-store.ts`,
  `penPairingPlatform.ts`, `penHttpTunnel.ts`, `platform.ts`, `mobileCloudSession.ts`, `penPushRuntime.ts`,
  `voiceGrant.ts`, `permissionUpdateNotice.ts`, `mobilePoolDismissed.ts`, `mobileBotNameRowDismissed.ts`,
  `qrApprovalContext.ts`). The brief's 16 counted text mentions (comments in `hot-shell-store.ts` and
  `storedHubId.ts`, the `keyStore` label in `managedRelayLayer.ts`, two test kits that `vi.mock` it).
  All ten callers outside the wrapper use expo-secure-store raw: no `migratingStorage` legacy-key adoption and no
  simulator in-memory fallback; `voiceGrant.ts` passes `keychainAccessible: WHEN_UNLOCKED_THIS_DEVICE_ONLY` and
  uses the synchronous `setItem`.
- Observed: `packages/provider-icons` imports only `antigravityMark` (vector data) from `@goat2/client/provider-meta`
  (`src/Icons.tsx:6`, allowlist entry `layer packages/provider-icons/src/Icons.tsx -> @goat2/client`). Its other
  consumer is `apps/mobile/src/components/ProviderIcon.tsx:11`; nothing else in the repo reads `antigravityMark` or
  `ProviderMarkLayer`.
- Observed (static-import trial, after plan audit round 1): with every site of an app-start package (`expo-file-system`,
  `expo-crypto`, `expo-clipboard`, `expo-haptics`, `expo`, `expo-image`, `expo-device`) turned into a top-level
  import, the full mobile suite failed 93 of 1043 files, almost all at import time (the real package pulls
  `react-native/index.js` into Node, which cannot parse its Flow). A static walk of every test's relative import graph
  (stopping at the modules the test mocks) put the cost on the shared modules: a static `expo-file-system` import in
  `lib/atomic-file.ts` reaches 132 test files that never mock it, `persistence/mobile-database.ts` 120,
  `lib/composerImages.ts` 113, `connection/penHttpTunnel.ts` 104; the narrowest feature files still reach 4-15.
  The lazy imports were holding Node test isolation as well as app start.

## Plan (revised after plan audit round 1 and the static-import trial)

### 1. Native import() burn-down

Every lazy native load goes through `apps/mobile/src/native/lazyNativeModules.ts`: one `load<Name>()` per package
(`loadPenNative`, `loadFileSystem`, `loadCrypto`, `loadClipboard`, `loadHaptics`, `loadExpo`, `loadImage`,
`loadDevice`, `loadImagePicker`, `loadDocumentPicker`, `loadSharing`, `loadImageManipulator`, `loadSqlite`,
`loadVideo`, `loadWebBrowser`, `loadWidgets`), each an `import()` of a bridge `apps/mobile/src/native/lazy/<name>.ts`
that holds only `export * from "<package>"`. Each call site keeps its shape: the same await, the same catch, the same
caching, so app start, failure handling (a missing GoatPen module in Expo Go or Node still rejects into the caller's
catch) and every test's module graph stay as they were. What changes:

- one reviewed place lists every native module the app loads on first use, with its reason;
- `import()` lands on a small ES module, never on a package's export object, and no component or hook body holds one;
- `export *` keeps partial `vi.mock` factories working (a named re-export list would fail any mock that lacks a name);
- the ratchet closes the indirection: `mobile-unsafe-dynamic-imports` also counts any value import, re-export,
  `require()` or `import()` that reaches `native/lazy/` from a file other than `lazyNativeModules.ts`, and a bridge
  that is anything but one `export * from` an Expo or `@goat/mobile` package (`scripts/lib/ratchet-perf-safety.ts`,
  fixture test in `ratchet-perf-safety.test.ts`; final rule after code review round 1).

The six reviewed sites in `scripts/mobile-lazy-import-allowlist.json` (expo-widgets, expo-sharing, expo-haptics x3,
expo-clipboard) move to the same loaders with identical behavior, and the allowlist empties.

**Floor**: `connection/penSocket.ts:428` (`import("@goat/mobile-pen-native")`) belongs to P12-9 and stays. The
ratchet goes 92 -> 1; the allowlist cannot grow, so the site stays the one counted finding until P12-9 routes it
through `loadPenNative`.

Guards in `startupModuleGraph.test.ts`, on the iOS and the Android graph: `expo-document-picker`,
`expo-image-manipulator`, `expo-image-picker`, `expo-sqlite`, `expo-web-browser` stay off app start, and so do
`apps/mobile/modules/goat-pen/index.ts` and the pen bridge (a workspace package is a file in that graph, not a
package); on Android also `expo-sharing` and `expo-video` (iOS starts `expo-video` through its inline players).

### 2. provider-icons as a pure leaf

`git mv packages/goat2-client/src/provider-meta/antigravityMark.ts packages/provider-icons/src/antigravityMark.ts`;
`@goat2/client/provider-meta` stops re-exporting it; `@goat2/provider-icons` drops its `@goat2/client` dependency, exports
the mark from its index and adds a data-only subpath `./antigravity-mark` (`types` + `import`, the shape of
`@goat2/client/provider-meta`); `Icons.tsx` imports it locally; mobile adds the workspace dependency
`@goat2/provider-icons` and `ProviderIcon.tsx` imports the subpath (L2-kit -> L2-leaf is allowed; mobile already
depends on the leaf `@goat2/bot-face`). `NOTICE` and `docs/PROVENANCE.md` follow the path; `pnpm-lock.yaml` changes by
those two importer entries. The allowlist entry is pruned and `frontend-layer-allowlist` goes 1948 -> 1947;
`frontend-layers.json` is unchanged.

### 3. One expo-secure-store importer

`namespaced-secure-store.ts` keeps `secureStore` (migrating + simulator fallback, unchanged) and adds the `SecretStore`
port `nativeSecretStore`: `getItemAsync`, `setItemAsync`, `deleteItemAsync` and the synchronous `setItem`, each a
plain arrow that forwards its arguments unchanged (`(...args) => SecureStore.x(...args)`: no key adoption, no
fallback, no padded `undefined`, and a synchronous throw stays synchronous), plus a live re-export of
`WHEN_UNLOCKED_THIS_DEVICE_ONLY`. The ten raw callers switch to it; callers that loaded expo-secure-store lazily
(`penHttpTunnel.ts`, `platform.ts`, `mobileCloudSession.ts`, `qrApprovalContext.ts`) load the wrapper lazily
instead, for the same test-isolation reason. `penPushRuntime.ts` moves only its phone-key read; its registration
record stays on `secureStore`. `persistence/secureStoreImporters.test.ts` fails if any production file under
`apps/mobile/src` other than the wrapper imports `expo-secure-store` (static, side-effect, re-export, `import()`,
`typeof import()` or `require`).

## Plan audit round 1 (Codex xai/grok-4.7 xhigh: FAIL; Opus via aside exec: PASS)

- Named re-exports in the Expo bridges fail partial mocks (grok P1): all bridges are `export *`.
- `expo-video` is not locked on Android, where it is off start (grok P1): Android-only guard.
- The ceilings must move in the same change, since a count below its ceiling is only "lowerable" (grok P1): done.
- The static half breaks tests that never mocked the package; wrapper mocks miss `nativeSecretStore` (Opus P2):
  confirmed by the trial above (93 files); the plan moved to loaders for every lazy site, and the one wrapper mock the
  change reaches (`penPushRuntime.test.ts`) gained `nativeSecretStore`.
- The pen-native guard on `packages` would check nothing (Opus P2): file guard.
- The bridge is an unchecked way around the scanner (Opus P2): the ratchet now counts it.
- `simulator-keychain-fallback.ts` must keep `expo-device` inside its catch (grok P2): `loadDevice()` in the same try.
- Haptics and device-name catches (grok P2): kept; the call sites are unchanged apart from the loader.
- Lockfile (Opus P2, grok P2): `pnpm install --frozen-lockfile` is a gate.
- `reactNativeRuntime.ts` (Opus P3 move, grok P3 keep): kept; it is react-native's named-value bridge and the scanner
  does not count react-native's own import() through it.
- GOAT 1 has nothing here this slice should copy (both reviewers).

## Decisions

- Loaders over static imports for every site that was lazy. A static import is the better shape only once Node tests
  stop loading real Expo packages; doing that (a test-wide resolver stub for Expo packages, as jest-expo does) changes
  every mobile test's environment and is its own slice.
- `export *` bridges, one per package, so a bridge carries no list to keep in step with its callers.
- The keychain port lives in the existing wrapper file (the brief's canonical module), so a raw keychain call and a
  migrating one are one import apart and the importer test has one name to allow.


## Code review round 1 (on `23803795a2` as rebased; Codex xai/grok-4.7 xhigh: PASS; Opus via aside exec: FAIL, one P1)

- P1 (Opus): this devlog had no verification record. Answered below.
- P2 (both): a bridge could `export * from "react-native"` (Metro compiles `export *` into a read of every export,
  getters included: the Release crash `hermesRuntimeSafety.test.ts` guards), a bridge could re-export a second
  package, and a static import, re-export or `require()` of `native/lazy/` was not counted (grok). Fixed in
  `b72f86e93e`: a bridge is exactly one `export * from` an `expo`, `expo-*`, `@expo/*` or `@goat/mobile*` package;
  any value import, re-export, `require()` or `import()` from another file that lands in `native/lazy/` counts, and so
  does a computed specifier whose fixed head could still land there; the loader's comment now says a bridge reads its
  package's exports. Fixture cases for each in `scripts/lib/ratchet-perf-safety.test.ts`; the new test failed on the
  P13-0 scanner and passes on this one.
- P3 taken: the secure-store importer guard matches subpaths and template specifiers (it fails with a temporary
  `expo-secure-store/build/SecureStore` importer); the pull-refresh and secret-copy tests, which run on fake timers,
  wait with `vi.dynamicImportSettled()` (no fake-clock movement) and keep their exact assertions. The artifacts test
  runs on real timers and keeps `vi.waitFor`.
- P3 not taken (fix forward): a module outside `native/lazy/` made only of native re-exports and loaded with
  `import()` is still not counted. Counting such modules today also flags `lib/reactNativeRuntime.ts` and
  `components/ui/NativeSwitch.tsx`, and the gap predates this slice.

## Code review round 2 (Opus via aside exec, on the delta after round 1: PASS)

Round-1 P1 and P2 resolved; the reviewer re-ran the scanner fixtures (and the new case against the round-1 scanner: it
fails), `check:ratchets` and the three touched test files, and probed the scanner with 19 edge cases (no crash, no new
finding on existing code). Fix-forward P3s, not taken here: `import x = require(...)`, `import(<literal> as string)` and
a specifier held in a variable are not counted; the bridge-folder text prefilter reads mobile files only; a computed
`import()` in a folder above `native/lazy/` is counted (safe side; none exists); "ESM with plain exports" is checked by
hand for today's 16 bridged packages, not enforced for a future one.

## Verification Proofs

Code head `b72f86e93e` on `origin/goat2` `d85132c38a` (the commits after it change this devlog only). All observed on
mac-studio. Rebasing from `86f767ced8` to `d85132c38a` left every file of this slice byte-identical; `pnpm install
--frozen-lockfile`, `pnpm check:ratchets`, `pnpm -r typecheck` and the full mobile suite were run again on the rebased
head `33963ce1e4` with the results below.

- `pnpm install --frozen-lockfile` -> exit 0 (the lockfile changes only by the two importer entries).
- `pnpm check:ratchets` -> exit 0; `mobile-unsafe-dynamic-imports 1 / 1` (the one finding is
  `apps/mobile/src/connection/penSocket.ts:428`), `frontend-layer-violations 0 / 0`, `frontend-layer-allowlist 1947 / 1947`;
  the five lowerable ratchets are Rust host counters of other lanes.
- `pnpm check:frontend --changed origin/goat2` -> ok, 0 new, 0 stale, 0 config loosenings, 0 exemption list additions.
- `pnpm -r typecheck` -> exit 0 (includes `@goat/mobile`, `@goat2/provider-icons`, `@goat2/client`).
- `node --test scripts/lib/ratchet-perf-safety.test.ts` -> 11 pass, 0 fail.
- `pnpm --filter @goat/mobile test` (projects `unit` and `react`) -> 1044 files passed, 9629 tests passed, 1 skipped
  (existing). The named guards alone (`hermesRuntimeSafety`, `startupModuleGraph`, `reactCompilerCoverage`,
  `colorClassCoverage`, `freezeGuard`, `secureStoreImporters`) -> 6 files, 1983 tests passed. Earlier full runs on
  the way: `plugins/withAndroidReleasePerf.test.mjs` failed once under full-suite load inside Jimp's image read and
  passed 8/8 alone and in the final run; `use-environment-pull-refresh` and `useSecretReveal` each failed once before
  their waits were fixed (the first `import()` of a bridge is a module fetch in Vitest), then passed 5 runs in a row.
- Startup guards bite: a temporary static `import "expo-image-picker"` and `import "../native/lazy/penNative"` in
  `lib/composerImages.ts` failed 6 `startupModuleGraph` cases (iOS and Android); removed after.
- `expo export --platform ios --no-bytecode --no-minify --source-maps` + `scripts/measure-startup-modules.mts --root
  apps/mobile/src/App.tsx`, base `86f767ced8` -> head: bundle modules 6433 -> 6450 (the loader and 16 bridges), startup
  modules 4632 -> 4633 (the one added is `src/native/lazyNativeModules.ts`), startup bytes 33,582,457 -> 33,588,676,
  deferred 1801 -> 1817; `--why native/lazy/` -> not loaded at startup.
- `expo export --platform android` (Hermes bytecode) at the head -> exit 0, 6591 modules, one `.hbc`.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.

NOT RUN: a Release Hermes build on the iOS Simulator or an Android emulator with a cold start and the changed paths
exercised (file attach, share sheet, secret copy, Pen pairing); the origin Mac thread captures the iOS Simulator
proof on the PR head. NOT RUN: `expo export` with bytecode for iOS (the Android export compiled the same sources to
Hermes bytecode).

## Open Gaps

1. `connection/penSocket.ts:428` keeps `import("@goat/mobile-pen-native")` (P12-9 owns the file). Routing it through
   `loadPenNative` takes the ratchet to 0.
2. Static imports for packages that already start with the app need Node tests that do not load real Expo packages
   (a test-wide resolver stub, as jest-expo provides); then the lazy sites of `expo-file-system`, `expo-crypto`,
   `expo-clipboard`, `expo-haptics`, `expo`, `expo-image` and `expo-device` can become top-level imports.
3. Count modules outside `native/lazy/` that only re-export native packages (see round 1, P3 not taken).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `p13-1-mobile-native-imports` | P13-1 lane | this slice | PR head (2026-12-12) |
