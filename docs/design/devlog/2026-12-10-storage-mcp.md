# Storage MCP: storage.usage and storage.clean (2026-12-10)

Lane: Part 10 storage diagnostics (`storage.usage` / `storage.clean`). Base: `origin/goat2` @ `bd821c2462`.
GOAT 1 reference: `goat-si/goat` @ `916b5ccc1b2` (`apps/server/src/mcp/toolkits/storage/handlers.ts`,
`apps/server/src/storage/StorageConsent.ts`, `apps/server/src/storage/storageScan.ts`,
`packages/contracts/src/storageUsage.ts`, `packages/contracts/src/agentSurface/entries/storage.ts`).

## Audit: what already landed

| Piece | Where | State |
|---|---|---|
| Data-dir usage scanner, item ids and identity tokens, person consent tickets (single use, 60 min, digest bound, persisted), re-verify + canonical containment before delete | `crates/goat2-host-diagnostics/src/storage.rs` (`StorageConsentGuard`) | Built and unit-tested; **no caller outside tests** |
| Read-only scan through `host.diagnostics` (`rescanStorage`) and `GET /diagnostics` | `goat2-host-diagnostics/src/host_diagnostics.rs`, catalog `host.json` | Landed |
| Settings > Storage category totals (`measure_storage` WS frame) | `goat2-host-diagnostics/src/storage_measure.rs`, `goat2-host-ws/src/ws/storage_measure.rs` | Landed |
| Worktree cleanup runs with snapshots (Settings > Storage, Delete now, peer runs) | Part 5 worktree crates, `goat2-host-core/src/ws/remote_storage.rs` | Landed |
| `storage.usage` / `storage.clean` agent tools | GOAT 1 had `goat_storage_usage` / `goat_storage_clean`; GOAT 2 keeps only frozen legacy spellings (`crates/goat2-host-mcp-catalog/codegen/v1-legacy-spellings.json`) | **Missing** |

## A-Gate (codex gpt-6.1-terra, xhigh): CHANGES, three P1s, all taken

1. A gate approval stays "Allowed" for its scope for the rest of the run, so a scope bound only to the
   items could be reused by a second call with another key. Fix: the router's digest binds the
   `(id, token)` pairs **and** the call's `clientRequestId`; a new key opens a new card, a retry with the
   same key replays the keyed outcome.
2. The item token hashed aggregate bytes, file count and newest mtime, and deletion was path based after
   canonicalization. Fix: a rotated log's token binds its file identity (device, inode, length, mtime and
   ctime); deletion opens `logs/` with `O_DIRECTORY|O_NOFOLLOW` below the canonical data dir, reads the
   entry with `fstatat(AT_SYMLINK_NOFOLLOW)`, recomputes the token from that and unlinks through the same
   handle only when it still matches (other platforms: the same checks by path).
3. Age does not prove a temp folder unused (GOAT 1 also checked thread bindings, other servers and process
   working directories). Fix: temp folders are `needs_attention`, never removable; the removable bucket
   allowlist is rotated logs only, and the recursive directory delete is gone.

## C-Gate round 1 (codex gpt-6.1-terra, xhigh): CHANGES, four P1s, all taken

1. The approval digest joined key and items with delimiters; key text could stand for an item. Now every
   part is length-prefixed (regression test with a pair that collided before).
2. The identity check and the unlink were two steps. Now the entry is checked in full at its name, moved
   with one `renameat` to a private `.storage-clean-<uuid>` name, and unlinked only if the moved entry is
   the same inode unchanged (a rename changes only the change time); anything else goes back by `linkat`
   (never over a file that took the name), else to the free name or a kept name. Nothing is deleted on a
   mismatch.
3. The card listed 20 paths; it now lists every one (up to 200), as GOAT 1 did.
4. Off Unix creation time stood in for identity. The token now adds a SHA-256 of the contents (up to 64 MiB);
   unreadable metadata or a larger file is `needs_attention`.
- P2: `storage.usage` is open to outside MCP clients holding the diagnostics-read scope; `storage.clean` stays
  thread only (outside clients fail closed).

## C-Gate round 2 (final): CHANGES, three P1s, all taken

1. A restore could rename onto the original name after checking it was free. Now a restore only hard
   links (never replaces) or moves to a fresh unique kept name.
2. Off Unix the removal checked `logs` and then worked by path. Off Unix nothing is removable now: rotated
   logs are `needs_attention` and the removal only refuses; the tests that delete are Unix only.
3. A same-length in-place rewrite with a restored mtime between the check and the rename was not seen
   (the rename masks the change time). The token now includes a SHA-256 of the contents on every
   platform (scan reads through an `O_NOFOLLOW` handle and checks it is the scanned inode); the moved
   file is opened without following links and must hash to the approved contents before it is unlinked.

## Gaps this slice closes

