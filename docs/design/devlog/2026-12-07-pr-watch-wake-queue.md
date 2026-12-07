# PR watch updates wait for the turn

## Goal

While an agent's turn runs, pull request watch updates ("Update on pull request #N ..., which GOAT is
watching for you", "Pull request #N was merged, so GOAT stopped watching it") never become queued
follow-up rows. They wait, a newer state of a PR replaces its older waiting update, and the thread
gets all of them as one input when the turn ends. An idle thread is woken as before.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `761d65db38`, rebased onto `a9fe832364` (2026-12-07).

- Inferred from code: `crates/goat2-host-core/src/core/pr_watch.rs` (`deliver` at `761d65db38`) sent
  every pending wake as `NewInput { from: System, mode: Followup }` through `Msg::Wake`. While a run
  is active, `admits_start` (`core/actor.rs`) does not start it, so the input is queued.
  `queue_policy::take_batch` runs a queued system input alone (`oldest_batch`), so N PR events made N
  queue rows and N later turns. The web queue banner
  (`apps/web/src/v1/seam/goat2/composer/ComposerQueuedMessages.tsx`) renders a system row like a
  person's message (grip, edit, steer, remove).
- Inferred from code: remote reports (`mcp/remote_dispatch.rs` `handle_deliver_origin_report`) are
  `from: Child`, `mode: None`. `is_agent_or_mcp_input` makes them steer into the running turn when the
  engine steers, else queue as child rows that `take_batch` runs together, and the web renders child
  rows compact. That is why they never piled up.
- Inferred from code: the phone feed hides pending `queued_turn` messages
  (`apps/mobile/src/lib/threadActivity.ts`), and the phone queue shows only its own outbox, so the phone
  shows no host queue rows.
- Observed: the three new host tests fail on the baseline with the update accepted during the turn.
- Observed: `origin/goat2` did not compile `goat2-host-core`: a `preparation_failure_summary` call in
  `mcp/remote_dispatch.rs` had 2 of 3 arguments. #4320 fixed it; the branch, rebased past it, no longer
  carries its own copy.

## Decisions

- The actor refuses a `pr-watch:` wake while a run is active and the queue is not held
  (`pr_watch::HELD`), and remembers it. Once idle it calls `pr_watch::flush_soon`.
- `pr_watch::apply` only computes and stores the pending update. A waiting progress update is
  rebuilt from the last delivered cursor with its counters restored (`Base`), so the 10
  comment-only rule counts delivered updates. It is rebuilt only from a complete read or a
  merge/close.
- `pr_watch/batch.rs` sends a thread's pending updates as one input. Its id (the update's own id if
  alone, else `pr-watch:{progress|terminal}:batch_*`) and the number of updates it carries are
  written before sending. A sweep first records any id already in the log (exactly once across a
  restart). Only the held refusal clears the id.
- Admission (`pending_wake`) takes a block only while all its updates still wait. A held (paused)
  queue refuses blocks (`SPLIT`), and the updates then queue one by one under their own ids as
  before, so unwatch cancels exactly one.
- Web: a queued host-made system input (no agent sender) renders as a compact notice row with Remove
  (and Send now at the head of a stopped queue).
- The host has no typing signal, so the owner's typing exception needs no code.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_pr_watch_wake_queue` | fix lane (launched from the coordinator) | host pr_watch + actor + web queue row | `f6a73ebabd` + this devlog, on `a9fe832364` (2026-12-07) |

## Verification Proofs

- `cargo test -p goat2-host-core --lib pr_watch_hold_tests` on `761d65db38` plus the compile fix: 3
  failed (updates accepted during the turn).
- `cargo test -p goat2-host-core --lib -- pr_watch pull_request_watch pull_request_unwatch
  pull_request_stop` on `b800344c7e`: 24 passed, 1 ignored (live GitHub).
- The same set 30 times with `RUST_TEST_THREADS=4` and busy loops on half the cores: 0/30 failures
  on `02ab7cae71` and again on `b800344c7e`.
- `cargo test -p goat2-host-core --lib` (`RUST_TEST_THREADS=4`) on `b800344c7e`: 1277 passed, 3
  ignored.
- `cargo test -p goat2-host --test pr_card_state`: 5 passed.
- `pnpm exec vitest run src/threads/QueuedMessages.test.tsx` (apps/web): 6 passed.
  `pnpm typecheck` (apps/web): exit 0. `pnpm check:ratchets`: exit 0.
- Local review: Codex gpt-6.1-terra xhigh, 2 rounds. Round 1: 3 P1, fixed in `02ab7cae71`. Round 2:
  1 P1 (paused queue block vs unwatch), fixed in `b800344c7e`.

NOT RUN: `cargo clippy`, cross-platform full CI, Playwright/browser screenshot of the compact row
(covered by the jsdom component test), phone (no phone change).

## Open Gaps

- A block can still queue briefly on an idle thread whose start is deferred (collect window, disk
  retry, permit pressure). Unwatching one of its PRs then leaves that PR's text in it: no update is
  lost, one stale entry may show. Next step only if seen.
- Updates wait for the whole turn, even on engines that steer. This follows the owner's choice. A
  very long turn delays them.
