# Save a login from the built-in browser

## Goal

After a person signs in to a site in the built-in browser, GOAT offers to save that login in the Vault. The password stays in
Electron main. The app window sees the site and the user name.

## Baseline & Audit Evidence

Base `c848569e7cc9d16137daf725c993d64546892985`, observed on 2026-12-31.

- The Vault can seal a login (`crates/goat2-host-secrets/src/vault/items.rs:299` `create_item`), but no host command reaches it.
  `create_secret` stores one value without a user name, and `unlock_vault` answers "not available"
  (`crates/goat2-host-ports/src/api/ws_host.rs:203`). Another change adds the commands to save and check a login.
- `isSensitiveField` counts every password input as sensitive, so it cannot tell a password from a card code or a PIN.
- Popup windows get only the prompt preload and frames inside a page get none, so sign-ins there are not seen.

## Decisions

- Four pull requests: the broker, then field rules with unlock, then the capture in the page, then the bar. The
  capture is off until the host can save a login. `mainSubsystemInstall.ts` passes no writer, and without one no page is armed.
- Main decides whether a sign-in worked. It asks the page after 1 second, then less and less often, and after each navigation. The
  offer appears when two answers two seconds apart show no password field. A page that has drawn nothing counts as loading. An error next to a visible password field, an HTTP error, 60 seconds or a
  closed tab ends it. Chromium also waits for a separate sign of success. Firefox offers at once, also for a wrong password.
- Each document gets a token bound to its site, and a sign-in counts for the site of its token. The page's main frame must send it.
  One late sign-in of the page before is accepted, because the message can arrive after a navigation.
- Nothing is offered for a page an agent acted in, or for a private session.
- A password is replaced only after the person saw "update" for that user name. The window sends back the user name it showed the
  update for, so a double click cannot answer a question that just appeared. Without consent the Vault answers "exists". That
  covers an edited user name, another tab that saved the same login meanwhile, and a check refused by the host's rate limit.
- An offer needs a page without a password field and without an error. A failed load ends the attempt.
- The writer gets a copy of the password that is zeroed when the call ends, so closing the tab can wipe the held one.
- Only https sites are offered.
- The page sends field names and labels, and main decides which fields can hold a login. Card codes, PINs, one-time codes, identity
  numbers and search boxes are refused.
- While the page asks for a one-time code, the login is held within the same 60 seconds. A move to another site during that step
  discards it.
- A user name from an earlier step of the same site is kept for 60 seconds and joins the password that follows. An offer uses it up, and
  a later user name field that is empty or refused clears it.
- A page with more than 100 visible fields, or with a field main cannot read, counts as not finished.
- Unlock asks for Touch ID where the Mac has it, then opens the Vault and saves the logins that wait. It adds no consent: a password
  is replaced only if the person had agreed to that update before.
- A new password during the code step ends the attempt. Main cannot tell which of the two worked.
- The repository policy reads the list of allowed clipboard writers from the base branch, so the entry for the password copy landed
  before the code.
- A copied password leaves the clipboard after 30 seconds and at quit, if it is still there. Clipboard histories are asked to skip
  it. A write that lands late gets its own clear. A clipboard that cannot be read is emptied.
- The bar sits above the page of the tab that signed in, takes no focus and shows the whole site. It gets no password and no length.
- `preload.cts` bundles `preview/channels.ts`. The hand-written copy of the names and the test that compared both are gone.
- The page capture installs its listeners only when main arms the page. Seven signals start a capture: a submitted form, Enter, a
  click on a sign-in button, a changed address, a removed field, a hidden field, and leaving the page.
- The address, field and leaving signals need a press in the ten seconds before, after the last typing. The address and field signals
  also need an answered request that started after the press. Cancel, Escape and following a link end the attempt. A button that
  shows the password, asks for a new one or signs in with another account does not count as a press.
- A field that is swapped for a visible one with the same text counts as still there.
- Leaving is read at beforeunload. At pagehide main may no longer know the document as the sender.
- The page keeps a reference to the fields, never a value, and holds shadow roots weakly. An attempt that goes nowhere is dropped
  after ten seconds. Names and values are cut or refused at the limits main has.
- Main also reads fields and errors in open shadow roots of a page where nobody typed yet. A page that draws only a closed one counts
  as loading and gets no offer.
- A field that was masked once counts as a password field for good, so "show password" does not look like a finished sign-in.

## Active Branches/SHAs

| Branch | Scope |
|---|---|
| `feat/browser-w4b2-1-electron-save-login` | broker, IPC, bridge, registration |
| `feat/browser-w4b2-1b-login-rules-unlock` | field rules, one-time-code step, unlock |
| `feat/browser-w4b2-2-login-capture` | capture in the page |
| `feat/browser-w4b2-3-save-login-bar` | bar, password copy, shared channel names |

## Verification Proofs

- Desktop typecheck and the touched suites pass. Fifty-five single guards were removed one at a time from the broker, its IPC and the
  field rules, and the suite failed each time.
- The channel names of the feature live in `loginOfferIpc.ts` and not in `IPC_CHANNELS`, which loads at startup. The boot chunk is
  199,839 bytes of 200,000. The first version was 19 bytes over, and the batch run found it.
- Sixty-one fixture pages ran in Electron 45 with the real preload and broker, trusted input events and a stand-in for the Vault: the
  seven signals one by one, wrong passwords, a code step, two-step and sign-up forms, shadow DOM, Back, Cancel, a link, an ignored
  form, a form a script submitted, and presses that are no sign-in. Twenty-six guards of the capture were removed one at a time, and the matching page failed each time.
  The runner is a local script and is not part of the repository.
- NOT RUN: a sign-in on a real site, and saving to the real Vault. The host command is missing.
- NOT RUN: a real Touch ID prompt. The tests use a stand-in.

## Open Gaps

- Zeroing covers the buffers GOAT owns. JavaScript strings, IPC copies and the JSON text sent to the host stay until they are freed.
- A site that hides its form before it shows an error can lead to a wrong offer. The person decides about every save.
- A page that keeps a short number field in view after the sign-in, such as a postal code, looks like a code step and gets no offer.
- A page that shows its frame at once and its sign-in form with the error more than two seconds later can still lead to a wrong offer.
- A sign-in that moves to another site right after the one-time code is not offered.
- Popups, frames inside a page and closed shadow roots are not seen. A page restored by Back is not armed again.
- Force quit ends the app without the clear, so a password copied in the last 30 seconds stays on the clipboard.
- With invisible direction marks in a pasted user name, the bar saves a new login but cannot update a saved one until they are removed.
- The "copied" note stays after the 30 seconds. A screen reader may not announce the bar when it appears.
