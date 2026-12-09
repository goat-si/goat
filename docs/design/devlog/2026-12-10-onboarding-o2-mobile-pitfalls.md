# 2026-12-10 — Mobile Onboarding Through Live Connection Pitfalls (Lane O2)

- **Branch / Base**: `goat/18d515fc` based on `origin/goat2` (`e02c13d8e75`)
- **Work class**: `C3` (shared mobile pairing/connection flow, permissions, lifecycle, i18n across 9 locales, Release Hermes simulator verification)
- **Scope boundary**: Strictly `apps/mobile/` (no edits to `apps/web/src/onboarding/`, `GoatBotConnectionSweep`, `GoatBotScreen`, or `pen/internal/daemon/account.go`).

## 4-Layer Vertical Wiring Table

| Layer | Modules / Paths | Responsibility | Verification |
|---|---|---|---|
| **1. Pure Logic** | `apps/mobile/src/features/connection/pairingClipboard.ts` (new), `pairingErrorCopy.ts` (new), `pairingDiagnosticsCopy.ts`, `penPairingLink.ts`, `apps/mobile/src/features/home/home-empty-state.ts` | Classify QR/clipboard text (prose/quotes/newlines, channel mismatch, 6-digit SAS, non-GOAT rejection); map Pen decode/dial/network/local-network errors & empty states with `gt` | Red-first Vitest unit tests (`pairingClipboard.test.ts`, `pairingErrorCopy.test.ts`, `pairingDiagnosticsCopy.test.ts`, `home-empty-state.test.ts`) |
| **2. Connection & Runtime** | `apps/mobile/src/connection/penPairing.ts`, `penPairingPlatform.ts` | Typed `PenPairingDecodeError` (keeps secret-safe message `"Pen pairing failed"` + closed `code` enum); `cancelActivePairing({ discardPending })` + `discard(nodeId)` to prevent leaked `pairingBusy` | `penPairing.test.ts` (secret redaction + decode code + cancel/discard recovery) |
| **3. Mobile UI & Lifecycle** | `apps/mobile/src/features/connection/ConnectionsNewRouteScreen.tsx` (split <600 LOC), `PairingScanCard.tsx` (new), `PairingManualSection.tsx` (new), `PairingViewCard.tsx`, `PairingDiagnostics.tsx`, `EnvironmentConnectionNotice.tsx`, `LocalEnvironmentList.tsx`, `ConnectionDiagnosisDetails.tsx`, `apps/mobile/src/features/home/HomeScreen.tsx`, `HomeRouteScreen.tsx`, `WorkspaceEmptyDetail.tsx`, `BotsTabScreen.tsx`, `GoatBotLocalNotificationsSettings.tsx` | Simulator/no-camera & denied/restricted camera inline recovery; 1-tap Paste pairing link on scan card; explicit Connect/Pair CTAs; Dynamic Type & small-screen layout; VoiceOver labels/live regions; Android Back & `beforeRemove` guard; `AppState` foreground permission/pairing refresh & network-path resilience (keep SAS visible); post-pair push-denied recovery; first-connect empty-workspace 1-tap Retry / New thread | React/Vitest component tests (`ConnectionsNewRouteScreen.test.tsx`, `PairingViewCard.test.tsx`, `HomeScreen` / `BotsTabScreen`), `colorClassCoverage.test.ts`, `reactCompilerCoverage.test.ts`, `hermesRuntimeSafety.test.ts` |
| **4. Defaults, 9-Locale i18n & Dogfooding** | `apps/mobile/src/i18n/translations/{de,en,es,fr,ja,ko,pt-BR,ru,zh}.json` | All onboarding/pairing/empty-state/diagnostic strings translated across all 9 locales with verified GT ICU hashes; Release Hermes iOS Simulator (`GOAT Dev iPhone`) paired to isolated scratch `GOAT Dev` host with live/populated screenshots | `catalogs.test.ts`, `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `check-discipline.ts`, real paired Release Hermes simulator screenshots via `pr-evidence-upload.sh` |

## Phase P — Exhaustive Pitfall Catalog (18 Findings)

### A. Camera & QR Traps
- **A1 (P1) — No camera / Simulator trap**: `ConnectionsNewRouteScreen.tsx:736-743,910-963` never checks `Device.isDevice`. Granted camera mounts `CameraView`, disables the card, and hides recovery controls. **Fix**: Detect simulator/unavailable camera (`Device.isDevice === false`), keep camera off, show explicit calm explanation + 1-tap **Paste pairing link** and **Enter link manually** actions.
- **A2 (P1) — Non-GOAT QR dialed as hub**: `ConnectionsNewRouteScreen.tsx:499-519` and `pairing.ts:97-113` only reject empty payloads; Wi-Fi QRs, random `https://` URLs, or `goat2://pair` without `pen=` are dialed as hubs. **Fix**: Run `classifyPairingInput()` before dialing; reject unrecognized QRs immediately with localized recovery copy.
- **A3 (P1) — Pen QR decode errors collapsed to `"Pen pairing failed"`**: `penPairing.ts:374-376` swallows `PenError` codes (`qr/expired`, `qr/relay-not-allowed`, `qr/version`, `qr/link`, `qr/length`). **Fix**: Throw `PenPairingDecodeError` carrying a safe closed `code` while preserving `message = "Pen pairing failed"` (zero secret leakage); map each code to localized recovery guidance.
- **A4 (P1) — Wrong-channel QR (`goat2://` vs `goat2-dev://`)**: `penRelays.ts:8-18` accepts all schemes and fails later at dial with a lumped English 4401 string rendered untranslated at `PairingViewCard.tsx:314`. **Fix**: Detect channel mismatch (`dev` vs `release` via build variant vs link scheme) upfront with explicit channel-named localized guidance, and localize dial refusal reasons.
- **A5 (P2) — Returning from Settings doesn't reopen camera; restricted vs denied**: `ConnectionsNewRouteScreen.tsx:480-496` only shows an alert and has no `AppState` foreground listener. **Fix**: Show inline denied/restricted recovery card (with **Open Settings** for denied, policy explanation for restricted, plus **Paste pairing link**), and refresh camera permission automatically on `AppState === "active"`.

