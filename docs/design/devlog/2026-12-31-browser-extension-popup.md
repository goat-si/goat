# Browser extension popup and Settings card

## Goal
A person sees in the browser and in GOAT whether the extension works, what GOAT controls, and what to do next.

## Baseline
`origin/goat2` at `31e4a6814f`, captured in Chromium 1260 with the production broker.

- The popup said "Connecting" for a missing native host, for a host that does not know the extension, and for a closed GOAT.
  Chrome gives the reason only in `runtime.lastError` inside the port's `onDisconnect`, and nothing read it.
- The popup read its state once, when it opened.
- The Settings card listed profiles and browsers in two boxes, and read its state once.

## Decisions
- `nativeHostFailure.ts` reads the reason. A missing, forbidden or broken native host is an error with its own next step. A host
  that quit is still waited for.
- The popup has one state, one sentence and one button. The button takes over every tab GOAT controls, or hands all of them back.
  It covers the tabs GOAT controls at that moment. GOAT can still open a new tab, because a lasting pause needs the service worker.
- The profile label and "Detach all tabs" moved from the popup to Options.
- An open popup asks again every 1.5 s, and a visible Settings card every 5 s. The card does not read over a running action, its
  error or an open takeover question.
- The Settings card always lists Chrome and Aside. Aside reads "Not available on this computer" until the host lists it.
  The popup takes the browser name from `detectBrowserFamilyAndVersion`, so Aside detection reaches it without a change here.
- The host does not learn whether file URL access is on. The card says where to find the switch, and the popup shows its state.

## Follow-up
- Send `fileSchemeAccess` in the extension's hello and return it in the bridge status, then show it per profile in the card.
- A pause that also holds for new tabs, and state changes pushed to the popup in place of polling.

## Verification
- `pnpm --filter @goat2/chrome-extension typecheck`, `test`, `build`, `lint:bundle` and `test:e2e`.
- `ChromeExtensionBridgeCard.test.tsx` and `SettingsNav.test.tsx`.
- Popup captures in Chromium with the real extension and broker, in all states, Light and Dark.
- Card captures at 1440 and 390 px, Light and Dark, on the web fake host with a stubbed status answer.
- NOT RUN: the card against a real host (this machine has no OpenSSL headers to build one).
- NOT RUN: the popup in Aside (no Aside on Linux).
