# A1 + E2-MCPKEYS: store crash recovery and MCP key ACL audit

Part 1 lanes `A1` (crash, truncated tail and power-loss recovery in `goat2-thread-store`) and `E2-MCPKEYS`
(owner-only, durable persistence of MCP secret keys on POSIX and Windows). Audited on `origin/goat2` `ad347e3bba`.

## A1: what already held

Each invariant below already had a deterministic test (fault hooks in `Faults`, no sleeps):

| Invariant | Test |
|---|---|
| unterminated partial last line is cut and kept in `goat.jsonl.torn-N` (synced before the log shrinks) | `tests/restart.rs` `an_unterminated_partial_line_is_cut_and_saved` |
| zero-filled tail after a crash is cut | `tests/restart.rs` `a_zero_filled_tail_is_cut` |
| complete last line without newline is kept | `tests/restart.rs` `a_complete_last_line_without_newline_is_kept` |
| complete malformed line or a seq gap fails closed, file untouched | `tests/restart.rs` `a_complete_malformed_line_fails_closed_and_is_not_touched`, `a_seq_gap_is_corruption` |
| crash at each step of a create, a delete and a restore | `src/crash_create_tests.rs`, `tests/index.rs` `a_crash_inside_delete_does_not_bring_the_thread_back` |
| crash between segment rename and hot-log swap; leftover `.partial` swept | `tests/compaction.rs` |
| replaced or truncated log refused by identity | `tests/file_identity.rs`, `tests/write_gate.rs` |
| missing, garbage or incomplete `cards.sqlite` rebuilt from the folders | `tests/index.rs` |
| card.json written atomically; corrupt card.json refolded | `tests/card_file.rs` |
| blob synced (file and folder) before the log line that names it | `src/blob.rs` `write_blob` |

Probes run once and not kept: a torn tail cut inside a multibyte UTF-8 character is cut and saved like any other
incomplete line; a WAL cut to two thirds after a crash snapshot loads every card.

## A1: gap found and fixed

A `cards.sqlite` cut short by a partial last page (here 99% of its length) made `Store::open` fail with
`Index(InvalidColumnType(0, "id", Null))`, so the host could not start. SQLite returns the missing bytes of a
short read as zeros, and the damaged page decoded into rows with a NULL id instead of reporting SQLITE_CORRUPT.
Only `NOTADB` and `CORRUPT` sent the startup load to the rebuild path.

Fix: `index::is_damaged_row` (`InvalidColumnType`, `FromSqlConversionFailure`, `IntegralValueOutOfRange`) joins
`is_corruption` on the startup `load_all` path in `src/store.rs`, which recreates the index and rebuilds it
from the thread folders, as for any other corrupt index.

Review round 1 (Codex gpt-6.1-terra xhigh on cc-03, APPROVE, no P0/P1) found a P2 of the same kind before
`load_all`: a `meta.complete` value stored with the wrong type failed `Index::open`. Fixed forward red-first:
`Index::open` also rebuilds on `is_damaged_row`, with a fourth case in the second test below. The reviewer notes
the broad guard could hide a future query/type mistake as a rebuild; the index is a cache, so that costs a
rebuild and no data. GOAT 1 has no cache index to compare: its update rollback runs `integrity_check` on its
authoritative database (`apps/server/src/serviceLauncherDatabase.ts:370-398` @ origin/dev).

Red first, both on the unfixed tree with the production error:

- `tests/index.rs` `an_index_cut_short_anywhere_still_opens_with_every_thread`: cuts at 10%, 50%, 90%, 99%,
  one page short and one byte short; every open succeeds with all 200 threads.
- `tests/index.rs` `index_rows_with_the_wrong_column_types_are_rebuilt`: a NULL id, text in `dirty`, a BLOB
  `doc`, a BLOB `meta.complete`; each open reports `Rebuilt { reason: "corrupt: ...", complete: true }` with the same cards.

Limit kept: a crash between `atomic_write`'s temp file and its rename leaves an inert `.card.json.tmp-<pid>-<hex>`
in the thread folder (the card itself stays old or new, never torn). Nothing sweeps it; it goes with the folder.

## E2-MCPKEYS: what already held

- `crates/goat2-host-ports/src/mcp/keys.rs`: POSIX creates `mcp-keys/` 0700 and `mcp-keys.sqlite` (plus
  `-wal`, `-shm`) 0600, reads the mode back and refuses keyed calls when it cannot; macOS ACL entries are
  removed (`make_staging_private`). Windows pins the data dir, folder and database, requires the exact owner-only
  descriptor, creates a missing store whole under a staging name, and refuses an existing permissive store for
  good through `mcp-keys.refused` (lane `docs/lanes/goat2_win_mcp_keys.md`). SQLite runs WAL at the default
  `synchronous=FULL`.
- MCP OAuth tokens (`crates/goat2-host-secrets/src/mcp_oauth_store.rs`) are sealed records in the owner-only
  `FileSecretStore` (0700/0600, Windows DACL; `src/vault.rs` tests).

## E2-MCPKEYS: dormant, not changed

`crates/goat2-host-mcp/src/mcp/operations.rs` `load_secret` (the agent-surface operation key) is Unix-only, and
after `hard_link` into place it does not sync `mcp-keys/`. No shipped catalog entry declares `operation`
(`crates/goat2-host-mcp-catalog/src/catalog/*.json`), so nothing reaches it today. The first producer that ships
needs a Windows owner-only key (`goat2_host_kit::owner_acl`) and a folder sync after the link.

Open for the owner: POSIX narrows an existing permissive `mcp-keys` store with chmod and reuses it, while Windows
refuses it for good because foreign handles opened while it was permissive survive an ACL change. The same holds
for POSIX file descriptors. Matching Windows would refuse keyed calls on any install whose store was ever
permissive, so it was left as a decision.

## Verification

See the lane report for the exact command output on the pushed head.

NOT RUN: Windows build and tests (no Windows target on this Linux machine; toolchains are owner-only). The change
adds no `cfg(windows)` code.
