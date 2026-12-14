# Terminal protocol parity T3

## Goal and plan

Negotiate size control on the shared hc attach, preserve guarded resize order and expose leadership. Carry sanitized program snapshots and clears through the existing terminal status route. Keep per-watch state in the shared client and web atom. Retry only transient core failures within a bounded budget. Verify with fake-core streams, legacy and new contract round trips, client tests, the three affected Rust suites, workspace gates and independent diff review.

## Baseline and audit

- Base `deb3338fc8a7ea8a227ad40689290041c0c198ba`. The writer already shuts down pending calls and aborts the reader. Home-directory fallback and permission mapping already exist.
- `crates/goat2-host-ws/src/ws/remote_panel/stream/panel_stream.rs:535` limits terminal frame names. Extend status in place. A status without program state clears the snapshot.
- GOAT 1 `916b5ccc1b2` at `apps/server/src/terminal/Manager.ts:2736-2756` tracks viewer grids. GOAT 2 shares one core attach among its viewers, so leadership is relative to that attach.

## Decisions

- The generation-one handshake accepts an absent or empty legacy method inventory. A partial inventory yields an actionable error only when a missing method is used. This preserves adoption and unrelated operations. Unknown features remain optional. Automatic input is distinct from typing. Facts never enter PTY replay.
- Core size reports own geometry and leadership on negotiated attaches. Even an equal grid can mean takeover, or undo a preceding resize whose report is still in flight. Legacy attaches that confirm notifications retain queued-write deduplication. Writable legacy attaches that decline notifications always forward explicit resizes.
- Preserve the existing remote relay and lifecycle ordering. `terminal_resized.leads` is optional. `terminal_status.programState` carries the five activity states, optional blocked kind, title, message, progress and revision. Only safe integer revisions cross the wire. The core store still enforces its own revision order.
- Subscribe and recover under the program lock. Changes already covered by a recovered snapshot cannot roll it back. Client state belongs to an active subscription, and the web atom lasts for the watch. Release both on teardown.
- Retry transient connection failures and an unchanged ended attach six times, with 250 ms exponential backoff capped at 2.8 seconds plus 0–99 ms deterministic jitter. The delay budget is 9.35–9.944 seconds, excluding RPC time. Tests scale the delays by 100. Permission and ownership failures remain final.

## Active branch

`feat/terminal-protocol-parity-t3` implementation `4b3d54cec207a3b0d1f018bb7a4194fdab159120`. The coordinator approved the required test constructor updates in `crates/goat2-contracts/tests/terminal_status_resume.rs`. The diff against the merge base leaves `crates/goat2-host-core` unchanged. Longest edited authored file is 963 lines. Generated schema and barrel files already exceed 1000 lines and remain generator-owned.

## Verification proofs

- Observed red on the baseline implementation with new tests. Size negotiation was absent, OSC status timed out, and the old reconnect loop ended early. Optional fields failed round-trip and the client lacked the snapshot accessor. A separate red test reproduced equal-grid loss when a legacy attach explicitly declined notifications. The expanded writer failure test already passed.
- Observed in a disposable core using the Linux binary verified against `scripts/release/release-types.ts:54` at the base. Version 0.1.22 advertised automatic input and no size control. Its writable attach returned false for resize notifications. A direct framed probe confirmed grids of 120×40 and 80×24 through terminal.get. The probe stopped its core.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed all six generation checks. `pnpm -r typecheck` passed. `pnpm --filter @goat2/client test` passed 2452 tests. `pnpm --filter @goat2/web exec vitest run --project unit src/state/terminal.test.ts src/host/client.test.ts` passed 52 tests.
- Ran the normally ignored `terminal::tests::real_hc_keeps_history_across_a_host_restart_and_never_touches_foreign_terminals` against that pinned binary. One passed, including restart, history, ownership and cleanup. Size-control frame 7 is covered by the fake core because the pinned release lacks it.
- `cargo fmt --all --check` passed. `cargo clippy -p goat2-host-terminal -p goat2-host-ports -p goat2-contracts --all-targets -- -D warnings` passed. `python3 scripts/check-layers.py --manifests` found zero violations across 65 crates. The worktree contained zero dSYM bundles.
- The first ratchet run flagged new lock unwraps in test support. Reused a poison-recovering lock helper and unified fake frame emission. `pnpm check:ratchets` passed on rerun (1941/1943 production unwraps). `node scripts/check-discipline.ts origin/goat2 HEAD` reported zero findings on the implementation.
- First suite run on the completed implementation at `4b3d54cec2` passed 1318 tests, zero failed, three ignored. The independent Opus review found one P1 in the handshake. A partial method inventory could prevent adoption. A new duplex test reproduced that refusal, then passed with per-call validation.
- Round one follow-up also requires explicit attach confirmation to depend on size reports alone. A report itself remains authoritative. Repeated running statuses update web protocol state without republishing the buffer or clearing write errors. Shared-attach semantics are documented on the client.
- With the fix, ran all three ignored `real_hc_` tests serially on the terminal test binary with checksum-verified Linux hc 0.1.21 and 0.1.22. History, adoption after active terminals finish, and recovery after binary replacement all passed.

## Final review and verification

- On `9137f0871fa28973f88032a6f29eef3302b43960`, the second read-only C-Gate review by `anthropic/claude-opus-5-5` at high effort confirmed the P1 resolved. PASS with no open P0 or P1. No merge authorized.
- Rechecked formatting, strict Clippy for all targets in the three crates, layer manifests, discipline, dSYM count, 2452 shared-client tests and 52 focused web tests after the follow-up. All passed. The checks and tests use the same commands above, with four workers on the final shared-client run.
- `cargo test -p goat2-host-terminal -p goat2-host-ports -p goat2-contracts` passed 1319 tests, zero failed and three ignored. All three ignored cases passed separately as described above. `pnpm -r typecheck` passed again across the workspace.
- `pnpm check:ratchets` passed again after round two. The requested suites brought the worktree target slightly above its 15 GB budget. Free space remained above 340 GB. Managed cleanup owns the target.

## Open gaps

- NOT RUN: real size-control frame 7 on a newer daemon. The shipped Linux 0.1.22 protocol does not advertise it.
- NOT RUN: paired mobile, packaged desktop and multi-machine visual checks. T3 provides the shared subscription state. T2 and T4 own presentation. The legacy mobile event adapter still discards this metadata when translating to its older event model.
- NOT RUN: local full host/workspace Rust gates outside the three requested crates. The PR opts into changed-crate Rust tests, full workspace Clippy and web CI.