### B. Code, Link & Paste Traps
- **B1 (P1) — Pen link buried in collapsed Advanced & header checkmark ignores it**: `ConnectionsNewRouteScreen.tsx:170-172,633-648,683-697,785-862`. **Fix**: Add 1-tap **Paste pairing link** directly on/under the scan card; add an explicit inline **Pair with link** / **Connect** button in the manual section; make the top-bar checkmark submit `penLinkInput` when it has text.
- **B2 (P1) — Paste only accepts exact bare link**: `penRelays.ts:12-17` fails on surrounding prose, smart quotes, angle brackets, trailing punctuation, or line-wrapped URLs, and rejects `https://...#token=...` in the Pen link field. **Fix**: `classifyPairingInput()` extracts the first Pen link or hosted hub token URL from arbitrary clipboard text (unwrapping quotes/whitespace/newlines) and routes it cleanly.
- **B3 (P2) — 6-digit SAS pasted in wrong field**: `looksLikeGoat2Pairing` (`pairing.ts:46-49`) only runs on hub submit. Pasting `482917` or `482 917` into Pen link or Address produces a confusing error or dial. **Fix**: Detect bare 6-digit SAS code in `classifyPairingInput()` and explain that it is confirmed after scanning/pasting the pairing link.

### C. Network, Local Network & Mid-Pair Traps
- **C1 (P1) — iOS Local Network permission denied looks like generic unreachable**: `penPairing.ts:37-38` and `PairingDiagnostics.tsx` never mention iOS Local Network or offer `Linking.openSettings()`. **Fix**: When direct/LAN pairing fails on iOS (`not-paired` with LAN direct addresses or hub `network` diagnosis on non-tailnet host while online), show iOS Local Network guidance + 1-tap **Open Settings**.
- **C2 (P1) — Network switch (Wi-Fi <-> 5G) or dropped poll erases 6-digit SAS and sits in `checking`**: `pairingFlow.ts:375-381`, `PairingViewCard.tsx:221-236`. **Fix**: Retain `lastPairingCode` while `checking` so the 6-digit SAS stays visible; subscribe to native `goat-pen` network path events (`addNetworkPathListener`) to surface an honest network-change/offline banner and offer immediate **Scan again / Cancel**.
- **C3 (P1) — Background/foreground resume mid-pair**: `ConnectionsNewRouteScreen.tsx` has no `AppState` listener. **Fix**: Subscribe to `AppState` `"active"` to refresh camera permission, notification permission, and paired machine status while keeping the last known 6-digit code visible during `checking`.
- **C4 (P2) — Stale desktop asleep/offline/endpoint guidance**: Ensure asleep/offline copy is specific and localized across `PairingViewCard`, `PairingDiagnostics`, `EnvironmentConnectionNotice`, and `home-empty-state`. (Note: keeping `DirectConnectionView.tsx` pairing-address removal out of scope unless host protocol supports revoking QR addresses without breaking `penMachines` contract; verify in A-Gate.)

