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

The behaviour now: the key store's permissions are not owner-only, so GOAT will not open it, and keyed MCP calls are refused (`storage_failed`, nothing runs). The host logs the reason once as `mcp_keys` in host.jsonl. To reset it, quit GOAT, move the `mcp-keys` folder (and any `mcp-keys.untrusted-*` folder) out of the data folder, and start GOAT again. The saved outcomes in it are not carried over. Neither the refusal nor the docs suggest restoring permissions and retrying.

## Limits

- Junctions above the data dir are not checked. On DESKTOP-7ITA50E a plain ancestor folder could not be renamed while the store was open, but an ancestor junction could be retargeted; the next start then creates a fresh empty store at the new target (`docs/backlog/P2.md`).
- GOAT 1 had no equivalent ACL step: it kept keyed outcomes in its main state database (`apps/server/src/persistence/Migrations/122_McpRequestReservations.ts:12` @ origin/dev).

## History

- `860d0def36`: durable keys on Windows behind a verified owner-only ACL (its subject starts with a UTF-8 BOM; drop it in the squash).
- `7f5a858244`, `01648d6ad1`: review R1 (pinned handles, exact descriptor, journal checked before open).
- `e216de75c8`: review R2 (fail closed, never reset; reason logged once).
- This delta: decision (b) wording, reset test, docs and backlog rows.
