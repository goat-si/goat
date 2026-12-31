# Attached Chrome: MV3 repair

## Goal
An agent can work in a person's attached Chrome tab: pair on the first try, read a page after a hand-back, use sign-in
pages without touching their secrets, take a covered screenshot, click under the control bar, go back and forward, and
answer dialogs without losing or repeating a click.

## Baseline & Audit Evidence
Baseline `a03f630395`, observed 2026-12-30 on Chrome for Testing 159 with the real broker and Chrome engine
(`crates/goat2-host-screen/examples/chrome_bridge_driver.rs`).

| Defect | Observed on the baseline |
|---|---|
| First pairing | failed 5 of 5: the host's running status started a second handshake, and only the host kept the key |
| B-01 | observe after a hand-back refused, clicks then stale_generation for good |
| B-02 | observe, screenshot and click refused on any page with a password field |
| B-03 | "'Animation.enable' wasn't found": chrome.debugger has no Animation domain |
| B-04 | a dialog answer waits behind the frozen command; a timed-out click still ran, so the retry clicked twice |
| B-04 close | close_tab hung with an open alert and with a beforeunload handler (5 ms after chrome.tabs.discard) |
| B-05 | a click under the control bar refused as occluded |
| B-09 | history always refused by the extension |

Found while fixing: the first request right behind auth.ok was dropped, and after a detach the old page listener used up
the record of the agent's press, so its own click counted as the person taking over.

## Decisions
- The host names its own reading scripts (`direct_cdp/script_effect.rs`), compared as whole strings. Everything else is an
  act. Agent code is always an act.
- Only the agent's own observe, read or screenshot ends the wait after a hand-back. Selector lookups do not.
- The host's label patterns now cover every label the extension refuses, because reads are no longer refused there.
- The control bar is click-through only for a pointer command that lands on it, through a style sheet, so page mutation
  counts stay unchanged.
- Animations in an attached tab are stopped through the Web Animations API. No answer refuses the capture.
- Keep does not hold the debugger (owner's coordinator, 2026-12-30).
- An answer to a dialog has its own lane beside the tab's queue and runs nothing in the page. The payment and sign-in rule
  is checked by the address of the page and of the frame that asks.
- A host command that waited past its budget, or whose host went away, is never sent. This is checked when its turn comes
  and again right before it is sent.
- The end of a turn and the idle timer wait for an open dialog, and not for network recording: the host never sends
  `Network.disable`, so that wait could last forever.
- `chrome.tabs.remove` waits on "leave this page?". The agent's own tab is unloaded first, but only when Chrome reports that
  nobody had used the page when GOAT began to watch it, it has been watched since and it has no frames (their input is not
  seen). Any other page keeps the question,
  because the review found that a person's unsent form would be lost otherwise. The close then ends with a timeout.

- A picture that takes too long is asked for once more, as in the other browsers. The extension gave up after 3 seconds,
  before the host's own 5, and the host read that answer as "unavailable" and did not try again. The host's budget now
  decides, and the refusal names the reason the extension gave (minimized window, page changed, person in control).
  A person who takes the tab ends a picture that is still being made. Nobody asks again in a request's last two seconds.

## Not changed
- Reporting an idle detach to the host. With and without the report the results in Chrome 159 were the same: the host arms
  recording and routes again before each action, the first look finds the frames of other sites, and an element seen
  before the detach is refused until the agent looks again.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `fix/browser-w1b-mv3-p0-repair` | W1-B | pairing, B-01, B-02, B-03, B-05, B-09, harness on the real broker | #8006 |
| `fix/browser-w1b-mv3-queue` | W1-B | B-04, dialogs, close, lifecycle | see the pull request |

## Verification Proofs
Recorded with exact commands in each pull request.

## Open Gaps
1. `page_wait.js` and `page_witness.js` keep narrower label patterns than the extension.
2. `redact.rs` has no label for an expiry date (`유효기간`), and the value sweep skips one and two characters, so a
   two-digit expiry month in a field with only that label can show in a screenshot.
3. Any `Page.captureScreenshot` ends the wait after a hand-back, also one the host refuses afterwards (as before).
4. observe with a scope filter stays refused on sign-in pages until `FILTER_IDS_IN_SCOPE_FN` (`ops.rs`) can be named.
5. A close that Chrome holds back with "leave this page?" ends in a timeout, and the tab's next command waits until the
   person answers.
6. A payment page known only by its headings is not recognised when one of its dialogs is answered. Clicks there are refused.
7. A dialog the person answers in the few milliseconds before the agent's answer reaches the extension can hand that
   answer to the next dialog. The extension refuses it from there on.
8. The control bar stays on a page that was let go while it asked something, until the next navigation.
9. The frame check before unloading an agent's page misses a frame in a shadow root and one the page removed again.
10. A label counts as the secret field it names for every pointer command and for the focus check. A "Show" button inside
    the label of a password field is refused too, and so is scrolling over that label.

Checked in Chrome 159: a page back from the back/forward cache keeps `navigator.userActivation.hasBeenActive`, so a page a
person used counts as used after the restore and after GOAT lets go of the tab and takes it up again.
