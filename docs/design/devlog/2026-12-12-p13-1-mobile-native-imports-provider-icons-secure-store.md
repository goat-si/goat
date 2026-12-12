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
`mobile-database.ts` gets only the one-line import fix its counted site needs.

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

## Plan

### 1. Native import() burn-down

Two shapes, chosen per package from the start-graph evidence above:

- **Static named import** where the package already loads at app start on both platforms (`expo-file-system`,
  `expo-crypto`, `expo-device`, `expo`, `expo-clipboard`, `expo-haptics`, `expo-image`; `expo-secure-store` goes
  through the wrapper, item 3). The lazy load deferred nothing there, so a top-level `import { File, Paths } from
  "expo-file-system"` adds no app-start module and removes an await and a microtask per call. Tests that load such a
  file without mocking the package get the mock added (the same `vi.mock` factories the suite already uses).
- **Typed lazy loader** for every other package: `apps/mobile/src/native/lazyNativeModules.ts` exports one
  `load<Name>()` per package (`loadPenNative`, `loadImagePicker`, `loadDocumentPicker`, `loadSharing`,
  `loadImageManipulator`, `loadSqlite`, `loadVideoPlayer`, `loadWebBrowser`), each an `import()` of a bridge in
  `apps/mobile/src/native/lazy/<name>.ts` that statically re-exports the names the app uses (`export *` for the app's
  own `@goat/mobile-pen-native`). The package stays off app start, `vi.mock` of the package still reaches the bridge's
  static import, the `import()` lands on a small ES module, and no component or hook body holds an `import()`.
  Loader failure semantics stay as today (callers that caught a missing GoatPen module still catch it).

Per file (finding count -> shape): `lib/composerImages.ts` 17 (fs/clipboard static; document and image picker
loaders), `lib/attachmentDownload.ts` 9 (fs/expo/clipboard/haptics static; sharing loader), `connection/*` pen-native
sites (`penDirectAddrs` 1, `penDirectNative` 3, `penHttpTunnel` 1, `penPairingPlatform` 2, `penRelays` 1,
`platform` 1) -> `loadPenNative`; `features/cloud/mobileOAuth.ts` (crypto static; web-browser and pen loaders),
`features/qr-approval/*`, `features/connection/MobileAccountSignInCard.tsx`, `features/agent-awareness/penPushRuntime.ts`,
`features/cloud/mobileCloudSession.ts` -> `loadPenNative` + static/wrapper; `useMobileBotAvatarActions.ts` ->
`loadImagePicker`; `PreviewStreamWebView.tsx` -> `loadDocumentPicker`; `composerImageFit.ts` ->
`loadImageManipulator` + fs static; `videoThumbnails.ts` -> `loadVideoPlayer`; `mobile-database-migration.ts` ->
`loadSqlite` + fs static; every remaining `expo-file-system`/`expo-crypto`/`expo-image` site -> static.
`persistence/simulator-keychain-fallback.ts` (`expo-device`): static if the suite stays green without new mocks in
every test that reaches the secure-store wrapper, else a `loadDevice` loader (its comment gives Node tests that never
mock expo-device as the reason it is lazy).

**Floor**: `connection/penSocket.ts:428` (`import("@goat/mobile-pen-native")`) belongs to P12-9 and stays. The
ratchet goes 92 -> 1; `scripts/mobile-lazy-import-allowlist.json` cannot grow, so the site stays a counted finding
until P12-9 routes it through `loadPenNative`.

Guard: `startupModuleGraph.test.ts` gains the loader packages (`@goat/mobile-pen-native`, `expo-image-picker`,
`expo-document-picker`, `expo-image-manipulator`, `expo-sqlite`, `expo-web-browser`) in its off-start package list,
so a later static import of one of them fails there.

### 2. provider-icons as a pure leaf

`git mv packages/goat2-client/src/provider-meta/antigravityMark.ts packages/provider-icons/src/antigravityMark.ts`;
`@goat2/client/provider-meta` stops re-exporting it; `@goat2/provider-icons` drops its `@goat2/client` dependency and
adds a data-only subpath export `./antigravity-mark`; `Icons.tsx` imports it locally; mobile adds the workspace
dependency `@goat2/provider-icons` and `ProviderIcon.tsx` imports `@goat2/provider-icons/antigravity-mark` (L2-kit ->
L2-leaf is allowed; the subpath carries no DOM component). `NOTICE` and `docs/PROVENANCE.md` follow the path. The
allowlist entry goes (`--prune`), `frontend-layer-allowlist` lowers by its one site; `frontend-layers.json` is
unchanged (provider-icons stays L2-leaf with `may_import: [L0]`). No `packages/contracts` change.

### 3. One expo-secure-store importer

`namespaced-secure-store.ts` keeps `secureStore` (migrating + simulator fallback, unchanged) and adds the
`SecretStore` port `nativeSecretStore`: `getItemAsync`, `setItemAsync`, `deleteItemAsync` and the synchronous
`setItem`, each forwarding its arguments unchanged to expo-secure-store at call time (no key adoption, no fallback,
same arity, so existing mocks and `toHaveBeenCalledWith` assertions hold), plus `WHEN_UNLOCKED_THIS_DEVICE_ONLY`.
The ten raw callers switch to it; stored keys, values and keychain options stay byte-identical. A mobile test pins
the rule (no production file under `apps/mobile/src` other than the wrapper imports `expo-secure-store`).

### Gates (fresh, final HEAD)

`pnpm check:ratchets`, `pnpm check:frontend --changed origin/goat2`, `pnpm --filter @goat/mobile typecheck`,
`pnpm --filter @goat2/provider-icons typecheck`, `pnpm -r typecheck`, the full mobile `vp test` (including
`hermesRuntimeSafety`, `startupModuleGraph`, `reactCompilerCoverage`, `colorClassCoverage`, `freezeGuard`),
`node scripts/check-discipline.ts origin/goat2 HEAD`. Reviews: plan audit (A) and code review (C), each by Codex
`xai/grok-4.7` xhigh and Opus via `aside exec`; at most two rounds, only P0/P1 block. Simulator proof (Release
Hermes, iOS) is captured by the origin Mac thread on the final head.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/53a18a6a` | P13-1 lane | this slice | in progress (2026-12-12) |