### D. Small Screen, Dynamic Type, Accessibility & Android Back Traps
- **D1 (P1) — Android Back / navigation leave orphans `pair()` and leaks `pairingBusy`**: `ConnectionsNewRouteScreen.tsx:212-217,258-265`. **Fix**: Add `cancelActivePairing({ discardPending })` on `createPenPairing`; wire Android `BackHandler` + navigation `beforeRemove` confirmation while `penPairingActive`, and clean up active native pairing stream on unmount so `pairingBusy` is never leaked.
- **D2 (P1) — Fixed geometry clips at large Dynamic Type**: `SCAN_CARD_HEIGHT = 250` with `overflow-hidden` and `w-20` fixed label width in `PairingInputRow` (`ConnectionsNewRouteScreen.tsx:873,979-986`). **Fix**: Use `minHeight` + flexible padding on `PairingScanCard` and stack label above input in `PairingInputRow` so large Dynamic Type and long localized strings never clip.
- **D3 (P2) — VoiceOver / TalkBack, keyboard focus, and SAS mismatch action**: Add accessible label for live camera preview, localized accessibility labels for diagnostic step states (instead of raw `step.state`), `accessibilityLiveRegion="assertive"` + 1-tap **Cancel pairing** button on 6-digit SAS mismatch, and scroll focused manual inputs into view rather than forcing `scrollTo(0)` during typing.

### E. Push Permissions & First-Connect Empty Workspace Traps
- **E1 (P1) — First Home screen hardcoded English + dead ends on 0 projects / 0 threads / first dial failure**: `home-empty-state.ts:3-85`, `HomeScreen.tsx:798-808,893`. **Fix**: Pass `gt` through `deriveHomeEmptyState`, distinguish `pair` / `retry` / `new-thread` / `manage-machines` actions, wire 1-tap **Retry** on failed first dial and 1-tap **New thread** on 0 projects / 0 threads, keep shimmer skeleton during initial sync.
- **E2 (P1) — Denied push permission disappears silently + `NoAccountPairingNotes` shown to signed-in users**: `penPushRuntime.ts:69-82`, `ConnectionsNewRouteScreen.tsx:881-893`. **Fix**: On `PairingViewCard` `"paired"` state, check `useNotificationPermissionStatus`; if notifications are disabled/denied, offer a 1-tap **Enable notifications / Open Settings** recovery row (which refreshes on foreground return). Hide the no-account alerts caveat when a relay account session is active. Also enhance `GoatBotLocalNotificationsSettings.tsx` with clear denied-state recovery copy.
- **E3 (P2) — Remaining hardcoded English onboarding/connection strings**: Localize `pairingDiagnosticsCopy.ts`, `PairingDiagnostics.tsx`, `EnvironmentConnectionNotice.tsx` (plus alert role), `LocalEnvironmentList.tsx`, `ConnectionDiagnosisDetails.tsx`, `WorkspaceEmptyDetail.tsx`, and `BotsTabScreen.tsx` (plus syncing/offline status strip when machines exist while roster syncs).

