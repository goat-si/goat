# Two Rust tests that failed on an unmodified `goat2`

## Goal

Both tests pass on the machines that run them (the second is Unix only) without weaker assertions, sleeps or longer timeouts:

1. `goat2-host-screen`, `direct_cdp::ops_wait::function::tests::a_function_wait_is_read_only_bounded_and_masked`
2. `goat2-host-worktree-runtime`,
   `scheduled_cleanup_snapshots_removes_restores_and_expires_managed_bare_repo_worktree`

## Baseline & Audit Evidence

Baseline `ad85f5ca068263027817f381840c32118c5bf8dd` (`goat2`, 2026-12-24).

### 1. The function wait

- Observed on Linux with Chrome 157.0.8103.50: the test fails at `test_support.rs:189` with
  `Refused { reason: Unknown("evaluation_failed") }`.
- Observed with a temporary print of the browser's answer: the refused expression is
  `({v: document.getElementById('pw').value})`, with `EvalError: Possible side-effect in debug-evaluate`.
- Observed by sending the same `Runtime.evaluate` call (`throwOnSideEffect: true`) to several Chrome releases:
  145, 150, 153, 155, 156, 157 and 158 refuse `document.getElementById`. 159, 160, 161 and 162 accept it. All of them
  accept `document.querySelector` and reading `.value`. Chrome 159 is the stable release on this date (Chrome for
  Testing channel list, read 2026-12-24).
- So the result depends on the installed Chrome. The host is doing what it documents: the browser decides what is
  a side effect, and a refusal changes nothing.
- GOAT's own headless browser is pinned to 157.0.8103.78 (`crates/goat2-host-kit/src/chromium.rs:20`), so agents
  meet the same refusal by default. The error text did not say what to change
  (`crates/goat2-host-screen/src/screen/tabs/args.rs:152`).

### 2. The managed worktree cleanup

- Reported by this lane's macOS task on 2026-12-24, at the baseline (macOS 27.0, APFS, git 2.50.1): the cleanup report
  has no entries, at `host_tests.rs:4455`. It fails the same way with a temp folder that has no symlink in its path.
- Observed on Linux: the test passes, also with a temp folder reached through a symlink. The `/var` symlink of macOS
  is therefore not the cause.
- The test records ownership (`host_tests.rs:4284`) and then sets old modification times on the folder (`:4285`).
  On macOS a modification time earlier than the birth time moves the birth time back too. The recorded birth time no
  longer matches, `managed_record::owns` answers false (`managed_record.rs:31`), and the scan leaves the worktree out
  (`inventory_core.rs:635`). Reported values: recorded `1798129326970400081`, actual `1735689600000000000`.
- Reported by the same task as a control: with the folder aged before it is recorded, the whole test passes on macOS.
- Every other test in that file that ages a folder has no ownership record for it.

## Decisions

Class C2. No contract, stored format or permission changes.

1. Screen test: read the field with `document.querySelector('#pw')`, which every tested release accepts. Also assert
   that the wait was met and that the masked field holds text, so the masking check cannot pass on an empty answer.
2. Error text and the browser guides (`sites.md`, `errors.md`): name `document.querySelector('[id="..."]')` as the
   replacement, for `waitForFunction` only. The text names no version, because an agent may not know its browser's.
   The `[id="..."]` form also works for ids such as `:r1:`. The side-effect guard itself stays as it is. Rewriting an
   agent's expression, or running it again without the guard, would break the promise that a refusal changed nothing.
3. Worktree test: age the folder first, then record it, which is also the order in real use (GOAT records a folder
   when it makes it, and does not backdate it). Assert that the record owns the folder before cleanup runs, so a
   broken fixture fails there with its own message.
4. The birth-time comparison stays strict. It keeps GOAT from deleting a folder that was removed and made again at
   a recorded path. On a mismatch, cleanup and removal do not act on the folder.

## Plan audit

An independent reviewer (Claude Opus 5.6, high) read the plan against the baseline and approved it with no P0 or P1. Its
two P2 and three P3 notes are in this text. They are the pinned browser version, the version-free guidance, the masked
field, the guide files, the Unix-only test and the full effect of a changed birth time below.

## Code review

An independent reviewer (Claude Opus 5.6, high) approved `de51a130e0` with 0 P0 and 0 P1. The follow-up commit takes its one
P2 and five P3 notes. They change this entry, two guide sentences and two test comments, and no test logic or host code.

## Verification Proofs

Observed on Linux with Chrome 157.0.8103.50, parent `7d4c0c8129`, on the fixed code (`de51a130e0` plus the review notes):

- `cargo test -p goat2-host-screen --no-fail-fast`: 1129 passed, 0 failed, 1 ignored.
- `cargo test -p goat2-host-skills --no-fail-fast`: 109 passed, 0 failed.
- `cargo test -p goat2-host-worktree-runtime --no-fail-fast`: 73 passed, 0 failed, 1 ignored.
- The function-wait test failed before the change on Chrome 157, and passes after it on 157 and on 159.0.8154.112.
- The new test of the error text failed before the text changed and passes after it.
- `cargo clippy -p goat2-host-screen -p goat2-host-skills -p goat2-host-worktree-runtime --tests -- -D warnings`,
  `cargo fmt --all -- --check`, `pnpm check:ratchets` and `node scripts/check-discipline.ts origin/goat2 HEAD`: exit 0.

Reported by this lane's macOS task on 2026-12-24 (macOS 27.0, parent `7d4c0c8129`, patch of `de51a130e0`):

- The cleanup test fails without the patch and passes with it, then passes five more times in a row.
- `cargo test -p goat2-host-worktree-runtime --no-fail-fast`: 73 passed, 0 failed, 1 ignored.

Also observed: `pixels_of_every_delivered_picture_click_drag_and_scroll_the_right_element` in `goat2-host-screen` went past
its 60-second cell limit on a busy Linux host in five of five runs on the baseline, once on Chrome 159. It passed in the full
run above. This change does not touch it.

NOT RUN: `goat2-host-screen` and `goat2-host-skills` on macOS, anything on Windows, the pinned headless shell and the desktop
app, the whole workspace, CI.

## Open Gaps

- On macOS, a tool that restores an old modification time onto a worktree's top folder (reported for `rsync -a` and
  `tar -xp`) moves its birth time, and GOAT stops recognising that worktree as its own. A project setup script could do
  this, because it runs after the folder is recorded. GOAT itself never does it. From reading the code (inferred, not
  reproduced end to end): cleanup skips the worktree, removal and handoff refuse it
  (`inventory_core.rs:507`, `remove_host.rs:276`, `worktree_handoff.rs:45`), and the next change to the records
  drops its record (`managed_record.rs:408`, `:426`). A registered project's worktree then counts as managed by its
  location again, so cleanup may take it later. Changing this check needs its own design, because it guards deletion.
