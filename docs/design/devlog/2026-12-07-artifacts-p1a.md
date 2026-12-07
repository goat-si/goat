# GOAT Artifacts P1-A: private local artifact store

## Goal
Land the first Artifacts slice: a private, local-only host store for bounded UTF-8 text artifacts
(contracts, store, recovery, quotas) behind the host switch `GOAT2_ARTIFACTS_STORE` (off), with no
UI, MCP tool, sharing or remote serving. Contract: [artifacts-p1a.md](../artifacts-p1a.md).

## Baseline & Audit Evidence
- Branch `goat2_artifacts_p1a_store` from `origin/goat2` `1d1d13cd51`, merged with `71088da766`.
- PRD: Artifacts PRD P1-A plus the coordinator's round-2 patch (reported 2026-12-07: write protocol
  with `pending_blob_writes`, logical quotas, 512 MiB free-space floor, ledger key, 25-pin cap).
- GOAT 1 has no durable artifact store (reviewer, read of `origin/dev` `98ff572b9c2c`:
  `ChannelBotArtifacts.ts` reads bot folders, `HtmlRender.ts` saves thread-scoped pages).

## Decisions
- Lane AT name split (Checkpoint 1) confirmed by lane AT: AT owns attachments, `agent_files::admit`,
  `artifact.pull/push` (`catalog/artifact_transfer.json`, `mcp/artifact_transfer.rs`); this lane owns
  the store and later `artifact.{create..promote}`.
- Store lives in `goat2-host-store` (layer 1) under `src/artifacts/`; host wiring in
  `goat2-host-core/src/artifacts.rs`; no client capability string until P1-B.
- Plan review (terra, two rounds): durable publication under an in-process publish lock with a
  per-writer directory sync; ledger and version read in one snapshot; aborts always remove their own
  tmp file; store directories synced at open.
- Code review (terra, two rounds): two-phase blob GC (`live` -> `deleting` -> unlink -> drop);
  recovery fails closed on any tmp unlink, directory entry or file-type error; directory chain synced
  at every open; detach sweep under `RECEIPTS_LOCK`. The round-2 P1 (fail-closed scans) was fixed in
  `12fae453f2` with an injected-error test and checked by the lane; no third round (PART1 rule).
- Load proof found a test race: a just-spawned crash child holds a copy of another test's
  `store.lock` descriptor until it execs. `open` now waits up to 5 s for the lock.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_artifacts_p1a_store` | ART-A | P1-A store, contracts, switch | landed `288d99d98a` (#4203, 2026-12-07) |
| `goat2_artifacts_p1a_macos` | ART-A | resolve the data dir before the no-follow SQLite open | #4212 (2026-12-07) |

## Verification Proofs
- `cargo test -p goat2-host-store --lib artifacts`: 40 passed (lidge, Linux).
- `cargo test -p goat2-contracts`: all binaries passed, including `generated` after the TS bless.
- `cargo test -p goat2-host --test artifacts_store_switch --test soft_delete_status --test thread_actions`: passed.
- `cargo test -p goat2-host-core --lib`: 1232 passed, 2 failed
  (`settings_schema_matches_host_settings_and_control_allowlist`,
  `every_section_fits_one_codex_instruction_entry`); both fail the same way on `origin/goat2`
  `71088da766` in the review worktree, files untouched by this branch.
- Load proof: the store test binary 50 times with `RUST_TEST_THREADS=4` and a busy loop on each of
  16 cores: 50 passed, 0 failed (1-minute load about 19).
- `cargo clippy -p goat2-contracts -p goat2-host-store -p goat2-host-core --all-targets -- -D warnings`,
  `cargo fmt`, `python3 scripts/check-layers.py --manifests`, `pnpm check:ratchets`,
  `node scripts/check-discipline.ts`: clean.
- Post-merge, Windows 11 Pro build 26200 (PC1, reported by its task) at `288d99d98a`: store 38/38 on
  4 runs (two Unix-only tests compiled out), contracts 2/2.
- Post-merge, macOS 27.0 (Mac mini, reported by its task) at `288d99d98a`: store 5 passed, 35 failed
  on 6 runs, host switch test 2/4: `open` returned `sqlite_error` because `SQLITE_OPEN_NOFOLLOW`
  refuses the `/var -> /private/var` symlink in temp paths. With a symlink-free `TMPDIR`: store
  40/40 on 6 runs, host switch 4/4. Fixed forward in #4212 (resolve the data dir once at open;
  regression test fails before, passes after on Linux).
- NOT RUN: power-loss durability (process crashes only); `cargo test --workspace`; macOS run of
  #4212 (follows its merge).

## Open Gaps
1. P1-B: `artifact.*` MCP tools, `artifacts/1` capability, provenance framing.
2. Pin API surface and share/snapshot holds (P2, P4) use the store's `pin_version` and `hold_count`.
3. Storage diagnostics (`storage_measure` `Category::Artifacts`) not wired yet.
