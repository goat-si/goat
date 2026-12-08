# Usage ledger below a symlinked data-dir ancestor

## Goal
The SQLite usage ledger opens read-write when the data dir's path has a symlinked ancestor (every
macOS temp dir sits below `/var -> /private/var`), while a linked database, `-wal`, `-shm` or
`.lock` file is still refused and the ledger then runs read-only without writing through the link.

## Baseline & Audit Evidence
- Baseline `f611966c952` (goat2, 2026-12-08).
- Reported (macOS post-merge run, 2026-12-08, at `d4907a86374` and `3b4545b2762`):
  `cargo test -p goat2-host-engines` failed 15 usage ledger tests with the default `TMPDIR`, mostly
  `assertion failed: uses_database()`; all passed with `TMPDIR` resolved.
- Inferred from code: `LedgerDb::open` (`crates/goat2-host-engines/src/providers/usage_ledger/ledger_db.rs`)
  opened the database with `SQLITE_OPEN_NOFOLLOW` (from #4358) on the unresolved path. SQLite refuses a
  symlink anywhere in that path, so the open failed and `UsageLedger::open` fell back to read-only.
  Linux CI's `/tmp` is no link, so CI never saw it. In the product, any data dir below a symlinked
  folder ran the ledger read-only.
- Other `SQLITE_OPEN_NOFOLLOW` opens audited: gateway store, external mailbox, screen journal, site
  notes and the artifact store (#4378) already resolve their folder first. The ledger was the only gap.

## Decisions
- Resolve the database's folder once in `LedgerDb::open` (`std::fs::canonicalize` of the parent), the
  same pattern as the gateway store and external mailbox, so every later open, reopen and quarantine
  uses the resolved path. The database, its sidecars and the lock file keep their no-symlink checks
  on the resolved path. A symlinked data dir itself now works too, as it already does for the
  gateway store and artifact store.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_usage_ledger_symlink_ancestor` | lane LEDGER-SYMLINK | ledger open + 2 tests | see PR |

## Verification Proofs
On the branch (macOS, the 26.5 SDK used for the build because the default 27.0 SDK cannot be read by this machine's linker):
- Red first: `a_ledger_below_a_symlinked_ancestor_uses_the_database` failed on `f611966c952` with
  `TMPDIR` resolved (`assertion failed: ledger.uses_database()`), passes after the fix.
- `a_symlinked_database_or_sidecar_below_a_symlinked_ancestor_is_refused` passes before and after.
- `cargo test -p goat2-host-engines` with the default `TMPDIR` (below `/var`): 139 + 1 passed, 0 failed.
- Same with `RUST_TEST_THREADS=4`: 139 + 1 passed, 0 failed.
- `cargo clippy -p goat2-host-engines --all-targets -- -D warnings`: clean. `cargo fmt --check`: clean.

NOT RUN: Linux and Windows runs of the crate (fast CI on the PR covers Linux check only).

## Open Gaps
- None for the ledger.

