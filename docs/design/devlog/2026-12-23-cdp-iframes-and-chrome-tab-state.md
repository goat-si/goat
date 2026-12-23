# Iframes over CDP and Chrome tab state (PR-BU-5)

Base `041eafec55` (includes #7050, `78084f57a0`). Class C4: it touches permissions, stored pairing keys and what an
agent may read. Everything is in `crates/goat2-host-screen/src` unless a path says otherwise.

## What was wrong

| Area | Before | Now |
|---|---|---|
| Frame moved to its own process | `Page.frameDetached` with `reason: "swap"` deleted the child session that had just attached, so no cross-origin frame ever had one | `direct_cdp/events.rs` keeps the session on a swap |
| External main frame | Registered as the placeholder id `main`, which Chrome refuses for an isolated world, so every in-page call failed | `direct_cdp/tab.rs` reads the real id once; a main-frame navigation also sets it |
| `TabUpdated` | A navigation kept the old isolated world, generations, file chooser and screenshot scale | A new address or entering `loading` voids the document (`TabEntry::invalidate_document`, shared with `on_frame_navigated`); title changes and fragments do not |
| Background tabs | `visibilityState: hidden` meant `unpainted_tab` for good | A loaded, laid-out, non-blank external tab passes; discarded, minimized, loading, blank and 0x0 tabs are still refused |
| Event lag | `Lagged` was skipped | `chrome_bridge/event_bus.rs`: capacity 2048 and a ledger of the latest state per tab |
| Pairing store | A parse error loaded as empty and the next pairing overwrote the file | The original moves to `pairs.json.corrupt` (then `.corrupt.1` ...) and a warning is logged |
| Presence leases | Checked, never taken | Taken, renewed and released by agent ops and a person's takeover |
| External egress proxy | One unused listener per thread | None |
| Child-frame logs | Dropped | Kept in the tab's log ring, except from sensitive frames |

## Decisions

- **Lost events.** An event's position is counted under one lock with the send, so a subscriber that lagged knows which
  positions it missed. It gets `EventsLost` first (every external tab must be observed again), then the latest missed yield,
  detach, removal, tab update, dialog and child session, in order. A user cancel is kept apart from a later detach.
- **Frame ids.** Elements of a cross-origin frame get ids from 2,000,000,000 up, one range per frame document, never
  reused on a tab. An op checks the browser's current frame tree again before anything is sent to the frame.
- **Input in a child frame** goes to the frame's own session in the frame's own coordinates (checked on Chrome 157).
  A drag between two frames is refused.
- **Closed frames.** A frame is read only if it and every frame above it are ordinary http(s) pages. Fenced: the existing
  sensitive hosts and labels (now at any label), blocked hosts, and sign-in, consent, payment and CAPTCHA paths on any host.
  This holds for each frame inside a cross-origin frame too, also when it shares that frame's origin or session, and is
  checked again on the element's current address before an op.
- **Limits.** 5 frame levels, 16 cross-origin frames and 4 s per observation, one element budget for all frames. A frame
  that cannot be read stays a `cross_origin` omission; it never fails the observation.
- **Child logs** (`direct_cdp/oopif_logs.rs`) are matched to the frame that wrote them through its script context. A line
  is kept only from the session's root frame or a frame of the same real origin below it, with no fenced or unknown frame
  above, and shown only when the values of that session were read, so they can be masked. Worker lines are not kept.
  A kept line starts a background read of its own session only, one at a time per session and without a pause, so
  neither a busy frame elsewhere nor a burst of lines delays the masking.
- **Leases.** An agent lease lasts for its op and 30 s after it, or until the turn ends. A person always takes a tab from
  an agent. A Chrome tab that one thread drives is refused to another with `presence_lease_conflict`, for ops as well as
  claims. A tab a person holds is refused with `user_in_control` even after their lease ran out, checked again under the
  state lock when the tab changes threads.
- **Corrupt pairing store.** The bridge starts with the pairs it can still read and writes them back at once. If the original cannot be set aside it
  does not start. A profile whose key was lost must pair again.

## Review

An independent review of `fd13912a97` found 0 P0 and 3 P1: log lines of a fenced frame that shares its parent's session, a
same-origin checkout frame inside a cross-origin one, and a thread claiming a tab a person still held. All three are fixed
with tests, as are its P2 findings: a stale main frame id after a prerendered page is shown, recovered pairings that
were not written back, click points in unevenly scaled frames, agent ops that did not check other threads' leases, input
into a document that replaced the observed one, and unthrottled reads after child log lines.

The second round, on `b80915c8dd`, confirmed those fixes and found one new P1: a 250 ms pause between those reads let a frame
log and clear a password before it was known. The pause is gone. A stale document record after lost events, which kept a
frame refused, is fixed too.

The third round, on `0219bf5390`, confirmed that fix (0 of 60 passwords unmasked through a real host) and found one more P1 in
the same read: it asked every child frame for its frame tree first, so one busy or hung frame delayed the masking for all.
Each session is now read on its own.

The fourth round, on `477d6fb246`, found 0 P0 and 0 P1. Two of its P2 findings are fixed: values from an incomplete read are
remembered for masking, and the browser test waits for every frame before it counts them (it had failed once in 173 runs).

## Merge with `goat2` at `04f0236463`

#7073 rewrote parts of the same files. Both sides are kept, with these choices:

- The network record and `networkIdle` follow the tab's own session. Child-frame events go to the logs only.
- Lost events also end the open requests `networkIdle` counts, as their ends may be among the lost ones.
- `unroute` takes no agent lease, so another thread's lease cannot keep a page on mocked answers.
- An attached frame's address and parent are always recorded, which covers the external-tab case of #7073.

## Merge with `goat2` at `17c6ac7a24`

#7078 changed how secrets and sensitive hosts are modelled. Both sides are kept, with these choices:

- A child frame's cookies carry their names and follow the same rule as the tab's: a preference is no secret.
- `logs` still reads the tab's values, then the child frames', then the remembered ones, now with the shared redactor.
- Tracked requests of child frames keep their session in the key and use the new cap that drops the oldest one.
- Frames are fenced by #7078's host label list at any label except the last, because "id" is also a country's domain.
- A screenshot point is refused as `stale_reference` after a tab update or lost events, as both clear the scale.
- External tabs still start no proxy. New proxies for GOAT's own browser use #7078's per-endpoint loopback grants.

## Cross-origin frames in the page's own process

CI runs a headless shell (160.0.8195.19) that keeps a `localhost` frame in the process of its `127.0.0.1` page. Chromium
announces no child session for such a frame, and the code only knew frames by their session, so all of them stayed
`cross_origin` omissions. Chrome 157 gives the same frame its own process, which is why it passed here. The frames had
loaded: neither the egress guard nor the loopback grants of #7078 were involved. Any browser does the same for another
host of the same site and for another port of the same host.

- A frame is now read on its own when its origin differs from the one around it, with or without a session of its own.
  The fences are the same.
- Input goes to the session. A click point in a frame that shares the page's session is moved out through the frames
  around it, and is refused where one of them does not show it.
- Log lines are matched to the frame that wrote them on the page's own session too. Before, a sign-in frame in the page's
  process logged straight into the tab, on `goat2` as well.
- An observation calls a child frame `child-<n>`. It used the browser's frame id, 32 hexadecimal characters, and about one
  in a hundred holds digits that pass for a card number: the redaction masked the name, and a ref that mixed a child frame
  with an id of the main document was no longer refused. Repeated runs found this.

## Proof

On the merged code with this fix:

- `cargo test -p goat2-host-screen` with the headless shell CI uses: 982 passed, 0 failed, 1 ignored (it needs a signed-in Aside
  app).
- The same with Chrome 157: 981 passed, 1 failed, 1 ignored. The failure is
  `a_function_wait_is_read_only_bounded_and_masked` from #7073, which passes with the headless shell. It fails the same way on
  `goat2` at `17c6ac7a24` without this branch.
- `cross_origin_frames_in_the_pages_process_work_the_same` runs the whole frame test with the frames on another port, which no
  browser isolates. It fails without the fix on both browsers.
- `cargo clippy -p goat2-host-screen --all-targets -- -D warnings`: exit 0.
- `cargo check -p goat2-host -p goat2-host-ws --tests`: exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Red check: the fixes and the merge choices with a test were undone in the source, and the tests that cover them failed.
- `scripts/disk-preflight.sh`: enough free space, but exit 1 because this machine has no kache and no OpenSSL headers.

NOT RUN: `pnpm check:ratchets` (no node packages installed on this machine).

NOT RUN: a signed-in Chrome with the real extension. The external path is covered by a scripted transport and by the broker
over its real local socket.

## Left as it was

- Password fields in a closed shadow root, and same-origin pages in `<object>`, `<embed>` or a closed shadow root, are not
  read for masking, so a page that logs such a value shows it in `logs`. The tab's own page has the same gap on the base.
- A value a page logs and clears within the same script task cannot be read in time and shows in `logs`, in the tab's own
  page as well as in child frames.
- A frame that logs with more than 1024 changing password values makes `logs` refuse for that tab until it closes.
- A claim refused at the last step leaves the tab with the refused thread in the extension until its turn ends.
- A cross-origin frame that is scaled unevenly stays an omission; same-origin ones are placed correctly.
- A page with more than 64 child sessions has the rest omitted, picked by frame id.
- File upload into a cross-origin frame works for GOAT's own browser; the Chrome extension refuses it, so external tabs
  answer `unsupported_oopif_upload`.
- CSS selectors and in-page text waits still look at the main document only. Element refs and role selectors reach frames.
- `packages/browser-core/scripts/sync-direct-cdp-js.mjs --check` already failed on the base. The six scripts changed here
  are byte-identical in both places again; four others still differ.
- An external tab whose debugger detached with `target_closed` stays `Reattaching` until it is closed; nothing outside
  tests completes the re-attach.
