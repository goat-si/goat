# Android and web Google sign-in (2026-12-12)

## Goal

Owner report, 2026-12-12: on Android, tapping Google sign-in shows an error; on the web, the Google sign-in button
cannot be pressed. Done means a phone signs in with Google from the app and from the web, with one tap, and lands back
in GOAT (not on an error or Not Found screen), on Android and iOS, and the web gate works on phones and desktops.

## Baseline & Audit Evidence

Baseline `origin/goat2` `d85132c38a`. Server half: goat-cloud PR #2 (`f2420253dd`, merged and reported live on
auth.trygoat.ai by the cloud lane, 2026-12-12) makes `GET /v1/oauth/{google,github}/start` accept the
`goat2`, `goat2-dev` and `goat2-preview` `://oauth/callback` URIs with mandatory PKCE S256 and 302 back with
`?state=&handoff=`.

- Inferred (goat-cloud `oauth.ts` before #2): the app's start URL carried `callback=goat2://oauth/callback`, which only
  loopback callbacks passed, so the Custom Tab showed the 400 "Invalid callback URL" page (the Android "error"). That
  page's only action is a bare `/device` link, which drops the user code; on `/device` "Continue with Google" refuses
  until a valid code is typed (a likely "web button won't press"). goat-cloud owns both; reported to the cloud lane.
- Observed: `apps/mobile/src/features/cloud/mobileOAuth.ts` matches the live contract (callback, `code_challenge`,
  `code_challenge_method=S256`, 32-char state against `/^[A-Za-z0-9_-]{16,128}$/`, 43-char verifier against
  `/^[A-Za-z0-9._~-]{43,128}$/`, `handoff` callback parameter, `complete-handoff` body). No wire change.
- Inferred, then proven red: Android Custom Tabs hand the 302 to the app as an ordinary deep link (iOS's
  ASWebAuthenticationSession keeps it), and `apps/mobile/src/App.tsx:101` routes every URL `shouldHandleAppLink`
  passes; `apps/mobile/src/Stack.tsx:996` maps anything else to NotFound. So once the server redirects back, every
  Android Google (or bot-channel) sign-in also pushed Not Found over the sign-in card.
- Observed (Playwright, Chromium, `isMobile` 390x844): `apps/web/index.html` declared no viewport, so a phone laid the
  page out 980px wide (`window.innerWidth` 980) and zoomed it out: the gate drew at about 40% with its buttons a few
  pixels apart, and `apps/web/src/hosted/hostedRuntime.ts:88` (`web-mobile-lite` below 768px) never applied on a phone.
  The 2026-12-09 matrix note that "at 390 px the Computers card collapses to 2 of 2 online" measured that 980px layout.
- Observed: Settings > Account's live path called `beginCloudSignIn` directly, so a tap only drew the code sheet and a
  second tap on Open browser opened the page; the mesh-join retry did the same.
- Inferred, no change: `pen/mobile/account_auth.go:80` `slugDeviceNameForLogin` keeps the ASCII part of a Korean name
  ("갤럭시 S25" -> "s25") or falls back to "mobile-phone"; both pass goat-cloud `isValidName`
  (`/^[a-z0-9][a-z0-9._-]{0,31}$/`), so no `bad_proof`.
- Inferred, follow-up: `pen/internal/login/client.go:310` never sends `deviceKind` on `/v1/device/start`, so goat-cloud
  records a phone's login as `host` (its default) and mints a host-class entitlement against host quota; goat-cloud's
  P0-M2-1 comment expects phones to start as `phone`. It does not block sign-in today (the phone never calls
  `/v1/mesh/register`).
- Observed: with expo-web-browser 58.0.6 defaults (`createTask` and `useProxyActivity` true) the Custom Tab starts
  through the proxy activity, where `showInRecents` counts as true, so `showInRecents: false`
  (`mobileOAuth.ts:384`) never adds `FLAG_ACTIVITY_NO_HISTORY`; a 2FA app switch keeps the tab.

## Decisions

- Filter `<scheme>://oauth/callback` (and the Expo Go `/--/` form) in `shouldHandleAppLink`, warm and cold start
  (React Navigation applies `filter` to both).
- Settings > Account and its mesh-join retry start sign-in through `startSignInFromTap`, like the gate.
- Declare `width=device-width, initial-scale=1.0, interactive-widget=resizes-content`. GOAT 1 (`apps/web/index.html:6-7`)
  also sets `viewport-fit=cover`, paid for with safe-area spacers under its composer (`ChatView.tsx`) and sidebar
  that GOAT 2 does not have (it pads only the side gutters, `apps/web/src/index.css:147`), so GOAT 2 stays inside the safe
  areas until those spacers land (insets stay 0, as before). Its own commits: it turns on the phone layouts (hosted M6
  handoff banner, lite workspace) on real phones for the first time; `e2e/hosted-phone-handoff.spec.ts` covers that
  path. The matrix checks layout width per cell, in the Playwright spec and in the goat_screen_run cell, and drops the
  980px-only phone text.
- Settings and its mesh-join retry share one start helper: a failed start keeps the local-only preference (a
  `SignInStartReported` marker) and the host's error shows once, on the session; a blocked tab (phone popup blocker or
  the desktop app's opener) shows the gate's copy on the code sheet. In the desktop app Settings now opens the system
  browser on the first click through `goat2Desktop.openExternal`, as the gate does.
- The brief asked to turn the `await import()` calls in `mobileOAuth.ts` and the sign-in card into static imports. Not
  done: PR #5513 (P13-1) moves these exact calls onto typed loaders (`apps/mobile/src/native/lazyNativeModules.ts`)
  and its devlog shows `import()` of these ESM Expo and app packages is safe in Release (the Release hazard is CommonJS
  getters such as react-native's); static imports made 6 of 7 dependent test files fail (`__DEV__ is not defined`).
- `deviceKind` for phones is left for a C4 follow-up: it changes the entitlement class and quota of every phone
  sign-in and needs a live check.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_android-google-login` | android-google-login lane | mobile deep link, web Settings and viewport | see the PR (2026-12-12) |
| goat-cloud PR #2 | cloud lane | app-scheme callbacks with PKCE | merged `f2420253dd` (2026-12-12) |

## Verification Proofs

On `d3dfe6a2cf` unless noted. Review round 1 on `cc8215197d`: Grok 4.7 xhigh, no P0/P1; two P3 (GOAT 1's
`interactive-widget`, local-only preference cleared on a failed start) fixed red-to-green in `6f6e177155` and
`9cb22520f9`; its P2 (gate safe areas under `viewport-fit=cover`) became moot when `d57a80d351` dropped `cover`. Opus 5.5 (remote, via aside) reported no P0/P1; its full text could not be relayed back,
so Opus 5.5 reviewed `9cb22520f9` locally (round 2): no P0/P1; its P2 items 3 and 4 and P3 items (mesh-join retry,
matrix goat cell, GOAT 1 safe-area spacers) fixed in `d57a80d351`, `48555a7b5d` and `f722756d1d`. Blocked-notice and
mesh-retry cases red on `9cb22520f9`, green after.

- `apps/mobile`: `vp test run src/lib/appLinking.test.ts` -> 6 new cases red on `d85132c38a` + test
  ("expected true to be false"), 98/98 green with the fix (with `openExternalUrl.test.ts`).
- `apps/web`: 4 new Settings > Account cases red before the fix (no tab reserved, opener never called), green after;
  `vitest run --project unit --project unit-compiled src/auth src/settings src/hosted src/app` -> 129 files, 843 tests.
- `apps/web/e2e/auth-gate-google-tap.spec.ts`: both phone cases red without the viewport (innerWidth 980), 4/4 green
  with it. On `f722756d1d`: with `e2e/hosted-phone-handoff.spec.ts` (2) and `e2e/goat-browser-matrix.spec.ts` (16)
  22/22 green; `node --test scripts/goat-browser-e2e.test.ts` 5/5 (the goat cell fails a phone laid out 980px wide).
- On `f722756d1d`: web `src/auth src/settings src/hosted src/app` -> 129 files, 847 tests; `pnpm check:ratchets` caught
  a React Compiler bailout in `AccountSettingsMain` (a ref read reachable from render), fixed in `488b69d145`
  (0 bailouts, ratchets exit 0, Settings tests 20/20).
- `AccountSettingsPage.test.tsx` failed-start case red on `cc8215197d` (local-only preference cleared), green on
  `6f6e177155`.
- `apps/mobile`: `vp test run src/lib src/features/cloud src/features/connection src/startupModuleGraph.test.ts` ->
  132 files, 1362 tests. `tsc --noEmit` (mobile) and `pnpm --filter @goat2/web typecheck` exit 0.
- `pnpm check:ratchets`, `pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts` -> exit 0.
- NOT RUN: Android emulator run of the deep-link fix (no Android SDK on the lane machine).
- NOT RUN: Release Hermes iOS Simulator boot proof (coordinator runs it before merge).
- NOT RUN: a real phone sign-in against live auth.trygoat.ai (owner device).

## Open Gaps

1. Phones start device login as `host` (`pen/internal/login/client.go` sends no `deviceKind`). goat-cloud grants the
   onboarding relay only while the account has a free slot of that kind (`apps/goat-cloud/src/worker.ts` device token),
   so on an account already at `maxHosts` a phone may get no relay and `fetchAccountRoomKeyOverPen` is refused quietly
   (Opus 5.5, read from source). Check with a live account at its host limit; if it reproduces it is P1: send
   `deviceKind: "phone"` from `pen/mobile` (C4: entitlement class and quota of every phone).
2. goat-cloud error pages link to a bare `/device`, which drops the user code (cloud lane).
3. Android end to end on a device or emulator (sign-in returns `success`, not `dismiss`; no Not Found), and a real
   phone pass over the newly active web layouts with the Android keyboard (`resizes-content`).
4. Android process death while the Custom Tab is open: the relaunch drops the callback (no Not Found now, but nothing
   redeems it and `App.tsx` `getInitialURL` skips `launchWorkspaceURL` for the filtered URL); the person taps
   Continue again.
5. `viewport-fit=cover` with GOAT 1's composer and sidebar safe-area spacers.
6. `apps/mobile/src/features/settings/mobileBotChannels.ts:22` hardcodes `goat2://oauth/callback`, so Dev and Preview
   builds return bot-channel OAuth to the production app (predates this work).
7. The matrix's phone fleet-rows cell asserts no preset text; add one that shows with the sidebar folded.
