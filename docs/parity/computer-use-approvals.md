# Computer use approvals, app leases and the screen pause

Host logic: `crates/goat2-host/src/cua/approvals.rs`, `leases.rs`, `input_log.rs` (lane P3-U slice 3a). The card UI and the wiring into `screen_run`'s app engine come in later slices.

**Approval card** (PRD browser.md: "Allow once / Always allow / Deny, Requested by"). v1 had no per-app card: a thread was admitted to apps through the `computer_use.request` / `computer_use.grant` handoff (`apps/server/src/cua/ComputerUseLeases.ts` @ `25cd07b7ba5`), and the composer's approval actions were Approve / Always allow this session / Decline. GOAT 2's scopes (owner decision 2026-11-30, matching v1's per-session scope for Always allow):

- Allow once: the app for this thread until the current run ends.
- Always allow: the app for this thread across runs and host restarts, until revoked or the thread is deleted. Not shared with other threads. Kept in the thread's log: a later run (or a restarted host) finds the person's AcceptForSession on any earlier run's approval request for that app (cua::desk always_allowed) and admits it without a new card. Revoking from the UI is not built yet.
- Deny: refused (`app_denied`, nothing sent) for this thread until the current run ends; the next run may ask again. This run's answer outranks Always allow.
- Apps the capability manifest never lets the driver touch (GOAT itself, credential stores, System Settings) are never offered and cannot be approved, also not through a hand-edited store.

**App leases** port v1 `ComputerUseAppLeases.ts` (ADR-0023 D17) unchanged in behaviour: another thread's input on a leased app, or a desktop-wide input that could reach it, is refused `app_busy` with nothing sent; reads need no lease; a lease meets on the process or the app key and lapses 60 s after the holder's last input; Stop, turn end and Stop all release it. v1's per-call tickets (a call still out in the app holds it, H2/H3) are not ported yet: the screen port serializes a thread's calls, and tickets come with the port wiring.

**Screen pause: deliberate difference.** v1 at `25cd07b7ba5` told a person's input apart from the agents' own (`agentInputLog.ts`, ported unchanged: 50 ms before a call, 500 ms after it, runs capped at 10 s, 10 s memory, unknown kinds are a person's) but did not pause admitted work. GOAT 2's PRD asks for "Paused, you used the screen · Resume": the first judged event that no live agent call of its kind covers (an open call covers until it ends, however long; no 10 s run cap for the pause, so an agent never pauses the host with its own input) pauses every app input on the host (`screen_paused`, nothing sent; reads go on) until a person resumes. Events older than 10 s or more than 60 s from the host's clock are not judged.
