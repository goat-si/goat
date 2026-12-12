# dev_import host_status flake

## Goal

`goat2-host --test dev_import` passes on every run: the dismiss and import tests read the
`host_status` the command caused, whatever else the status feed sends around it.

## Baseline & Audit Evidence

Baseline: `origin/goat2` 41e5670357fad55acd4e924e289dfd165220ade7 (2026-12-12).

- Reported (coordinator, `ci:full` run 48982395043, `Rust tests (host-it-1-of-3)`):
  `dismiss_persists_once_only_prompt_while_settings_import_remains_available` failed at
  `crates/goat2-host/tests/dev_import.rs:754` with `devImport` `{"available":true,"offerPrompt":true}` where
  `offerPrompt: false` was expected.
- Inferred from code at 41e5670: production is right. `Host::dismiss_dev_import_offer` and the import task persist,
  then call `notify_host_status` (`crates/goat2-host-core/src/core/host_maintenance.rs:57` and `:75`). The
  `host_status` feed (`crates/goat2-host-ws/src/ws/feeds_status.rs:258`) sends a frame whenever any part of the status
  changes (pressure, disk, admission, provider routes, settings, LAN, dev import), so frames computed before the command
  committed can reach the client, and a subscription frame can arrive after the command's `command_result`.
- Inferred: the test helper `wait_for_reply_and_status` kept the last `host_status` seen before `command_result` arrived,
  so "stale status, reply, fresh status" returned the stale one.
- Observed (diagnostic print, since removed): after the host's first pressure reading, the dismiss test receives a
  `host_status` with `offerPrompt: true` before the post-dismiss one.

## Decisions

- Test-only fix: `wait_for_reply_and_status_where` waits for `command_result` and a `host_status` that satisfies the
  caller's predicate (`offerPrompt == false`), in either order, within one 10 s deadline that names the unsettled
  frames when it expires. Both callers (import and dismiss) use it; the existing `devImport` assertions stay.
- Both tests feed the host's first pressure reading (`queue_status_tick`) right before the command, so a pre-command
  `host_status` is on the wire every run.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_dev_import_status_flake` | ci-unblock thread | dev_import helper | PR head (2026-12-12), base 41e5670 |

## Verification Proofs

- Red: the CI failure above. Local runs did not reproduce the reply-before-status order: the old helper with the queued
  tick passed 40 of 40 runs under CPU load (16 busy loops, `RUST_TEST_THREADS=4`).
- `cargo test --locked -p goat2-host --test dev_import` -> 13 passed.
- Under CPU load (16 niced busy loops, `RUST_TEST_THREADS=4`, one copy at a time): the two tests that use the helper 50
  of 50 runs passed; the whole `dev_import` binary 20 of 20 runs passed (13 tests each).
- Fails closed: with a predicate that never holds, the dismiss test fails after 10 s with "no command_result and settled
  host_status within 10 s", the reply and the unsettled `devImport` values (the first is the queued pre-command frame).
- `cargo clippy --locked -p goat2-host --tests -- -D warnings`, `cargo fmt --all --check` and
  `pnpm check:ratchets` -> exit 0.

## Open Gaps

None known.
