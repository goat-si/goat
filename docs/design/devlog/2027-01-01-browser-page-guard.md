# An action stays on the page that was checked

Before an action GOAT waits for the first paint, checks the address and looks for a CAPTCHA. After that it still reads the page
before the input goes out. Another page that loads in that time could get a key press, a click or a script that nobody
checked it for. The reviews of the CAPTCHA handoff found this step by step, and the coordinator gave it a change of its own.

## Decisions

- An op that sends input, and an upload, is admitted for the page it was checked on. The page is the document and the surface
  generation of the tab. The second one also moves when the tab gets a new browser session.
- The guard sits in `crates/goat2-host-screen/src/direct_cdp/tab.rs`, where every browser call of an op passes. Until the first input
  of the op, no call reaches another page, whether it reads, scrolls or runs a script. After it the op is free, because the
  input itself may open another page.
- The page is compared and the call is queued under the state lock, so no event fits in between.
- A call to an attached Chrome can wait for room in the queue. `chrome_bridge/broker.rs` now takes the room for a whole command at once
  and says when the command went in. Until then the page is compared again on every try.
- An input whose browser session is gone is not sent again to the new one. The outcome is unknown and the agent looks again.
- Nothing sent is claimed only for a click, hover, key, text or scroll without an element, because these only read before their
  input. The outcome of any other op stays unknown.

## Effects

- A click with a timeout that waits while a new page loads stops. The agent looks again and repeats it.
- An upload button is no longer clicked when its page navigated just before. The answer is `field_mismatch`.

## Limits

- Evaluate is not covered. Its script may land on a page that loaded after the look for a CAPTCHA.
- The parts of one upload compare the page once for each batch. They go to an object of the original document.
- `ops_input/dispatch.rs` belongs to another lane and is unchanged. An open dialog there still counts as a sent input, as before.

## Checks

Code and tests at `14e3602df0ae2240076a581c82be02b8dccec014`, on top of `93bd363ed8213e8e8fda10f0ad36e6ca6e14c2e2`.

- `a_document_that_takes_over_before_an_op_acts_gets_nothing` runs ten cases. It fails without the guard, without the upload
  admission and without the second comparison after a wait for room.
- `an_input_does_not_follow_the_tab_to_a_new_session` fails when only the document is compared, when the lock is released before
  the call is queued, and when the second send is back.
- `a_command_waits_for_room_and_goes_out_whole` fails when room for one part is enough.
- The fixture of `direct_cdp/contract_tests.rs` now hands the browser to a scripted answer. All test cases of the file are kept. The case
  of a page change during the look for a CAPTCHA is the first row of the table above.
- Library suites: screen 1,431 passed, one ignored, and the two known failures `a_selector_does_not_reach_into_a_frame_an_observation_withholds`
  and `a_real_headless_page_draws_webgl_and_webgl2`. host-core 854 passed and three ignored, host-mcp-dispatch 962 passed and one
  ignored, host-ws 859 passed and one ignored.
- Net changes are +82 production lines and no test lines. Discipline has zero findings and the ratchets pass.
- NOT RUN: an attached Chrome session, the packaged app and the workspace suite.

## Round 2 review fixes (rebased/merged onto `51cca23a120e5f047f16d1ddd6d3f4793b9b5a64`)

Round 1 review (`6dbcc681c6`) found three P1s and three P2s. All six are fixed here:

- **NO_SCRIPT retry under lock (`chrome_bridge/broker.rs`, `direct_cdp/tab.rs`):** when `dispatch_cdp_call` re-enters
  with `QUEUED == true`, it clears `QUEUED` and yields once so `tab.rs::send` re-acquires the tab state lock and
  re-verifies page and child-frame scope before queuing the full-script retry.
- **Admitted loader vs broker event lag (`direct_cdp/transport.rs`, `chrome_bridge/broker.rs`, `direct_cdp/tab.rs`):**
  `ADMITTED_LOADER` carries the admitted page's main-frame `loaderId` (`Option<String>`). When scoped, `broker.rs`
  refuses immediately (`stale_generation`, `nothing_sent: true`) if `session.documents` already moved to a different
  loader, and never stamps a newer broker loader than the admitted page knew.
- **Child-frame scope across queue waits (`direct_cdp/oopif.rs`, `direct_cdp/tab.rs`):** split `scope_is_open` into
  `scope_is_open_in(&State, &[String], &FrameScope)` so `tab.rs::send` checks child-frame validity under the state lock
  on every poll before queuing (with `blocked_hosts` read before taking the state lock).
- **Dropped pending RPC cleanup (`chrome_bridge/broker.rs`):** `PendingGuard` removes `req_id` from `pending_map` on
  any drop/cancel/error path unless already answered.
- **Witness reads inside admission & live-view retry preserved (`direct_cdp/ops.rs`, `direct_cdp/tab.rs`):** `ADMITTED`
  now uses `Admission::{Page((u64, u64)), Sent}`, wraps `with_action_witness` on the outside (so the `before` witness
  read cannot reach a new page), and is scoped only when `page.is_some()` (so non-admitted `Input.*` calls like live
  view keep their session-not-found retry behavior).

### Round 2 checks

- `cargo clippy --locked --all-targets -p goat2-host-screen -- -D warnings` (both default and `--features goat2-host-kit/test-support`): 0 warnings.
- Focused tests: 41/41 passed (`chrome_bridge::broker::`, `chrome_bridge::tests::`, `direct_cdp::contract_tests::`, `direct_cdp::oopif::`), covering `NO_SCRIPT` `QUEUED` reset, stale/unseeded `ADMITTED_LOADER`, `PendingGuard` drop cleanup, child-frame loader change during queue wait, `before` witness guard, and live-view session-not-found retry.
- Full `goat2-host-screen` lib suite: 1,431 passed, 1 ignored, 2 known env failures (`a_selector_does_not_reach_into_a_frame_an_observation_withholds` and `a_real_headless_page_draws_webgl_and_webgl2`).
- `cargo fmt --check`: clean; `check-discipline.ts`: 0 findings; `check-ratchets.ts`: PASS (`test-lines-total` delta -5, `test-files-over-1000` delta 0).
- NOT RUN: full workspace test suite, attached Chrome session, packaged app.
