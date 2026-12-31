# W4-C: solve a step in the agent's browser from the thread card

## Goal

An agent that meets a captcha, a sign-in, a code or a payment asks the person. On a phone the card in the thread says which of these it is, opens
the agent's browser tab, and a button there tells the agent to go on.

## Baseline & Audit Evidence

Base `fdf5020d27`, read from the code.

- The host already sends why it needs a person (`HandoffNeed` in `crates/goat2-contracts/src/handoff_request.rs`) and the tab. The phones dropped both.
- The card could take the step over, but the person had to find the browser tab, come back and confirm on the card.
- On Android a thread's card is built from the inbox item, so the reason and the tab have to go through the inbox models.

## Decisions

- One pull request for Android and one for iOS. Together they are over 500 net lines, most of them texts in nine languages.
- "Solve in Browser" takes the step over and opens the tab at once. The tab can be seen before the machine has answered. "Done, Resume Agent" waits
  for that answer, because the machine takes no completion of a step that nobody took over.
- "Done, Resume Agent" first gives back control of the browser and waits until the machine confirms it, for at most five seconds. The release names no
  tab, so the machine ends every control of this phone in the thread. That covers a request that a change of the tab gave up, and one whose answer
  never arrived. Then it completes the same request as the button on the card. The view closes only when the machine has accepted this answer. If the
  release or the answer fails, the view stays open and says so.
- The button can be used once a picture of the step's tab was decoded and drawn. A picture that only arrived can be broken, and a list of tabs that is
  older than the step can show another tab first. The button stays usable when the tab closes afterwards, as after a sign-in.
- On a screen under 620 dp, such as a split screen or a phone with its keyboard open, the controls of the browser scroll. The header, the picture with
  88 dp and "Done, Resume Agent" stay in place, and so does Stop while a whole row of the other controls fits under it. That needs 314 dp, or 358 dp
  while the step shows an error. Below that Stop scrolls too. The header never goes, because it has the way out and the only list of the tabs.
- A machine that is connected directly can list a hand-off without its reason and its tab. The phone then reads the request from its thread, as it
  already does for the approval of a single call.
- A machine behind a hub is reached through the hub, so the card opens the same route as the live view of a running step.
- A route carries plain data only, so the card leaves the step in `RemoteBrowserHandoffs` for the view it opens. It is taken once, and only by a view
  of the same thread and tab. A view that is opened in another way has no such button.
- When the system ends the app in the background, the view comes back without the button. The card in the thread still has its own.
- The cards of the inbox stay as they are. That is a pull request of its own.

## Verification Proofs

Linux x86_64, at `28b8f92469`, which contains `goat2` at `0bcbb62fd1`. The only later commit changes this file.

- With the Rust library: testPreviewDebugRustListUnitTest 743 passed.
- Without it: testPreviewDebugUnitTest 4,551 run, 22 skipped, 0 failed, and testPreviewDebugComposeUnitTest 546 passed.
- Tests: the reason and the tab from the message of the host to the inbox item and to the card, also when the list leaves them out. The route through
  a hub from the button on the card. A refusal that the browser view shows and the thread does not. A second completion that is not sent. An answer
  that waits for the release of a request for control that a change of the tab gave up.
- With the reading of the thread and the wait for the release taken out, exactly the two tests for them failed.
- Rendered sizes at 295, 320, 360 and 540 dp, with and without control and with a long error. A broken picture, then one of another tab, then a valid
  one. Both tests failed with their fixes taken out.
- check-discipline, check-ratchets, check-native-mobile-ratchets and check-surface-parity: passed.

NOT RUN: a real phone or an emulator with a live host. The captures are rendered headless.
NOT RUN: a test with the whole thread page. The card with its route, and the browser view with its button, are tested one by one.

## Open Gaps

- iOS has its own pull request.
- A hub that has no stream to the machine any more confirms a release itself. The machine ends the control when it notices the end of the stream, which
  can take a few seconds. Until then it refuses the agent's action with the advice to look at the page again. A phone that did not accept this answer
  could never finish a step whose page has closed.
- A split screen that also has the keyboard open leaves about 160 dp. Less than a row of the controls can be seen there. With an error of the step the
  picture can go too, until the keyboard closes. Large font sizes need more room than the limits above.
- When the thread's own page ends while the browser view is open, "Done, Resume Agent" has no effect. The card has its own button.
