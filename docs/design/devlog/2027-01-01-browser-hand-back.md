# Handing a browser tab back to the agent

After "Take over" and "Hand back" on a tab of the desktop app, the tab stayed with the person for the host until the agent claimed it. The
host therefore refused Done on a CAPTCHA every time (`crates/goat2-host-screen/src/screen/handoff_lease.rs`).

## Decisions

- **The end of an asked-for takeover returns the tab at once** and is reported to the host, like the end of a click or of typing. The agent
  has to observe the page before it acts.
- **`Manager.ts` says so explicitly.** `Input.ts` publishes the same state when the page of the tab goes away, and then nobody handed the tab
  back.
- **Only the end of a real hold counts, and not while the person acts** in the page or through a live picture.

## Known limits

- The app also ends a hold when the handoff request is answered or its thread leaves the page. The tab returns to the agent then as well.
  Before, the agent could claim it at that point.
