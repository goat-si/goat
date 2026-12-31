# Keyboard focus and click recovery after scrolling

## Goal and baseline

W3-C-2 started at `fdf5020d277546f37dc11bd88f3a2c9fbf56e843`. A targeted input should stop if a page
redirects focus. A timed click should still wait for a loading layer when its target starts below the fold.

At the baseline, `apps/desktop/src/screen/ScreenTabInputLanding.ts:77` accepted any existing target without a
filled flag. `crates/goat2-host-screen/src/direct_cdp/ops_input/landing.rs:31` made a similar exception for
non-fields. The Desktop coverage wait at `apps/desktop/src/screen/ScreenTabTargetWait.ts:87` could finish
before scrolling revealed the layer. Direct CDP stopped retrying once the scroll had gone out.

GOAT 1 at `916b5ccc1b2` checked the active element at `apps/server/src/preview/focusedTextTarget.ts:136-145`
and checked again before dispatch at `apps/server/src/preview/ServerBrowserPage.ts:836-871`. Its guest
routing followed active frames at `apps/desktop/src/preview/GuestInput.ts:23-44`. These are behavior
references. The new check uses the existing GOAT 2 isolated worlds and click path.

## Decisions

- Share `packages/browser-core/src/page-scripts/active_input_kind.js` between Desktop and Direct CDP. Check
  the named control, an associated label or a single field inside a wrapper, including the chain of active
  shadow hosts and frames. Keep the click outcome distinct from a completed keyboard edit.
- Check again between edits, always allowing the release of a held key. A redirect before keys go out gives
  `focus_mismatch`. Once part of an edit may have landed, the existing unknown outcome prevents a blind retry.
- Keep the same node during the original click timeout. Recheck the actual hit after scrolling and sticky
  clearance, treat edge dialogs as obstructions, and take the click witness after the wait in both engines.
- The Direct CDP dispatcher accepts a target on `press_key`. The public relay at
  `crates/goat2-contracts/src/screen_relay/request.rs:201` has no target yet. W3-B owns that follow-up.

## Verification

- Observed with Chrome 157. The original Desktop witness suite passed 7/7. With the row forced below the
  fold the click returned `scrolled_occluded`, and clicking a redirecting label sent text to a different
  field. The failing cases are pinned at `0256f13cfbbd`. Both engines also reported success when Enter
  redirected the second line of a multiline edit.
- The focused Rust command `cargo test --locked -p goat2-host-screen direct_cdp::ops_input` passed 32/32
  on the implementation in `a48f1116d3`, including the dialog interruption and multiline checks.
- Production tip `69c0dcacf772590bc7ec18691455adc292391bcb` passed `node scripts/check-discipline.ts`,
  Desktop and browser-core type checks, 149 browser-core tests, the Desktop build and all six boot tests.
  Boot size was 199,852 bytes. `git merge-tree --write-tree` was clean against the Batch 17 candidate
  `634d3cdd31d5cbbdae468d023b0acca5677cb21f`. Final verification and review are recorded in the PR handoff.
- NOT RUN: Chrome 159 and macOS. The Linux fixture forces the reported viewport condition on Chrome 157.

## Review and follow-up

The first broader run exposed a coordinate-only clear incorrectly requiring a named focus and a stack
overflow in the dialog test. Commit `b72fc5751504` deferred point classification until there is text and
kept the dispatch future off the witness stack. With the default stack size, `cargo test --locked -p
goat2-host-screen -- --test-threads=3` then reported 1,416 unit, 3 integration and 1 doc test passed.
The one ignored test requires a signed-in Aside.

Independent review of `b72fc5751504` found that a click could reassign a label and timed clicks could stop
while the node was still hidden. Both engines reproduced the changed-label failure. Pin the original control
in the isolated world before clicking, check it again before the first and subsequent edits, keep waiting
for the pinned hidden node and stop focus reads when a dialog opens. The focused rerun of the 32 input
cases plus the dialog and coordinate tests passed 34/34. The Desktop build stayed at 199,852 bytes.
