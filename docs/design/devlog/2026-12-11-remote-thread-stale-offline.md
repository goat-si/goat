# Remote thread goes blank with "<machine> is offline or unreachable" while the machine is online

## Symptom (owner, 2026-12-11)

A thread on another machine (`mbp-hub`) left open on `travel mac` went blank: every message gone, the composer at the
top, and "mbp-hub is offline or unreachable" with Retry. At the same moment the sidebar showed mbp online and the
details card received live telemetry. Switching threads and back, or reloading, restored it. Retry sat partly under
the floating details card.

## Root cause (base `origin/goat2` at `adee78d404`)

Three layers, each enough to leave the view stuck or blank:

1. Host relay: `crates/goat2-host-ws/src/ws/remote_thread.rs` `forward` treated any lost Pen stream after the owner
   had answered (`Relayed::Lost { answered: true }`) as final and sent `remote_unreachable` "<name> is offline or
   unreachable". A Pen path change, relay reconnect or laptop sleep drops the stream while the machine stays up.
2. Client: `@goat2/client` folded the error into `subscriptionError` with `caughtUp: false` and never subscribed
   again; only a manual Retry (`retryThreadView`, a full replay that empties the lines) or reopening the thread
   (`watchThread`, a resume from the cursor) recovered it.
3. Web: `apps/web/src/threads/settledLines.tsx` `useSettledLines` holds a not-caught-up subscription's opening
   lines. The error flipped `caughtUp` off on the same subId, so it fell back to the lines held when the
   subscription began (none for a thread opened fresh): the blank timeline. `ThreadColumn.tsx` also replaced the
   whole timeline with the alert, placed with a flat 16 px margin outside the chat lane, so the floating details card
   covered its Retry.

Mobile (`packages/client-runtime` `threadSubscriptionRecovery.ts`) already retries an expected subscription failure
with a 250 ms .. 30 s backoff; it gains the host fix without app changes.

## Fix

- Host: a subscription whose stream is lost after the owner answered re-dials (`REDIAL_BACKOFF` 250 ms, 1 s, 3 s)
  and resubscribes after the last line relayed (`Resume`: the caught-up cursor's epoch, moved by each relayed line
  seq; a `thread_reset` clears it), the same position the owner's own `Again::Resume` uses. Only when every re-dial
  fails does the viewer get `remote_unreachable`; the counter starts over once a stream catches up again.
- Client: `packages/goat2-client/src/remoteThreadRecovery.ts` arms a retry for a watched view refused with
  `remote_unreachable` (1 s doubling to 30 s), resumes it from its cursor with its lines kept, tries at once when
  that machine's cards start over (it is linked again), and ends on catch-up, close, disconnect or another error
  code. Retry on such a view resumes the same way.
- Web: a view with a subscription error shows every line it holds; the notice sits above them in the composer's chat
  lane (`--chat-lane-inset-start/end` plus the composer gutter, max 672 px), clear of the details card. With no lines
  the composer stays at the bottom.

## Proof (red on base, green after)

- `cargo test -p goat2-host --test remote_thread_view a_dropped_stream`: on base
  `a_dropped_stream_of_an_open_remote_thread_resumes_on_a_fresh_one` failed with
  `{"type":"error","subId":"s","code":"remote_unreachable","message":"stale display name is offline or unreachable"}`;
  after the fix both tests pass (the cut stream resumes with no line twice; a machine that stays away is still reported
  offline and opens again once back).
- `packages/goat2-client` `src/hostClient/remoteThreadRecovery.test.ts`: 4/4 failed on base, 4/4 pass.
- `apps/web` `src/threads/remoteResendHold.component.test.tsx` (unreachable notice case): on base the page text was
  "macmini is offline or unreachableRetryAsk anything..." with no messages; after the fix the lines stay, the notice
  is inside the lane wrapper and Retry resumes from `{epoch: "e1", seq: 1}`.

NOT RUN: a live two-Mac Pen drop (travel mac -> mbp-hub); a Hermes/simulator run (no `apps/mobile` code changed).

## Review

Independent review (Codex `gpt-6.1-terra`, high) of `c105a6e08a`: approve, 0 P0 / 0 P1. Two P2s fixed in this PR,
each with a test that failed before its fix (`remoteThreadRecovery.test.ts`):

- A retry went through `planThreadSubscribe`'s fresh branch for a finished thread whose kept window held no question
  (or a fork without inherited history) and emptied the view on every attempt; a recovery resume now keeps the view
  (`planThreadSubscribe(..., { keep: true })`).
- Each refused cursor attempt left its subId in `resumedSubs`; a refusal or close now ends it.

Fix forward: `apps/web/src/bot-home/WorkerPanel.tsx` still replaces its kept activity with the error while offline.
