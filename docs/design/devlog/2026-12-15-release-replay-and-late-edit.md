# Isolating replay sessions and late worktree edits

Release run 49497482905 on `09aa59ea84ab` reported extra provider sessions
and one early worktree refusal. This lane reproduced the replay regression
on clean macOS `1a2c5cf6f59f`. The fixes in `360b635ca6a3` change only
the parity runner and a worktree test. The Board lane owns PR cards and search.

## Why a single replay opened several sessions

With a freshly built host, the fx simple turn failed on a second session.
Two unfiltered matrix runs failed 11/28 and 10/28 cells. In controlled
simple turns, Cursor, Grok, fx and Antigravity claimed 2, 2, 2 and 3 sessions
respectively. With Memory disabled, each claimed one. CLI status probes
exit before a claim (`crates/goat2-parity/src/bin/fake_acp.rs:123-142`).

At the baseline, a completed eligible human turn submits a digest
(`crates/goat2-host-core/src/core/actor/finish.rs:538-590`).
The extractor requests live inventory before routing
(`crates/goat2-host-memory/src/memory/extract/llm.rs:391-408`).
The cold refresh in `crates/goat2-host-core/src/core/host_services.rs:500-526`
from `e3f1ed6b16` also changes the available background models. That path
reuses fresh inventory and rate-limits refreshes to one per minute. Each
new replay host starts cold.

- Scratch ACP diagnostics classified the fx text request as episodic
  extraction. With prompt suggestions off and Memory on, fx still opened it.
- Cursor, Grok and Antigravity received suggestion requests through
  `crates/goat2-host-core/src/prompt_suggestions.rs:104-147`.
  Switching off suggestions removed those requests. Antigravity still
  opened its disposable catalog check
  (`crates/goat2-engine-acp/src/probe_antigravity.rs:597-607`).
- A retained failing run also showed the unnamed thread was the main bot.
  Automatic Pool enrollment can create it after startup
  (`crates/goat2-host-bot/src/bot/pool_auto.rs:89-99`).

The replay host now starts standalone with Memory off in its fresh settings.
The runner keeps those settings through restarts. Session counts, stray
thread checks, recordings and live Hub defaults remain intact. GOAT 1's
`apps/server/src/orchestration-v2/testkit/ProviderReplayHarness.ts:390-406`
at `bd37d35b333` also isolates test settings. The Rust wiring is new.

## The late edit must happen after verification

The original test passed ten consecutive macOS repeats and the full library.
In a disposable reproduction, holding Git's index lock during the third
real-index `write-tree` made Git exit 128 and produced the exact dirty-case
refusal before the edit. This proves a failure mechanism. The CI log alone
cannot identify which process held the lock or rule out another Git failure.

A new checkout can still install a deferred refresh under the repository
admin lock (`crates/goat2-host-worktree/src/worktree/index_refresh.rs:97-151`).
The test takes that same lock through verification, writes the late edit and
releases the lock before removal needs it. It verifies the original snapshot
bytes as well as the recovered edit for both clean and dirty checkouts.
Production keeps both verification passes and the post-move rehash.
The latter protects the window after the GOAT 1 check in
`apps/server/src/worktreeSnapshots/captureSnapshot.ts:172-205` at `bd37d35b333`.

## Local verification of the Rust changes

- `cargo build -p goat2-host --bins` and
  `cargo test -p goat2-parity --test goat2_runner --test provider_matrix`
  passed 11 runner tests and both matrix tests, including all 28 cells.
  `cargo test -p goat2-parity --lib` passed 105 tests.
- `cargo test -p goat2-host-worktree --lib` passed 297 tests.
  The focused late-edit test passed with `--nocapture` and ten further runs.
- `cargo clippy -p goat2-parity -p goat2-host-worktree --all-targets --locked -- -D warnings`,
  `cargo fmt --all --check`, `pnpm check:ratchets`, `node scripts/check-discipline.ts 1a2c5cf6f5 HEAD`
  and `git diff --check 1a2c5cf6f5 HEAD` passed. Host core measured 91,165 lines.
- `cargo test -p goat2-host-core --lib cold_hub` passed all four cold
  discovery cases, including Codex, Antigravity and Claude.
- `cargo test -p goat2-host-memory` passed 348 of 350 tests. Both
  `live_watcher_` tests timed out on macOS, including in isolation.
  The same FSEvents limitation was reported in
  [the earlier Memory checks](2026-12-13-memory-dreaming-fixes.md).
  `cargo test -p goat2-host-memory --features notify/macos_kqueue --locked`
  passed all 350 with the alternate watcher backend. The production
  backend and both tests are unchanged.
- NOT RUN: Release CI on this branch. The release coordinator owns that run.