1. No agent tool reads the cleanup-ready storage report (ids + tokens) and none can delete anything; the consent guard is unwired.
2. Live state: the scanner offers `<dataDir>/tmp` / `temp` as removable even when something wrote there seconds ago, when the walk was cut short (entry budget, depth cap, unreadable folder), or when it holds a git checkout. GOAT 1 offered a temp folder only after 24 h without change, with a complete content stamp and no `.git` (`storageScan.ts` `stamped`, `storagePaths.ts` `TEMP_MIN_AGE_MS`).

## Design (as built)

- `storage.usage` (`goat_storage_usage`, read, either caller): `{rescan?}`; the guard's report (`dataDir`, totals, items with id, kind, path, bytes, fileCount, state, selected, reason, token, notes). Cached unless `rescan` or none cached.
- `storage.clean` (`goat_storage_clean`, destructive, thread caller, `keyRequired` per the registry rule for new writes): `{clientRequestId, items? (1..200 {id, token}), dryRun? (default true)}`.
  - Dry run deletes nothing: previews `items` or the default selection.
  - `dryRun:false` needs `items`. Before the key is reserved the router resolves them against the latest scan; unknown, stale or not removable items ask nobody. Otherwise `authorize_control_write("storage.clean", "<digest>|<plan>")` opens an Accept/Decline card in every runtime mode, naming every path and size (first 20, then a count). After Accept the same call runs: the handler checks and asks the gate again, files, approves and spends one guard ticket, and the guard re-scans and deletes through the anchored unlink, writing a host.jsonl audit line.
  - Items the scan no longer offers fall through the router so a keyed retry replays its first outcome; a new call is refused by the handler before any deletion.
- Wiring: `McpHost::storage_diagnostics()` (goat2-host-ports, default None), `goat2-host-mcp/src/mcp/storage_ops.rs`, catalog `catalog/storage.json`, instructions group "Hosts, machines, SSH & updates"; the legacy spellings for both names are removed (the catalog defines them now).
- `crates/goat2-host-core/src` is net negative (+31 / -106): one accessor, one gate arm, two catalog group lines; the host restart test moved to `crates/goat2-host/tests/storage_mcp.rs`. `pending_request.*` and `HostSettings` untouched.
- Out of scope (GOAT 1 had them; GOAT 2 owns them elsewhere): worktree / build-output / runtime deletion (Part 5 cleanup runs), `host` routing, disk free in the report (`host.status` has it), retention settings, Settings UI.

## Verification (base `bd821c2462`, macOS)

- Red first: `storage_scan_never_offers_temp_folders_for_deletion` and `storage_guard_skips_rotated_log_replaced_with_same_size_and_mtime` failed before the scanner change (temp `Removable`; replaced file `removed`), pass after. `storage_guard_never_follows_a_logs_folder_swapped_for_a_link` passed before and stays as a regression test.
- `cargo test -p goat2-host-diagnostics`: 58 passed (with the in-place rewrite test; the swap test also checks nothing is left aside).
- `cargo test -p goat2-host --test storage_mcp`: 5 passed (usage kinds; dry run and refused items delete nothing and open no card; approval of the exact call in full access, Accept/Decline only, card names the path, other key asks again, only the approved file goes, replay, gone item refused; decline and post-approval rewrite delete nothing; ticket survives restart).
- `cargo test -p goat2-host-mcp -p goat2-host-ports`: all pass except `oauth::tests::no_token_code_or_state_reaches_the_logs` in the parallel run (global log capture); it passes alone and touches nothing here.
- `cargo test -p goat2-host-mcp-catalog -p goat2-engine-claude`, `cargo test -p goat2-engine-acp --lib antigravity_goat_tools`: pass.
- `cargo test -p goat2-host-core --lib -- control:: instructions diagnostics::`: 68 passed, 1 failed: `setting_descriptors_match_all_host_settings_fields_with_zero_drift` (47 descriptors vs 46 asserted). HostSettings is another lane's; no file in this diff feeds the descriptors; pre-existing on the base.
- `cargo clippy --tests -p goat2-host-diagnostics -p goat2-host-ports -p goat2-host-mcp -p goat2-host-mcp-catalog -p goat2-host-core -p goat2-host -- -D warnings`, `cargo fmt --all --check`, `node scripts/mcp-catalog-codegen.ts`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`: pass.

NOT RUN: the non-Unix branch of `FileIdentity::read` / `remove_rotated_log` was not compiled (no Windows target on this Mac; installing one is owner-only). Full `goat2-engine-acp` lib suite (two sign-in process-group tests, `antigravity_sign_in::...huge_no_newline_stdout_boundedly` and `grok_sign_in::timeout_kills_grandchild_process_group`, hung idle in this shell; unrelated to this diff). Full `cargo test --workspace`. Linux and Windows runs (Windows takes the path-based removal branch).
