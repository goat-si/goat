# goat2_win_mcp_keys: durable keyed MCP outcomes on Windows

Lane brief: the Windows lane (coordinator thread on mbp-hub). Risky class (keyed MCP + ACL): full independent review, not merged by this lane.

## What it does

Before this branch, `crates/goat2-host-ports/src/mcp/keys.rs` `open_handle` kept keyed MCP outcomes in memory on Windows, so a clientRequestId retry after a host restart could run again. Now the store is durable on Windows too, behind a verified owner-only descriptor (`crates/goat2-host-kit/src/owner_acl.rs`):

- The data dir, `mcp-keys` folder and `mcp-keys.sqlite` are opened as handles that refuse symlinks and junctions, and are held without delete sharing for the store's lifetime, so nothing can be swapped between the check and SQLite's open.
- The descriptor must be exact: owner = this user, protected DACL, one ACE allowing this user FILE_ALL_ACCESS (OI|CI on the folder). SQLite's side files may instead carry the one entry inherited from the folder.
- Only a missing store is created: whole under `mcp-keys.creating-<uuid>` with the exact descriptor, then renamed into place.

## Existing store that is not owner-only: decision (b)

Review R2 found that setting an untrusted store aside and starting empty could let a completed or unresolved clientRequestId run again. The delta check after R2 found that restoring the ACL and reopening is not safe either (P1): another account may still hold read/write handles it opened while the store was permissive, an ACL change does not revoke them, and the pins share read and write, so those handles could read or change live outcomes.

Two directions were weighed:

- (a) An offline verified migration into new owner-only objects, by a person or a recovery command, with the old objects never reopened.
- (b) An existing store that is not exactly owner-only stays Unavailable for good, and a person resets it on purpose.

The coordinator chose (b) (2026-12-05). (a) is in `docs/backlog/P2.md` as fix forward.

The behaviour now: the key store's permissions are not owner-only, so GOAT will not open it, and keyed MCP calls are refused (`storage_failed`, nothing runs). The host logs each reason once as `mcp_keys` in host.jsonl. To reset it, quit GOAT, move the `mcp-keys` folder, any `mcp-keys.untrusted-*` folder and the `mcp-keys.refused` file out of the data folder, and start GOAT again. The saved outcomes in it are not carried over. Neither the refusal nor the docs suggest restoring permissions and retrying.

## Refusal marker: decision (b) + refusal marker, coordinator 2026-12-05

The light check on `9499cc850b` found that (b) was not enforced: the store checked only its current permissions, so if someone made them owner-only again outside GOAT, the next start reopened the same objects while foreign handles might survive (P1). The coordinator chose a refusal marker (option 1; the other option was to narrow the docs).

- The first refusal of an existing store that is not exactly owner-only (folder, database, -wal, -shm, -journal, or a missing database) writes `mcp-keys.refused` in the data folder, created with the same owner-only helper (`Pinned::create`: CREATE_NEW with the exact descriptor, never following a junction or other reparse point).
- The marker is checked before anything in `mcp-keys` is opened. While it exists, the store is refused even if its permissions read as exact again.
- A marker with no `mcp-keys` folder still refuses, and the reason names the marker and says no folder is present. The folder may have been moved while the marker stayed, and only the full reset of all three items clears a refusal.
- Anything at the marker path counts as a marker, a junction or other reparse point included; it is never written through.
- If the marker cannot be written, this start still refuses, and the reason says the refusal could not be recorded (with the error kind), so a later start may not remember it.
- The host logs each distinct reason once: the first refusal, then the recorded refusal on later tries.
- Scope of the guarantee (coordinator decision (1), 2026-12-05): every refusal caused by the store's ACL or identity checks is recorded in `mcp-keys.refused` (or reported as unrecorded); later open/init failures on a verified owner-only store (SQLite open, WAL/schema init, pin re-check, prune) and the data-folder pin / marker lookup itself are transient, are not recorded, and are retried on the next start. The marker exists for handles kept while the ACLs were not owner-only, and these failures never open a permissive store.

## Limits

- Junctions above the data dir are not checked. On DESKTOP-7ITA50E a plain ancestor folder could not be renamed while the store was open, but an ancestor junction could be retargeted; the next start then creates a fresh empty store at the new target (`docs/backlog/P2.md`).
- GOAT 1 had no equivalent ACL step: it kept keyed outcomes in its main state database (`apps/server/src/persistence/Migrations/122_McpRequestReservations.ts:12` @ origin/dev).

## History

- `860d0def36`: durable keys on Windows behind a verified owner-only ACL (its subject starts with a UTF-8 BOM; drop it in the squash).
- `7f5a858244`, `01648d6ad1`: review R1 (pinned handles, exact descriptor, journal checked before open).
- `e216de75c8`: review R2 (fail closed, never reset; reason logged once).
- `9499cc850b`: decision (b) wording, reset test, docs and backlog rows.
- `c1674b85fd`: refusal marker `mcp-keys.refused` (decision (b) + refusal marker, coordinator 2026-12-05).
- `9016b6e038`, `635e808219`, `076b4ccc26`: refusals from opening or checking an existing store are recorded; the unreadable-folder test.
- Final delta check P1 (unrecorded post-check failures) resolved by coordinator decision (1), 2026-12-05: guarantee narrowed, docs only.
