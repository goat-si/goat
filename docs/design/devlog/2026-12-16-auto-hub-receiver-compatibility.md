# Auto Hub receiver compatibility

## Plan and audit

Base `de5ec10b87c`. Compare the sender with `goat2-v0.1.0-nightly.20261215.1`.
The release's strict archive manifest rejects the optional board journals introduced in
`513c82f480f`. A successful probe alone cannot certify that a receiver understands an export.

- Exercise the two-desktop Raft fixture with a learner that rejects board archives. Prove
  admission after an interrupted seal, then verify that upgrading restores a real receipt.
- Use the authenticated peer handshake and the actual export to choose eligible replicas.
  Preserve the old wire format, pinned moves, lease checks and committed revision changes.
  Only the existing sole voter exception may accept an empty receiver set.
- Trace the 50 MiB file limit through input admission, the 32 MiB blob reader, and reply
  handling. Test a bounded admission change if a large input can poison later exports.
- Check affected crates with tests and Clippy, then formatting and diff checks.
  Independent review and integration across OSes belong to the parent before landing.

## Baseline evidence

The tag resolves to `4419c0aa507`. Observed with `git show` and `git merge-base --is-ancestor` that
`513c82f480f` is absent. The receiver calls `verify_replica` before acknowledging
(`crates/goat2-host-bot/src/bot/auto_hub/transfer/replication.rs:440-443`). Its archive
decoder rejects unknown fields (`crates/goat2-host-bot/src/bot/auto_hub/archive.rs:33-41,376,393`).

At `de5ec10b87c`, paths below are relative to `crates/goat2-host-bot/src/bot/auto_hub/` unless qualified.

- `archive.rs:224-276` includes journals selected by `archive/boards.rs:78-123`.
  `transfer/replication.rs:309-344,429-455` saves and reuses the sealed export.
  After a failed acknowledgment, `transfer/replication.rs:743-769` selects the same learner
  because `transfer/wire.rs:130-139` answers a probe regardless of the archive version.
  The next admission in `transfer.rs:253-260` refuses the sealed revision because
  `transfer/replication.rs:112-118` requires at least three members for the local write exception.
- `crates/goat2-contracts/src/limits.rs:282` allows 50 MiB files. `archive.rs:29,114,132`
  limits both export and import to 32 MiB per blob. `archive/history.rs:170-173,202-240`
  reopens every accepted attachment. `crates/goat2-host-core/src/core/actor/bot_write.rs:175-187`
  forwards the failed seal to `crates/goat2-host-core/src/core/commands/create.rs:100-111`.
  The failed input has already been persisted.

Observed with the three new tests and unchanged production behavior on the base,
`cargo test -q -p goat2-host-bot auto_hub_ -- --test-threads=2` exited 101 (6 passed, 3 failed).
The in-process peer fixture models the old strict reader. It reproduced
`Hub copy awaiting acknowledgment` after `malformed Hub manifest`. With a second,
compatible learner the revision advanced from 2 to 3 on an idle tick. The 33 MiB
upload and the next text-only message both returned `unknown_outcome` with
`invalid or missing Hub blob`.

## Decisions

Carry board support from the same scoped Fleet Hub hello through the local call stack.
Filter old peers only for boards, check the offer again before any blocks, and derive the
requirement from the sealed body on resume. Keep receiver changes under the existing
Dirty compare-and-set. The sole voter can stay unprotected. A pinned move to an old
peer must fail, and a verified copy on another peer must survive idle ticks.

Reject oversized files before recording an input on a Hub-managed bot, using a passing
refusal so the upload can be released. Shared v1 limits keep old receivers compatible.
This prevents new oversized inputs. It does not migrate existing history, change the
aggregate archive budget, or remove data from an export.

## Verification

Local implementation `325d2aee9bb` on `goat/d42457c3`. The authenticated hello is read at
`crates/goat2-host-core/src/mcp/remote_dispatch/fleet_hub.rs:408-413,449`.
Receiver selection, body checks and retries are in
`crates/goat2-host-bot/src/bot/auto_hub/transfer/replication.rs:99-133,335-357,402-417,800-809`.
The admission guard is in `crates/goat2-host-core/src/core/actor/accept.rs:539-552`.
Regression tests start at `crates/goat2-host-bot/src/bot/pool_tests.rs:1348,1361,1371`.

- `cargo test -q -p goat2-host-bot auto_hub_ -- --test-threads=3` passed 9/9.
- `cargo test -q -p goat2-host-bot -- --test-threads=4` passed 296/296, including a rerun
  after scoping the bytes-only archive helper to tests.
- `cargo test -q -p goat2-host-core -- --test-threads=4` passed 623 with zero failures and one ignored.
- `node scripts/check-discipline.ts de5ec10b87c HEAD` reported zero findings and
  `git diff --check de5ec10b87c HEAD` passed on the implementation commit.
- `cargo clippy -q -p goat2-host-bot -p goat2-host-core --all-targets -- -D warnings`
  and `cargo fmt --check` exited 0. Disk preflight passed before each Cargo command.

NOT RUN: the ignored real herdr-core smoke test at
`crates/goat2-host-core/src/terminal/tui_tests.rs:1196` requires a separate binary.

NOT RUN: packaged cross-version or cross-OS end-to-end tests. The replication tests use
local OpenRaft nodes and the in-process Hub dispatcher, with the legacy rejection modeled.
The scoped handshake test uses an in-process WebSocket.

NOT RUN: independent review, remote CI and release actions. Local implementation only.