## Phase A — Audit Status
- **A-Gate Round 1 (`thr_740a3251959143d7e5302d3afef44324`, Grok 4.7 xhigh)**: **FAIL** (1 P0, 2 P1). All resolved in updated design below:
  - **P0 (`cancelActivePairing` stopping `pair()` in `penPairing.ts`, without editing `pairingFlow.ts`)**:
    1. Set synchronous `cancelled = true` flag.
    2. Track `activeNodeId`, `activePairingId`, and `activePairPromise` inside `createPenPairing`.
    3. On `cancelActivePairing({ discardPending })`: if `discardPending && activeNodeId`, `await discardPairing(deps, activeNodeId)` **before** calling `closePairing(activePairingId)` (sweeping any pre-202/post-202 pending record in `update()`'s serialized queue so `checking()` immediately returns `SUPERSEDED` instead of probing for 10 min).
    4. Wrap `poll` (reject on `cancelled` after discard, letting any already-committed 200 complete `promoteAttempt` + `persistPaired`) and `probe` (return `{ issued: false }` if `cancelled` before `promoteAttempt`).
    5. Deliberate cancel ignores `closePairing` errors (never sets `closeFailed`).
    6. Leave `pairingBusy` held until the original `pair()` settles (`finally` releases it); `cancelActivePairing` awaits `activePairPromise.catch(() => undefined)` so the caller sees a clean idle controller when cancel returns.
    7. Residual contract documented: if `promoteAttempt`'s `update()` already committed `next` before discard queued, the pairing commits and `persistPaired` runs (desktop already approved).
    8. Add `discardPending(nodeId?)` on the pairing controller and wire a **Discard & scan again** button on `pending-unresolved` and `not-confirmed` cards; `handlePenScanAgain` also calls `cancelActivePairing({ discardPending: true })`.
  - **P1 (`classifyPairingInput` grammar & channel rules)**:
    1. Exact Pen link grammar `/^([a-z0-9-]+):\/\/pair\?pen=([A-Za-z0-9_-]+)$/` accepting ONLY `goat2`, `goat2-dev`, `goat2-preview`, `goat`, `goat-dev`, `goat-preview` (never `t3code`).
    2. Preserve `goat2://pair?pairingUrl=...`, `goat://pair?pairingUrl=...`, `t3code://pair?pairingUrl=...`, and hosted/IPv6/MagicDNS hub URLs carrying a token (`#token=` / `?token=`) via `extractPairingUrlFromQrPayload` / `parsePairingUrl`.
    3. Reject `t3code://pair?pen=...`, `goat2://pair` without `pen=` or `pairingUrl=`, random non-pairing `https://` URLs, and `WIFI:...` QRs before dialing.
    4. Channel comparison maps ONLY the two Pen PSK channels: `dev` (`goat2-dev`, `goat-dev` vs `appVariant === "development"`) vs `release` (`goat2`, `goat2-preview`, `goat`, `goat-preview` vs `production`/`preview`; unknown variant skips mismatch rejection).
    5. Clipboard extraction stops `pen=` at the first char outside `[A-Za-z0-9_-]` (collapsing internal newlines only when the whole trimmed string is a bare wrapped Pen link), then re-validates with the exact regex. 6-digit SAS check matches whole trimmed string `/^\d{3} ?\d{3}$/` only.
    6. Keep `__DEV__` gate on route `pairingUrl`; paste is explicit tap only.
  - **P1 (Hermes safety)**: `classifyPairingInput` uses `new URL(...)` in `try/catch` only; zero `URL.canParse`, `URL.parse`, `structuredClone`, `crypto`, or unguarded `Intl.*`; all copy through `gt()`.
  - **P2/P3 resolutions adopted**:
    - `PenPairingDecodeError` keeps `message = "Pen pairing failed"`, carries only closed enum `code`, zero `cause`, zero payload; tested in `penPairing.test.ts`.
    - Retain `lastPairingCode` in component state during `checking` without changing `PairingView`.
    - iOS Local Network hint + Open Settings shown ONLY for RFC 1918 LAN direct failures (not `100.64.0.0/10` / `fd7a:` Tailscale addresses).
    - `HomeScreen` uses `useRetryEnvironment()` directly for failing saved environments (`error`/`available`); `unsupported` stays on Change hub; `WorkspaceEmptyDetail` stays on Select a thread when paired.
    - Track `lastEditedManualField: "hub" | "pen"` for top-bar checkmark precedence + explicit inline submit buttons for both Pen link and Hub manual fields.
- **A-Gate Round 2 (`thr_740a3251959143d7e5302d3afef44324`, Grok 4.7 xhigh)**: Both P1s (classifier grammar/channel + Hermes safety) **CLOSED**. Final 3 P0 cancel bindings locked before Phase B:
  1. Store `activeNodeId = qr.nodeId` synchronously right after `decodeMobilePenPairQr` and before `runPairing(deps, qr)` so a cancel during dial never skips `discardPairing`.
  2. Wire ALL four cancel sites — Back, `beforeRemove`, unmount, and Scan again (`not-confirmed` / `pending-unresolved` / SAS mismatch) — to `cancelActivePairing({ discardPending: true })` (never close-without-discard).
  3. In the `poll()` wrapper, reject every response (including 200) once `cancelled` is set; only a 200 that already exited `poll()` into `promoteAttempt` before `cancelled` flipped commits.
  4. Home Retry targets saved environments in `error` or `offline` (not `available`), keeping `unsupported` on Change hub.

## Phase B & C — Implementation, C-Gate, and Real Simulator Proof

- **Base / Merge**: Started from `e02c13d8e756`, merged `origin/goat2` (`ae6ada835ab5`) cleanly in `1ea2981eb5c` (zero code conflicts; 9 mobile i18n JSON files kept upstream insertion order with 98 appended keys across all 9 locales).
- **Implemented scope (strictly `apps/mobile/`, zero overlap with web onboarding / GoatBotScreen / `pen/internal/daemon/account.go`)**:
  - `apps/mobile/src/connection/penPairing.ts`, `penRelays.ts`, `penPairingPlatform.ts`: `PenPairingDecodeError` (safe closed `code`, preserves `"Pen pairing failed"`, zero `cause`/payload), synchronous `activeNodeId = qr.nodeId` before `runPairing`, `cancelActivePairing({ discardPending: true })` (discard before close, flush `checking()` timers, reject late poll 200 after cancel, `pairingBusy` released only in `pair()`'s `finally`, early cancel check after `loadPenRelays()`), `discardPending(nodeId?)`, and `subscribePenNetworkPath`.
  - `apps/mobile/src/features/connection/pairingClipboard.ts`, `pairingErrorCopy.ts`: Hermes-safe (`new URL` in `try/catch`) classifier covering exact Pen schemes (`goat2*`/`goat*`), channel mismatch (`dev` vs `release`, treating `preview` as `release`), rejection of `t3code://pair?pen=`, `WIFI:`, random URLs, bare whole-string 6-digit SAS codes, and preserved `pairingUrl`/IPv6/MagicDNS hub links.
  - `apps/mobile/src/features/connection/PairingScanCard.tsx`, `PairingManualSection.tsx`, `usePairingLifecycleGuards.ts`, `ConnectionsNewRouteScreen.tsx` (996 lines): simulator/no-camera card (`Device.isDevice === false`), denied & restricted camera recovery, 1-tap `Paste pairing link` with bounded 6s clipboard read timeout, stacked Dynamic-Type-safe manual inputs with explicit submit buttons and header checkmark routing, `AppState` foreground permission refresh, Wi-Fi/cellular handoff banner, Android `BackHandler` + `beforeRemove` confirmation calling `cancelActivePairing({ discardPending: true })`, and iOS `contentInsetAdjustmentBehavior="automatic"` header-inset-safe `revealPairingCardAtTop`.
  - `apps/mobile/src/features/connection/PairingViewCard.tsx`, `PairingDiagnostics.tsx`, `pairingDiagnosticsCopy.ts`, `ConnectionDiagnosisDetails.tsx`, `EnvironmentConnectionNotice.tsx`, `LocalEnvironmentList.tsx`: retained `lastPairingCode` during `checking`, SAS mismatch assertive announcement + `Cancel pairing`, `Discard and scan again` on `pending-unresolved`/`not-confirmed`, iOS Local Network `Open Settings` only for non-Tailscale LAN failures, and post-pair `Enable notifications` recovery.
  - `apps/mobile/src/features/home/home-empty-state.ts`, `HomeScreen.tsx`, `WorkspaceEmptyDetail.tsx`, `BotsTabScreen.tsx`, `GoatBotLocalNotificationsSettings.tsx`: localized empty/offline/connecting states across all 9 locales, `useRetryEnvironment()` for `error`/`offline`, `Change hub` for `unsupported`, `New thread` for 0-project / 0-thread connected workspaces, and calm offline/connecting strip on Bots tab.
- **Fresh C-Gate (`thr_8e70596b875bca4944a1534252e8f9c2`, Grok 4.7 xhigh)**: **PASS** (0 P0, 0 P1). Applied all 3 P2 polish items (`penPairing.ts` post-`loadPenRelays` cancel check, `ConnectionDiagnosisDetails.tsx` exact `device`/`server`/`relay`/`tunnel` hop check, `HomeScreen.tsx` retry fallback when environments exist).
- **Live Release Hermes iOS Simulator Verification (`iPhone 17e`, iOS 27.0, isolated scratch `goat2-host` with 2 seeded projects)**:
  - Caught & fixed 2 real iOS runtime bugs during live simulator run (`f811fedbab9`):
    1. `revealPairingCardAtTop()` calling `scrollTo({ y: 0 })` scrolled pairing/error/SAS cards underneath the translucent iOS header under `contentInsetAdjustmentBehavior="automatic"`. Fixed to preserve UIKit's resting top inset.
    2. `Clipboard.getStringAsync()` could block indefinitely on unanswered iOS `pasted` TCC prompts; bounded with a 6s timeout falling back cleanly to manual Advanced entry.
  - Rebuilt Release Hermes (`xcodebuild` `** BUILD SUCCEEDED **`, ad-hoc signed, `si.goat.goat2.mobile`), clean-reinstalled on `iPhone 17e`, booted past splash with 0 JS runtime errors, paired live over Pen 2 against the isolated scratch host (verified unclipped 6-digit SAS code `780 562`, host approval -> unclipped `Machine paired` + `Notifications are off` recovery card -> `All machines · 1/1` live connected Threads workspace showing synced `GOAT Mobile App` and `GOAT API Service` projects), captured 5 Retina screenshots via GOAT Phone Use (`screen.phone()`), shut down `iPhone 17e`, stopped scratch host, and cleaned build artifacts.

## Verification Ledger
- `pnpm --filter @goat/mobile typecheck` -> PASS (0 errors, fresh on `f811fedbab9`).
- Targeted mobile suite (14 files, 1,860+ tests on merged head `1ea2981eb5c`, plus 3 files / 87 tests + `reactCompilerCoverage` 1,714/1,714 + `hermesRuntimeSafety` 4/4 fresh on `f811fedbab9`):
  - `src/connection/penPairing.test.ts` (27/27)
  - `src/features/connection/pairingClipboard.test.ts` (7/7)
  - `src/features/connection/pairingErrorCopy.test.ts` (4/4)
  - `src/features/connection/pairingDiagnosticsCopy.test.ts` (7/7)
  - `src/features/connection/ConnectionsNewRouteScreen.test.tsx` (36/36)
  - `src/features/connection/PairingViewCard.test.tsx` (24/24)
  - `src/features/home/home-empty-state.test.ts` (6/6)
  - `src/features/workspace/BotsTabScreen.test.tsx` (20/20)
  - `src/features/settings/SettingsNotificationsRouteScreen.test.tsx` (1/1)
  - `src/i18n/catalogs.test.ts` (8/8)
  - `src/colorClassCoverage.test.ts` (7/7)
  - `src/hermesRuntimeSafety.test.ts` (4/4)
  - `src/dependency-graph.test.ts` (2/2)
  - `src/reactCompilerCoverage.test.ts` (1714/1714, 0 bailouts)
- `pnpm check:i18n` -> PASS (9 languages, 0 missing, 0 problems).
- `pnpm check:ratchets` -> PASS (all 35 ratchets pass; `file-lines-over-1000: 0/0`, `casts-to-any: 0/0`, `host-core-src-lines` net <= 0).
- `python3 scripts/v1-lift.py --check` -> PASS (1571 lifted, 228 bridges, 68 externals, 0 problems).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (`discipline: 0 finding(s)`).
- Release Hermes iOS Simulator (`node scripts/mobile-testflight.ts --simulator --variant production` + incremental rebuild on `f811fedbab9`) -> PASS (`** BUILD SUCCEEDED **`, 0 JS errors, live paired end-to-end screenshots uploaded to PR).
- `NOT RUN:` Full 845-file `@goat/mobile` test suite after `f811fedbab9` (targeted suites + compiler + Hermes + ratchets ran fresh; full CI runs on PR); physical iPhone/Android hardware camera & OS Local Network permission prompt (verified via unit tests and iOS Simulator no-camera + live Pen pairing); Android emulator build/boot.
