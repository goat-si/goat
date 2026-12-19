# direct_cdp b7 dialog test expires under load (#6564)

## Goal

`direct_cdp::ops_input::tests::b7_direct_cdp_observe_filters_read_page_options_click_checked_timeout_and_dialog_seq`
(crates/goat2-host-screen) passes under CPU load and still fails for a real defect. Issue #6564.

## Baseline & Audit Evidence

Baseline: goat2 `deab308d6b9e` (2026-12-19). `direct_cdp` is unchanged up to goat2 `fd9213187331`.

- Reported (issue #6564): the same panic twice on lidge, `test_support.rs:189:18: expected ok, got Refused
  { reason: Expired, receipt: None }`. One run was `CI lane=full` on `efd8f4e4ef2c` (run 50412194978,
  job 155556637906), the other was PR #6466 on `777bdd5fe1f1` (run 50426662407, job 155592996439).
- Observed in both job logs: the rest of the suite finishes by about 26 s, then the test alone prints
  "running for over 60 seconds" and fails at 61.2 s. That is two 30 s request deadlines
  (`test_support.rs` `soon()`).
- Observed (reproduction): one busy loop per core plus the rest of the goat2-host-screen lib suite in
  a loop (`RUST_TEST_THREADS=4`) on a 4-core Linux VM, with the test run alone 102 times. 29 of 102
  failed, all with the same panic, after 61.7 to 67.2 s. 11 more passed but took more than 20 s.
- Observed (trace of the test's requests under load): the `dialog` op that accepts `confirm()`
  took 30.0 s and returned Ok, then the next `observe` took 30.0 s and returned `Expired`.
- Inferred from code (`deab308d6b9e`): `ops_extra.rs` `dialog` sets `tab.dialog = None` after
  `Page.handleJavaScriptDialog` returns. The test page runs `confirm()` then `prompt()` in one
  task, so the prompt opens as soon as the confirm is answered. The events task
  (`events.rs`, `Page.javascriptDialogOpening`) records the prompt and wakes waiters. When it does
  that before the op task resumes, which is likely on a loaded machine, the op erases the pending
  prompt. From then on the tab looks dialog-free while the page is paused. `known_secrets` in the
  op sends a script into the paused page and waits out the op deadline (30 s, Ok without a url).
  The next `observe` does the same: `race_with_dialog` never fires because the wake-up already
  happened, so it ends in `Expired`. A real agent on a slow machine hits the same thing: the
  prompt can no longer be observed or answered (`dialog` refuses `unavailable`), and every page
  op on the tab expires.
- Origin (`git blame`): #6454 (`ea8cfe4da6`, 2026-12-19 04:18 +0900) moved the clear from before
  the CDP answer to after it and added the post-answer sweep. Before #6454 the clear ran before
  the answer, so a newer dialog could not be erased. #6477 (`4fa541b06f`, 08:04 +0900) did not
  touch this path. The flake does not predate #6477. It starts with #6454.

## Decisions

- Fix in product code (author, from the trace): clear only the dialog that was answered
  (`tab.dialog` seq equals the answered seq). A newer dialog recorded meanwhile stays pending, so
  later ops report it at once, and the post-answer sweep sees it and does not run (url withheld,
  fail closed).
- Rejected after review (round 1 P1, round 2 P1): racing the post-answer secret sweep against the
  dialog state, which would stop the dialog op from waiting out its deadline when a dialog opens
  while the sweep is in flight. `field_secrets` remembers what it sees for later log masking
  (`ops_logs.rs` `sweep_after_log`, `run`). Cancelling an in-flight sweep can drop an
  already computed result that goat2 keeps, which could expose a password the page logged and
  then cleared. The fix keeps `field_secrets` and the sweep exactly as on goat2. See Open Gaps.
- Test: the b7 test is unchanged. Step 6 of the fake-CDP test
  `dialog_event_observe_and_dialog_op_preserve_sanitized_origin_and_url` (`ops_extra_tests.rs`)
  has the fake page open a prompt whose opening event is recorded before the answer returns. A page
  script call while a fake dialog is pending waits until its deadline, as in Chromium. The step
  asserts that the prompt stays pending with the next seq, that no page call ran out, and that
  observe reports the prompt. The 30 s deadline only bounds the red case.
- Review: local, Codex `gpt-6.1-terra` at xhigh, two rounds (AGENTS.md limit). Both rounds found
  the seq check sound. Both P1s were about the sweep race, which was removed.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/direct-cdp-b7-flake-6564` | #6564 lane | `ops_extra.rs` seq-checked clear, `ops_extra_tests.rs` step 6, this entry | see the commit that adds this entry (2026-12-19) |

## Verification Proofs

All on the branch head unless noted. Linux x86_64, 4 cores, Google Chrome 157.

- Loaded loop (setup above), before (`deab308d6b9e`): 29 of 102 runs failed (Expired, 61.7-67.2 s).
- Loaded loop, after (fix): 0 of 200 runs failed. 21 runs passed slowly (up to 33.3 s, Open Gaps 1).
- Red/green: with the seq check removed, step 6 fails (`left: None, right: Some((6, "prompt"))`
  after 30.2 s). With it, the test passes. The b7 test passes in about 1.3 s unloaded.
- `cargo fmt --check -p goat2-host-screen` exit 0. `cargo clippy -p goat2-host-screen --all-targets
  -- -D warnings` exit 0. `cargo test -p goat2-host-screen`: lib 827 passed, 0 failed, 1 ignored.
  Doc-tests 1 passed. `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py`:
  ok, 74 crates, 0 violations. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
  `git diff --check` clean.
- `scripts/disk-preflight.sh`: disk ok (216 GB free). It exits 1 because the dev machine check
  reports kache not installed and no OpenSSL pkg-config on this VM (owner-only fixes). The builds
  above ran without them.

NOT RUN: macOS and Windows (Linux only). NOT RUN: the CI opt-in job `ci:rust-test` for
goat2-host-screen (no PR yet). NOT RUN: a loaded loop on goat2 before #6454 (the start point is
inferred from `git blame` and the code).

## Open Gaps

1. P2, product: when a dialog opens while the `dialog` op's post-answer sweep is already in the
   page (the next dialog comes after the sweep's script was sent), the op still waits out its
   deadline (about 30 s) and then answers Ok without a url. Seen as 21 slow passes in 200 loaded
   runs (11 in 102 before the fix). It does not fail the test. Next step: let the op return when a dialog opens and
   keep the in-flight sweep running in the background until its deadline, so its result is still
   remembered for log masking. Needs its own review because it touches redaction.
2. P3, test: `direct_cdp::pdf_text` tests assert wall-clock budgets (for example
   `pdf_text_tests.rs:178`, 2 s). Under the load loop's busy loops, 3 of 17 runs of the rest of the
   suite failed on 11 of those tests (the worst was 2.15 s against 2 s). They are unrelated to this fix.
   File a separate flaky-test issue.
