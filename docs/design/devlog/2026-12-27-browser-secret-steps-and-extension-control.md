# Browser secrets: two-step logins, sign-in frames, headless fills, and extension control

## Goal

An agent signs in with one saved login when the site asks for the password on a second page, and when the sign-in form is
in a frame of another site. The headless browser can fill saved credentials too. In the Chrome extension a person who only
scrolls does not take the tab away from the agent, and secret fields are found wherever the page keeps them.

## Baseline & Audit Evidence

Baseline: `goat2` @ `4bd4fa0f99`, 2026-12-27. Each item failed a test on the baseline or with the fix reverted.

- A login fill that typed only the username spent the `secretRef`. The password step had nothing left to fill.
- The desktop fenced a page after any login fill, also when no password had been typed.
- A fill was bound to the origin of the page, so a sign-in frame of another site was refused.
- The headless browser refused every fill operation.
- The extension's watcher (`apps/chrome-extension/src/humanYield.ts`) treated a wheel event as the person taking over, and
  an agent press that arrived after its command had ended as the person's.
- The extension's probe (`apps/chrome-extension/src/sensitiveSurface.ts`) knew English labels only, did not look into
  shadow roots, and ran in the page's own world, where the page can replace the DOM functions it uses.

## Decisions

- **Only an answer that lists the username and nothing else keeps the login** (lane). The username is cleared, and the
  password stays for one more fill within ten minutes. That fill spends the ref whatever it reports, unless nothing was
  typed. Any other partial or uncertain answer spends it at once.
- **A hidden password field next to a visible username field belongs to a later step** (lane), so it is not filled.
- **The host binds the credential to the frame's origin, and the backend proves it** (brief). The host reads the frame from
  the last observation and checks blocked hosts for the page and the frame. The backend compares the origin of the
  document that holds the field right before typing. The cell passes the element it clicked as `clickedRef` for this
  (coordinator approved the edit of `crates/goat2-screen-cell/src/prelude.js`).
- **Headless fills keep the desktop's fence** (brief). Filled values are hidden from later results of the thread.
- **The agent's input is recognised by what was sent** (lane). The extension notes the press or key a command causes.
  During the command and for 200 ms after it, one event of that kind counts as the agent's, wherever it lands, because
  zoom moves coordinates. For up to one second only the exact press or key does. At most 32 are remembered. Anything else
  is the person's at once, also during a command. A synthesized gesture does not say which presses it causes, so every
  press counts as the agent's until 200 ms after it.
- **The probe asks for its isolated world each time** (lane). A context id kept across a navigation can name another
  document. When no such world can be made, the action is refused.
- **What the probe did not walk counts as holding a secret** (lane): shadow roots more than 32 deep, frames more than 8 deep
  or past 64 documents. This only refuses script fills.
- **A tab is selected by the address the agent is shown** (review finding). The headless browser matched the real one, also
  in part, so a password that a page puts in its address could be guessed piece by piece. The desktop already did this.
  A page that a dialog blocks shows no address, so it is selected by its id.
- **Routes count like scripts in the headless browser** (review finding). A route can answer the page's own script request
  with one the agent wrote, and whether a route matches tells what an address holds. So a page that may hold a secret
  takes no route, a page with a route takes no secret, and neither does a tab whose route could answer with content of
  the agent's, until it closes. An agent that mocks requests signs in from another tab. A wait for a download is refused
  after a fill too, as on the desktop.
- **The press that clicks Take over does not answer for it** (review finding). It was reported as a click on the page.
- **Checkboxes and buttons are not secret fields** (lane). "비밀번호 표시" (show password) is a control, and it holds no secret.
- **The label pattern is a copy** (lane). The shared package does not export it. A test compares the two. "패스코드" is not in
  the shared pattern and is added in the extension only.

## Verification Proofs

Linux, real Chromium. The pull request lists the results on its final commit.

- The extension end-to-end run has a new suite 7. It fails on the baseline watcher (a wheel event takes the tab) and on the
  baseline probe (a password field in a shadow root is filled), and passes now. A second DevTools connection plays the person.
- Two-step logins and sign-in frames run through a cell against a real headless browser and a local site.

NOT RUN: macOS and Windows, a packaged desktop app, a signed extension build, the full `goat2-host` suite.

## Open Gaps

- `the_setting_decides_what_real_captures_hide` fails with full Chromium on the baseline too. With full Chromium a secret in
  use that shows in a frame of another site does not cover the screenshot. With the headless shell it passes, but once in
  five full runs of this change it failed at another place: a page whose stylesheet adds the secret gave a picture. Four
  full runs of the baseline did not show that, which is too few to tell. This change does not touch that code. Next step:
  the owner of screenshot redaction.
- Desktop routes have neither rule: `AutomationRoutes.ts` matches the real address and does not ask the fence (read in the
  code, not tried). Next step: give them the same rules.
- A press the agent sends into a frame never reaches the watcher of the page. A person's press on the page in the 200 ms
  after it is taken for the agent's. The next one is noticed.
- The extension watches the page's own document. A person's press inside a frame of the page is not noticed, as before.
- A closed shadow root cannot be read by the probe, as before.
- The extension has no exemption for hints such as "do not write passwords here", so it refuses to type there.
- The desktop case that chooses a file through a button in an iframe can fail in a run of its whole file, on the baseline
  too (8 of 8 runs with full Chromium). Alone it passes. The cause is not known.
- Filled values of a thread stay masked after its last tab closes, for the 64 such threads that filled last.
