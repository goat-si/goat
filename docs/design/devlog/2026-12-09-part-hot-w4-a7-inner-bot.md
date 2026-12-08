# PART HOT W4 lane A7: `Inner.bot` sub-struct

## Goal
Lane A7 of [PART_HOT_W4.md](../../lanes/PART_HOT_W4.md) §2 and §8: move the 6 Bot fields of `pub struct Inner`
(`crates/goat2-host-core/src/core/mod.rs`) into one `BotState` owned by `core/host_bot.rs`, with its three locks private
to that module. No behaviour change, no lock-order change, fence cluster (§1.3) stays flat.

## Baseline
- Base `origin/goat2` `44d4c99df2` (A6 #4668 landed). `PART_HOT_W4_measure.py inner`: 83 fields, 40 Mutex/RwLock, 0 `pub`.

## Decisions
- Fields moved (the script's Bot tag): `bots bot inbox_feed bot_reconcile_lock slack scheduled_tasks`. Locks: `bots`,
  `bot_reconcile_lock` (now `reconcile_lock`), `slack`.
- The old `Inner.bot` (`crate::bot::BotState`: waits, guards, routes, attention, alerts, work ledger, Pool brain) is the
  private field `state`, reached as `inner.bot.state()`; the handle keeps the name `bot`. Both types are named
  `BotState`; `core/host_bot.rs` always spells the inner one `crate::bot::BotState`.
- `lock_bots()` and `lock_slack()` return the `LockResult<MutexGuard>` that `.lock()` returned, so each caller keeps its
  own `.expect(..)` / `.unwrap()` / `.unwrap_or_else(into_inner)` and its guard scope unchanged.
  `reconcile_pass().await` returns the tokio guard `bot/models.rs` held as `_pass`.
- `inbox_feed()`, `scheduled_tasks()` are reference accessors; all accessors are `pub(crate)` because `bot/`, `channels/`,
  `mcp/`, `scheduled_tasks/` and `ws/` use them.
- `host_bot::BotState::new(bot_model_policy, scheduled_tasks)` runs the old initialisers; `scheduled_tasks` is the
  service `Host::open` opened before the `Inner` literal and is not used after it.
- Drop order: `bot` sits where `bots` was. None of the moved container types (`InboxFeed`, `ScheduledTaskService`,
  `SlackRuntime`, `crate::bot::BotState`) has a `Drop`; `slack` and `scheduled_tasks` now drop a few fields earlier.
- `docs/lanes/PART_HOT_W4_measure.py`: unchanged; `bot` is already in the Bot tag. `scripts/ratchets.json` untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4_a7_inner_bot` | PART_HOT W4 lane A7 | Inner.bot sub-struct | see PR |

## Verification Proofs
Observed on the code commit `a3f2b7dae0` (the follow-up commit changes one doc comment):
- `PART_HOT_W4_measure.py inner`: 78 fields (83 - 6 + 1), 37 Mutex/RwLock (40 - 3), 0 `pub`.
- `PART_HOT_W4_measure.py locks`: 22 pairs, 15 cross-domain, the same pair set as base (sorted, examples stripped:
  `diff` empty). Functions taking an Inner lock 112 -> 100: the Bot lock sites no longer count as `Inner` locks.
- `cargo fmt --check` exit 0; `cargo clippy -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings` exit 0.
- `cargo test -p goat2-host-core --lib --locked`: 1445 passed, 0 failed, 3 ignored. `cargo test -p goat2-host --lib --locked`:
  109 passed, 0 failed.
- Review: Grok 4.7 (read-only, one round) APPROVE; one P3 (a doc comment in `bot/registry.rs`) fixed.
- NOT RUN: `cargo test --workspace`, macOS/Windows builds (platform-neutral moves).
