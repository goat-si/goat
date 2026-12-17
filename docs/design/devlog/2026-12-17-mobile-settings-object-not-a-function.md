# Mobile Settings crash: "TypeError: Object is not a function" (2026-12-17)

Owner report: GOAT 2 Mobile on iPhone (Release Hermes, Korean, build 20261216.x, base
`c4cd423907fc`) showed the crash screen ("This screen couldn't be displayed", Korean
"이 화면을 표시할 수 없어요") inside Settings, Technical details `TypeError: Object is not a function`,
intermittently during normal use.

## Status

Root cause: **not identified yet.** Static and runtime audits below found no call site in the
Settings tree that can call an object. The release-device reproduction is handed off to the
full-core Release Hermes simulator walk on another Mac (this lane's machine had no agent device
access and no Rust iOS targets).

Shipped in this lane: the crash screen's Technical details now show where the error was thrown
(first named JavaScript frame and first component), so the next screenshot points at code.

- `apps/mobile/src/components/RenderErrorBoundary.logic.ts` `errorDetailsLocation`
- `apps/mobile/src/components/RenderErrorBoundary.tsx` `RenderFailureView`
- Red first: `524c7cefa7` (3 failing, 2 passing), green `391e72eb76` (5 passing).
- Review round 1 (P2: bare paths, URLs and prose read as names; P3: `(native)` frames first): red `d80ce7f8bb`
  (1 failing, 3 passing), green in the following commit (6 passing). Only whole indented frame lines with an
  identifier name count, source-file names and `(native)` frames are skipped.

## What the message means on Hermes

Checked against the Hermes VM from the app's own `hermes-engine` pod:

- Any non-null object as a direct callee gives exactly `Object is not a function`: plain object,
  array, Promise, Map, React element, Proxy, a getter result, `x?.()` on an object (optional call
  only skips null/undefined), spread call, tagged template.
- Builtins report their own wording for a non-callable callback (`Array.prototype.map() requires a
  callable argument`, `Find argument must be a function`, `Mapping function is not callable.`,
  `Promise constructor's argument is not a function`), non-iterables give `iterator method is not
  callable`, and missing APIs give `undefined is not a function`.
- So the crash is a direct JavaScript call of an object value, during render, a lifecycle or an
  effect (the screen is an error boundary; event handler errors never reach it).
- Component names survive in the Release bytecode (`SettingsRouteScreen`,
  `LocalSettingsRouteScreen`, `RetainedWorkspaceTab`, `TabRenderSlot`, `V5StackHeader`), so the
  copied details carry a readable component stack.

## Ruled out, with the check that ruled it out

| Trap | Evidence |
|---|---|
| Effect / focus-effect / store cleanup returning an object (`{ remove }`, Promise) | TypeScript program scan of apps/mobile + workspace packages: 844 `useEffect`/`useLayoutEffect`/`useInsertionEffect`/`useFocusEffect`/`useSyncExternalStore` callbacks, 0 returning a non-function. Native listener wrappers (`lib/appState.ts`, `components/motion/useMotionReduced.ts`, `connection/background-ergonomics.ts`, `connection/platform.ts`) all return `() => sub.remove()`. React Native's renderer calls a ref cleanup only when it is a function. |
| Untyped calls | Call expressions whose callee is `any`: none on Settings paths (only Expo config plugins, scripts and test harnesses). Function casts: guarded (`penTransportBridge.ts` checks `typeof` first). |
| CJS/ESM interop | Every non-relative default import resolved the way Metro does: ESM defaults, CJS with `__esModule` (tabler icons resolve to `dist/cjs/icons/*.cjs` through the `require` condition and set `exports.default`), or `module.exports = fn` wrapped by interop (`jszip`). The only Settings `require` (`mobileThirdPartyLicenses.ts`) is decoded before use. |
| Element passed where a function is called | 159 values for `headerLeft`/`headerRight`/`headerTitle`, `unstable_header*Items` (typed `unknown` in `AppNativeStackNavigationOptions`, called by `V5StackHeader.ios.tsx`), `renderItem`, `renderScrollComponent`: all callable or nullish. LegendList's `getComponent` accepts elements and components. |
| Persisted / JSON state drift | Builtins never produce this message; a persisted value would have to be called directly. No JSON-decoded or cast-from-unknown type on a Settings path has a function member except the GOAT 2 RPC client casts. |
| GOAT 2 RPC client | `packages/client-runtime/src/goat2/session.ts` builds the client as a Proxy that returns a function for every string key, so `typeof client[method] === "function"` checks always pass. Every `goat2.*` method name mobile uses is registered in `goat2Methods` (204) or the v1 group (360); handlers register at module load. |
| React Compiler | Release output contains 1571 compiled cache sites and no direct call of a cache slot. The Settings, Diagnostics, Usage, Archive and connection component tests, run through the vitest `react` project's Release compiler transform: 61/64 files pass; the 15 failures are Android-only assertions broken by iOS `Platform.OS` inlining, none a TypeError. |
| Reanimated worklets | `SettingsDisclosure` is workletized in the Release bundle; the only unworkletized hook calls are library pass-throughs. |
| i18n | All 9 catalogs, 4877 entries each, are strings; `nativeLanguageName` is a table lookup; Settings search runs correctly on Hermes with Korean, jamo and long queries. |

## Verification

- `pnpm --filter @goat/mobile typecheck`: exit 0
- `pnpm lint:oxlint`: exit 0
- `pnpm check:ratchets`: exit 0
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings
- `git diff --check origin/goat2...HEAD`: clean
- Mobile unit + react projects on the base plus this change: 1169 files, 11510 passed, 1 skipped
- `vp test run src/components`: 31 files, 143 passed

NOT RUN: Release Hermes iOS Simulator walk of every Settings page (Light/Dark, Korean) and PR
screenshots — handed off to the full-core simulator QA (agent device access was off for this lane,
`device.open` returned `device_access_disabled`).
NOT RUN: full-core build here (no Rust iOS targets on this lane's machines).
