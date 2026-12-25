# 2026-12-24 Rust ratchet headroom: files over 1,000 lines and production unwrap/expect

Lane DEBT-RATCHET-HEADROOM, class C3 (several crates, no behavior change). Planned and audited on `15405f31be2`, built and
reviewed on `82df2afbc6`, then rebased without a conflict on `a0ded6bad1`.

## Why

`rust-file-lines-over-1000` stood at 118 of 118 and `rust-production-unwrap-expect` at 1609 of 1610, so any open
pull request that added one file or two calls failed `pnpm check:ratchets`. This lane lowers the counts and leaves
`scripts/ratchets.json` unchanged, so the open pull requests get the room.

Targets: at most 106 files and at most 1579 calls.

## How files were chosen

A file qualified when it was outside the lane's do-not-touch list, no open pull request changed it, and no remote
branch with a commit in the last three days changed it against its merge base with `goat2`. `crates/goat2-pen-relay`
was removed from the candidates when another lane took it (#7114), and `usage_ledger/` and `providers/server.rs` in
`crates/goat2-host-engines` because two other lanes work there. Pull request #7291 changes only `byos_tests.rs` in
`crates/goat2-host-media-gen`.

## Plan

### Tests moved to `<module>/tests.rs` (text unchanged apart from one indentation level)

| File | Lines before |
|---|---|
| `crates/goat2-host-engines/src/providers/settings.rs` | 1222 |
| `crates/goat2-host-ports/src/core/command_receipts.rs` | 1076 |
| `crates/goat2-host-ports/src/core/sched.rs` | 1299 |
| `crates/goat2-host-ws/src/account_pending_http.rs` | 1300 |
| `crates/goat2-acp-mcp-bridge/src/lib.rs` | 1080 |
| `crates/goat2-parity/src/fake_codex.rs` | 1126 |
| `crates/goat2-parity/src/mesh30/real_gate.rs` (only `evaluation_tests`, to `real_gate/evaluation_tests.rs`) | 1203 |

### Cohesive production code moved to a child module

| File | Lines before | New module | What moves |
|---|---|---|---|
| `goat2-host-gateway/src/gateway/webhooks.rs` | 1239 | `webhooks/endpoint.rs` | `WebhookEndpointSpec`, `WebhookEndpoint`, `validate_endpoint` |
| `goat2-host-media-gen/src/validate.rs` | 1247 | `validate/video.rs` | `ValidatedVideoRequest`, `resolve_video_profile`, the three `validate_generate_video*` functions, `resolution_rank` |
| `goat2-mobile-transport/src/svc/http_pool.rs` | 1052 | `http_pool/dial.rs` | `PoolIo`, `PoolTarget`, `DialFence`, `PoolDialer` |
| `goat2-host-control-runtime/src/control/machine.rs` | 1235 | `machine/placement.rs`, `machine/visibility.rs` | `select_placement_target`, `remote_placement_candidate`, `placement`; and `set_machine_hidden`, `hide_call`, `hide`, `unhide` |
| `goat2-client-cache/src/shell_store/mod.rs` | 1201 | `shell_store/count_deltas.rs` | `MachineDelta`, `LauncherDelta`, `launcher_counter_flags`, the three `apply_*_deltas` functions (the schema and the migrations stay) |
| `goat2-parity/src/mesh30/server.rs` | 1102 | `server/control_http.rs` | the control and metrics HTTP routes |
| `goat2-parity/src/mesh30/gate.rs` | 1156 | `gate/cpu_gates.rs` | the hidden-window CPU gate |

Every public name is re-exported from its old path with the same visibility (`validate_endpoint` stays
`pub(crate)`). An item the parent still calls becomes `pub(super)`, and nothing becomes more visible than its parent
module. That is 14 files, so 104 remain.

### Production `expect` calls

- `FakeEngine` (`goat2-host-engines/src/engine/fake/{control,session,factory}.rs`) repeats
  `self.shared.lock().expect("fake")` 147 times, and `fake/mod.rs` twice more. One `#[track_caller]` accessor in
  `fake/mod.rs` holds the single `expect`. The panic message and the guard's lifetime stay the same, and a panic still
  reports the calling line (for a chain over several lines, the line of the accessor call).
- `Scheduler` and `RunSlot` in `goat2-host-ports/src/core/sched.rs` repeat `expect("sched")` and `expect("slot")`
  22 times. They get one accessor each, in the same form. The 23rd counted call, `expect("start semaphore never closes")`,
  is no lock and stays.

No call is replaced by a poison-ignoring lock, a default value or a swallowed error: a poisoned lock still panics where
it did. Expected count: 1609 - 149 - 22 + 3 = 1441. The fake engine's poison-tolerant locks (`if let Ok(..)`,
`into_inner`) are not touched.

