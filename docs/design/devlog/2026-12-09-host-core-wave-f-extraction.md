# host-core Wave F: pure pr_watch, decommission and scheduled-task runner code out of goat2-host-core

## Goal
Move the host-free logic of `core/pr_watch.rs`, `control/decommission.rs` and `scheduled_tasks/runner.rs` into
lower crates with zero behavior change, split the host glue left in those domains below 1,000 lines, and lower
`host-core-src-lines` and `rust-file-lines-over-1000` to the measured values. Target: a cut of 3,000 or more
lines. Out of scope (other waves): `worktree/`, `appearance/`, `projects/`, `channels/`, `bot/`,
`external_mailbox.rs`, `remote_mcp_tunnel.rs`, `mcp/docs.rs`, `mcp/control_extended.rs`, `instructions.rs`,
`push/`, `presence.rs`, `apps/`.

## Baseline & Audit Evidence
Baseline `origin/goat2` `fa78adffd9` (2026-12-09): `host-core-src-lines` 165,331, `rust-file-lines-over-1000` 227,
`host-core-internal-deps` 35. `core/pr_watch.rs` 2,846 lines, `control/decommission.rs` 1,914 lines,
`scheduled_tasks/runner.rs` 2,549 lines. `#[test]` / `#[tokio::test]` attributes: 12,621 in `crates/`.

## Decisions
- pr_watch goes to `goat2-host-forge` (layer 3) as `pr_watch::{model, cursor, changes, plan, delivery, update}`: the
  persisted watch model, the cursor, change detection under the watch policy, the read plan, the delivery text and
  record, and the pure core of `apply` (`next_update`). The settings policy and the thread card's `updated_at` are
  passed as closures, so they are read at the same points as before. Forge gains `goat2-host-kit` (layer 1) and
  `regex`.
- Decommission's records store, stage outcome, hand-off receipt, options summary, power-off hook checks and target
  request go to `goat2-host-ports::control::decommission` (`poweroff_command` takes the data folder instead of
  `Host`).
- The scheduled task runner's create/update validation (`edit`), guards and backoff (`guards`), log reads and the
  scheduled-origin ancestry walk (`run_log`), the quiet-ending markers and failure backoff (`quiet_endings`) and the
  whole webhook template module (with its tests) go to `goat2-host-ports::scheduled_tasks`. The ports module is named
  `quiet_endings` so it does not shadow host-core's `quiet` module through the glob re-export.
- host-core keeps re-exports, so every existing path resolves. Items that were private became `pub` in the lower
  crate. Host glue left behind is split into `core/pr_watch/{register,tests,write_faults}.rs`,
  `control/decommission/{stages,machine_side}.rs` and `scheduled_tasks/runner/{dispatch,watch,webhook}.rs`.
- Moving more would mean rewriting host glue (the dispatch and webhook paths, the preview, the gate's
  `standing_in`, which reads host-core's `control::gate`), so this wave stops at 2,575 lines.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_host-core-wave-f` | host-core Wave F | this entry | see the PR (2026-12-09) |

## Verification Proofs
On the branch tip, Linux:

- `pnpm check:ratchets`: host-core-src-lines 162,756 (was 165,331: -2,575), rust-file-lines-over-1000 224 (was 227),
  host-core-internal-deps 35, crate-layer-violations 0; `scripts/ratchets.json` locks those two ceilings.
- Test attributes, counted with `rg -c '^\s*#\[(tokio::)?test' crates` on both trees: 12,621 before and after
  (webhook_template's 4 tests moved with it to goat2-host-ports).
- `cargo check --workspace --all-targets` and `cargo check -p goat2-host --all-targets`: exit 0, no warnings.
- `cargo clippy -p goat2-host-core -p goat2-host-forge -p goat2-host-ports --all-targets -- -D warnings`: exit 0.
- `cargo fmt --all --check`: exit 0.
- `cargo test -p goat2-host-forge -p goat2-host-ports`: 482 and 151 + 1 passed, 0 failed.
  `cargo test -p goat2-host-core --lib -- pr_watch scheduled_tasks decommission control:: extra_dispatch quiet webhook`:
  187 passed, 0 failed, 1 ignored (pre-existing), 1,443 lib tests in all (1,447 before: the 4 moved webhook tests).
- `cargo test -p goat2-host --test pen_links_two_hosts --test mcp_schedule --test pr_card_state`: 49, 12 and 7 passed,
  0 failed (pen_links_two_hosts includes the fleet decommission flow).
- A-Gate review (codex xai/grok-4.7, xhigh): PASS, no P0/P1.
- `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py`: 0 violations.
  `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2`: 0 findings.

NOT RUN: macOS and Windows builds of the moved code (the fast CI gate is Linux; the full suite runs per batch).
NOT RUN: the full `goat2-host-core` and `goat2-host` test suites (the targeted filters and test binaries above only).

## Open Gaps
- The 3,000-line target is not met (2,575). The remaining host-core code in these domains needs `Host`.
