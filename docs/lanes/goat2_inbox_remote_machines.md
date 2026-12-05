# Pen-linked machines in the Inbox

## Scope

A question, approval or resend on host B should appear on host A when its Pen link relays the thread card. The Inbox opens the owning thread to answer. A peer missing thread-view support should show an update instruction naming that machine. Verify the desktop Inbox, badge, tray, notifications and phone Inbox, including equal thread IDs on different machines.

## Reproduction

- Base `e05fea9e56`. Desktop InboxBridge selected local cards for log subscriptions and represented every waiting remote card with a summary row. The scoped remote watch regression failed on that selection.
- On the desktop notification path two cards named `shared` on different machines produced zero banners for the remote approval. On the badge path deleting the remote card left the count at 4 even though only the one local ask remained. The tray consumes that badge count.
- The phone shell projected open asks without the resend count. A pending feed entry and a relayed card could double-count a request and resolve the thread ref against the receiving host.
- In GOAT 1 `origin/dev` at `98ff572b9c`, `apps/web/src/components/decisions/useDecisionInbox.ts:168` checks the environment and thread together. `apps/mobile/src/features/decisions/useDecisionInbox.ts:339` answers through the selected item's environment.

## Verification and landing

- Real PenLinks card replay, Rust test commit `8a83d0f0ef`: B had two open asks plus one resend, and A received all three counts and B's machine identity. This reproduces the input to the Inbox. The relay needed no field change for that path.
- The coordinator and badge now retain the store's machine-qualified key on full and incremental updates. The regression run failed twice (52 tests passed). After the change those suites and the tray suite passed (64 tests).
- Rust proof head `7cb9e94f3960d6667a2fe5c3287bea09928e486d`: all 36 cases in `cargo test -p goat2-host --test remote_thread_view` passed, including questions, approvals, resends and older-peer refusal. Independent Terra review approved this head and Desk B received READY for `goat2_inbox_remote_host_proof`. The UI uses the existing host contract.
- The desktop watches up to 200 remote waiting threads, separately from local threads. On the phone, 200 relayed details load while overflow rows open on demand. A remote request keeps its owner through replies and notifications even if a local thread has the same ID. An outdated peer shows localized update guidance. Chromium renders passed at 360 and 1100 pixels in light and dark themes.
- Phone regression suites for screen actions, overflow, older peers and translations passed (77 tests). The runtime suite exercises raw thread ID, target machine and answer body, including resend/drop. An isolated two-host renderer probe recorded exact typed question answers, approval acceptance and a dropped resend on B. All three threads cleared on B.
- **LANDED** on `goat2` at `64436f8e334372b72c1086222c37b112f580207e` (reviewed TS head `69d4d4b5a8`). Workspace typechecks, ratchets, lift check and the post-push compile gate passed. The full phone gate reported 7,443 passed and one skipped.
- A separate O-2 fixture seeded a persisted uncertain-delivery request on B. The renderer showed the resend in A’s Inbox. Drop resolved on B and the Inbox, badge and tray cleared on A. That fixture used two real hosts with loopback peer transport and captured the desktop bridge calls. Live Pen transport, a native tray and a physical handset were outside this verification run.
- The two Rust tests are a separate **READY** handoff to Desk B. The production change uses existing wire fields and shipped independently.