## Verification

1. `cargo test -- --list` for every touched crate before and after: the sorted test names must be identical.
2. A moved-text check: every moved block, taken from the base commit and formatted by the same rustfmt, must equal the
   block in its new file. The only allowed differences are the listed visibility words and the
   `super::cpu::WindowReport` paths of the CPU gate.
3. `cargo test -j 2` and `cargo clippy -j 2 --all-targets -- -D warnings` for every touched crate, `cargo fmt --check`,
   and `cargo check --workspace --all-targets` for the users of the re-exported names in other crates.
4. `pnpm check:ratchets` before and after, with `scripts/ratchets.json` unchanged.
5. An independent plan audit and an independent code review.

## Plan audit (2026-12-24, independent Opus 5.6 high, PASS)

No P0 or P1. Four P2 findings, all taken into the plan above:

- `account_pending_http.rs` is loaded through `#[path]` (`crates/goat2-host-ws/src/account_http.rs:32` at the base), so its
  test module needs `#[path = "account_pending_http/tests.rs"]`.
- Removing an indentation level makes rustfmt rewrap lines, so the moved-text check formats both sides.
- A dropped re-export shows only in crates that use it, so the whole workspace is checked.
- The expected call count was off by one.

## Code review (2026-12-24, independent Opus 5.6 high, PASS)

No P0 or P1. One P3 fixed: the `PoolDialer` comment pointed to "the module docs", which stayed in the parent module. One P3
left as it is: the new modules use `use super::*` like their existing siblings, so some imports of a parent serve only a
child. One P3 answered by the results below.

## Results (observed 2026-12-24)

| Ratchet | Limit | `82df2afbc6` before | after | `a0ded6bad1` before | after |
|---|---|---|---|---|---|
| `rust-file-lines-over-1000` | 118 | 118 | 104 | 118 | 104 |
| `rust-production-unwrap-expect` | 1610 | 1609 | 1441 | 1610 | 1442 |

The "before" counts come from the two Rust measurements of `scripts/lib/ratchet-source.ts` alone, both "after" counts from
`pnpm check:ratchets` (exit 0).

On `82df2afbc6`:

- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0, no warnings.
- `cargo test` for the ten touched crates together: 2691 passed, 13 failed, 2 ignored.
  - One failure, `committed_rust_vectors_are_what_the_core_emits`, comes from building the crates together: that turns on
    `preserve_order` in `serde_json`, and the generated JSON gets another key order.
    `cargo test -p goat2-mobile-transport` alone passes, that test included.
  - The other 12, in `goat2-parity` (`goat2_runner`, `provider_matrix`), stop at once because no `goat2-host` binary is
    built next to the runner.
- Test names: none of the 2591 tests listed before the change in the eight crates measured then is missing after it. For
  `goat2-client-cache` and `goat2-host-control-runtime` there is no list from before. No test moved there, and the
  moved-text check accounts for every item.
- Moved text: the seven test modules are token for token the same, comments and literals included. The production splits
  differ only in `pub(super)`, module declarations, imports and the `WindowReport` paths. The same holds on
  `a0ded6bad1`, apart from the comment fixed in review.

NOT RUN: the 12 `goat2-parity` tests that need a `goat2-host` binary.
NOT RUN: Clippy and tests on `a0ded6bad1`.
NOT RUN: macOS and Windows builds.
