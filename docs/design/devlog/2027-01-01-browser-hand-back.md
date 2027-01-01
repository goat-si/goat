# Handing a browser tab back to the agent

After "Take over" and "Hand back" on a tab of the desktop app, the tab stayed with the person for the host until the agent claimed it. The
host therefore refused Done on a CAPTCHA every time (`crates/goat2-host-screen/src/screen/handoff_lease.rs`).

## Decisions

- **Handing a tab back returns it at once** and reports that to the host, like the end of a click or of typing. The agent has to observe
  the page before it acts.
- **Only the person can hand a tab back.** The app also ends takeovers by itself: a request closes, a run is stopped, a thread leaves the
  page, or the page of the tab goes away. Somebody may still be typing then, so nothing changes there and the agent has to claim the tab. The
  page sends `handedBack` with "Hand back" and "Resume" only, and a missing value means no.
- **Not while a person acts** in the page, here or through a live picture on another machine.
- **Handing back works after the page was replaced.** The app had already forgotten the takeover then, while its bar was still shown.

## Known limits

- "Hand back" sends the release and the answer to an open request over two connections. When the answer arrives first, the host can still
  refuse it once. The card for a CAPTCHA tries again by itself.
- The bar of a takeover stays after the page was replaced, until the person presses it.
