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
- The popup has one state, one sentence and one button. The first version of the button took over the tabs GOAT controlled at
  that moment. The pause below replaced it.
- The profile label and "Detach all tabs" moved from the popup to Options.
- An open popup asks again every 1.5 s, and a visible Settings card every 5 s. The card does not read over a running action, its
  error or an open takeover question.
- The Settings card always lists Chrome and Aside. Aside reads "Not available on this computer" until the host lists it.
  The popup takes the browser name from `detectBrowserFamilyAndVersion`, so Aside detection reaches it without a change here.
- The card says where to find the switch for file URLs until every connected profile reports that it is on.

## Pause and file URL access
Second change, on `goat2` at `97138a6d6c`.

- "Pause GOAT" takes every tab GOAT controls and refuses `open_tab` and `claim_user_tab` with `user_in_control` and nothing sent.
  "Resume GOAT" hands back the tabs the pause took. A tab the person had taken over before the pause stays theirs.
- A pause withdraws the tabs being opened the way a lost host does, also when the person resumes before they are done. One that Chrome
  was not asked for yet is refused with nothing sent. One that exists is closed again, unless the person went to it, dragged it out or
  took it, or a thread claimed it, which is asked right before each step and again when Chrome refuses one during a drag. Its page may have loaded, so `open_tab` then fails with "may have been sent" and the
  host reports an unknown outcome.
- A pause that cannot be saved still holds in this worker. The popup says that it may end, and each read of its state tries the save again. The same goes for a pause assumed
  because the saved state could not be read.
- During a pause the fence of `HumanYieldManager` refuses commands for every tab, also one that GOAT never claimed. Only a tab the person hands back during the pause is open to GOAT. That list is not saved, so a restarted worker refuses it again.
- Two popups can ask for opposite things, so changes run one after the other. A saved state that cannot be read counts as a pause.
- The pause is kept in `storage.local`. It outlives the service worker, an update of the extension and a restart of the browser.
  `storage.session` would end it with an update, without the person asking for that. Which tabs the pause took is kept in the session,
  because tab IDs mean nothing after a restart. `KeptPauses` of #8102 keeps the tabs a person has over an update, and leaves out those only
  the pause took. After an update "Resume GOAT" therefore frees every tab except the ones the person took themselves.
- The state belongs to `HumanYieldManager`, which already fences what a person controls.
- The extension's hello says `fileSchemeAccess`, and the bridge status passes it on per profile. Chrome reloads the extension when the
  person changes the switch, so the value of the hello stays true. An older extension or a browser without the switch sends nothing, and
  the card then says nothing about it.

## Follow-up
- A screenshot or close that Chrome already works on when the person pauses is not stopped.
- "Resume GOAT" is not offered while the extension is disconnected.
- A failed read of the file URL switch at startup is reported as off until the extension connects again.
- State changes pushed to the popup in place of polling.

## Verification
- Suite 8 of `test:e2e` fails at times with a refused screenshot. `goat2` at `ebfcb0ba2d` without this change did so in 5 of 16 runs on this
  machine, this branch in 3 of 16. Another of those 16 hung in suite 8, with no cause found.
- `pnpm --filter @goat2/chrome-extension typecheck`, `test`, `build`, `lint:bundle` and `test:e2e`.
- `ChromeExtensionBridgeCard.test.tsx` and `SettingsNav.test.tsx`.
- Popup captures in Chromium with the real extension and broker, in all states, Light and Dark.
- Card captures at 1440 and 390 px, Light and Dark, on the web fake host with a stubbed status answer.
- The new cases fail without the withdrawal, the two ownership checks or the repeated save.
- NOT RUN: the card against a real host, and a pause during a drag in a real browser.
- NOT RUN: the popup in Aside (no Aside on Linux).
