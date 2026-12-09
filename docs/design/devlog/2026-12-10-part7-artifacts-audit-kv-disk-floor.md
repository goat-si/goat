# Part 7 Artifacts: store audit and KV free-space floor

## Goal
Confirm what of the Part 7 artifact store hardening already landed on `goat2`, and close only the
gaps that remain: pending-write intents and crash reconciliation, logical quota and the 512 MiB
free-space floor, the `clientRequestId` ledger with `expectedVersion`, the 25-pin cap and
`artifact.read` untrusted framing with pagination.

## Baseline & Audit Evidence
Baseline `origin/goat2` `d0935821205` (2026-12-10). Inferred from reading code, confirmed by the
existing tests passing now:

| Item | Status on baseline | Where |
|---|---|---|
| Pending-write intent, tmp/rename/fsync, transaction B, abort, startup recovery | landed | `crates/goat2-host-store/src/artifacts/mod.rs` (`commit_write`, `publish_and_commit`, `abort`), `recovery.rs`, `crash_tests.rs` (fail points and child-process crashes) |
| Logical quota (committed + reserved), soft/hard | landed | `mod.rs` `commit_write`, `usage_of`; `tests.rs` quota tests |
| 512 MiB free-space floor, fail closed, for blob writes | landed | `mod.rs` `commit_write` step 3, `disk.rs` |
| Free-space floor for `window.goat.storage` writes | **missing** | `kv.rs` `set_guarded` wrote with no free-space check |
| `clientRequestId` ledger (24 h, 10,000 LRU, checked before `expectedVersion`), `expectedVersion` | landed | `mod.rs` `ledger_*`, `check_target`, `update`; `tests.rs`, `crates/goat2-host/tests/artifacts_mcp.rs` |
| 25-pin cap | landed | `mod.rs` `set_pinned`; `tests.rs` `retention_keeps_pinned_and_held_versions_and_caps_pins` |
| `artifact.read` nonce markers, notice, line and byte pagination | landed | `crates/goat2-host-core/src/mcp/artifacts.rs` `read`, `page_lines`, `framed` |

## Decisions
- One floor for every write into the store: `ArtifactStore::open` copies
  `ArtifactLimits::min_free_disk_bytes` into `KvLimits::min_free_disk_bytes`, so fixtures that lower
  the store floor lower it for storage writes too.
- Only `set` is refused (`disk_space_low`, HTTP 507 on `/api/artifacts/storage`); `get`, `keys` and
  `delete` still run so a page can free what it stored. Free space that cannot be read refuses, as for
  blob writes. The probe is the store root (the kv folder's parent), which exists before the first
  write creates the kv folder.
- KV unit tests keep their `TempDir` alive: binding it to `_` dropped it at once and the KV store
  silently recreated the deleted path.
- `crates/goat2-host-core/src` untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_artifacts_kv_disk_floor` | Part 7 artifacts lane | KV free-space floor, docs | `45ab679540c` (2026-12-10) |

## Verification Proofs
On `45ab679540c` (Linux):
- Red first: the two new `kv.rs` tests failed before the check (`Ok(())` where `DiskSpaceLow` was
  expected); the host-assets route test failed with the check removed (`{"ok": true}` instead of 507).
- `cargo test -p goat2-host-store -p goat2-host-assets` -> all pass (77 + 187 and smaller binaries).
- `cargo clippy -p goat2-host-store -p goat2-host-assets --tests -- -D warnings` -> clean.
- `cargo fmt --all --check`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`,
  `node scripts/check-discipline.ts origin/goat2 HEAD` -> pass.

NOT RUN: macOS and Windows store tests (post-merge on the other OS, per review rules);
`crates/goat2-host` integration tests (no production path there changed); 50-run load proof (no new
concurrency or deadline test).

## Open Gaps
None in the audited scope.
