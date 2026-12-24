# Windows: deleting a thread that used a board, and private files with inherited permissions

## Goal

1. A thread that ever used a board can be deleted on Windows (#7234), also right after a restart.
2. A private file that only this user can reach is never refused for good because of the shape of its
   permissions (#7004). A file another account can reach is still refused.

## Baseline & Audit Evidence

Baseline `6e566d5b856a` (`goat2`, 2026-12-24). Windows 11 build 26200, NTFS, standard (not elevated) user.

### #7234

- Observed (code): Windows cannot rename a folder while a file below it is open. The store deletes a thread by
  renaming `threads/<id>` (`goat2-thread-store/src/store/gate_delete.rs`), after closing its own log only.
- Observed (code): `FileBoardStore.boards` keeps every board it ever opened, with `board.jsonl` and `.lock` open.
  Nothing removes an entry except a failed `compact`.
- Observed (code): host start (`actor/board_wake.rs` `start`) opens every board to find owed wakes, so a restart opens
  dormant boards again.
- Observed (code): a background process's log (`threads/<id>/bg-processes/*.log`) is closed by its output tasks. The
  supervisor waits 2 s for them and then detaches them, still holding the file.
- Observed (code, found by the plan audit): a download of a thread's blob holds the file until the client has read it all.

Other files below a thread folder, checked in the code: card.json, assets, uploads, checkpoints, `.terminal-tui`,
`board-pins` and `stall-monitor.json` are opened for one read or write. The SQLite files (card index, search, cell
journals, artifacts) are in the data folder and not in a thread folder. No file watcher is placed on a thread folder.

### #7004

- Observed (code): one inherited full-control entry for this user already reads as private (`Verdict::Inherited`), so
  the `(I)(F)` that icacls shows does not cause the refusal by itself.
- Observed (code): the owner must be this user. icacls does not print the owner, and Windows makes Administrators the
  owner of files an elevated process creates. PR #7029 left this case refused (its open gap 2).
- Inferred: an elevated GOAT (the reporter had just updated) left the refused `-wal`.
- Observed (code): `mcp-keys.refused` keeps a store refused also when a newer build accepts the same files.
- Observed (code): `private_fs::is_private` accepts an inherited entry and `private_fs::open_private_append` does not.
  The owner log and the remote audit log ask the first and then open with the second, so a log with an inherited entry
  fails on every write. The secret vault uses the second too, but makes its whole folder exact when it opens.

Every Windows permission check in the repository:

| Check | Inherited entry for this user only | Change |
|---|---|---|
| `goat2-engine-api` `owner_acl` `verdict`, `is_owner_only` | accepted on files | none |
| `goat2-engine-api` `private_fs::open_private_append` | refused | none; the two logs rewrite such a file first |
| `goat2-host-ports` `mcp/keys/windows.rs` | accepted, but not when Administrators own the file | accept for SQLite's side files |
| `goat2-mesh` `pen/control_windows.rs` | accepted, owner not read | none |
| `goat2-pen-store` `private_windows.rs`, `pen/internal/state` | accepted, rewritten when it must be protected | none |
| `owner_acl::foreign_writer` (SSH files, data folder) | accepted, trusts SYSTEM and Administrators | none |

## Decisions

### Boards and other open files

1. `FileBoardStore::close_for_delete(owner)` takes the board out of the open ones, waits for the calls that are using it,
   closes its files and returns a guard. While a guard lives, calls on the board answer `Busy` and no board is made. After
   the last guard the board opens again on its next use, or does not exist if its folder is gone. If a call does not end in
   10 s, the board stays open and the delete fails with that reason.
2. `Host::delete_published`, which every host delete passes, holds a guard around the store's delete. The soft delete also
   holds one from before its snapshot copy, so the copy has the board's final state. Guards are counted.
3. After the delete, threads parked in `board.wait` on that board get one wake that says the board is gone, tried until each
   takes it. The stall monitor forgets the board, a deadline check that finds no board stops, and a late `create_board`
   does not bring the thread's folder back. A restore checks the restored board's waits as a start does.
4. `FileBoardStore::close_idle(board)` closes a board that no call uses and nobody waits on. The host calls it at the end of
   start-up for boards the stall monitor does not watch, and once when a watched board goes dormant. A board whose
   snapshot cannot be written stays open.
5. The store's folder rename uses `rename_durable`, which retries short locks (a scanner, a read that is ending).
6. The background-process supervisor ends output tasks that do not finish in time, which closes the log.
7. A file of the thread that is being downloaded over HTTP (asset route, media library) is held in
   `goat2_host_kit::streamed_file`. On Windows a delete ends those downloads first. A paused video would hold the folder
   for as long as it is paused.

### Permissions

8. SQLite's side files may be owned by this user or by Administrators
   (`Pinned::is_owner_only_file_of_user_or_admins`), also when they are found on disk. Their entries must still name this
   user alone with full control: an entry for Administrators or SYSTEM is refused. They are made exact, owner included,
   before SQLite opens them. Reason: the folder is checked first and is exact, so only this user or an administrator can
   have put a file there, and an administrator can take any file. The folder and the database keep the strict owner rule.
9. `open_private_append` stays strict. The owner log and the remote audit log now rewrite a file that is private but not in
   the form GOAT makes (`private_fs::is_private_as_made`) into a new private file, as they did for wider files. Appending
   in place would show new lines to a handle another account opened while the file was wider. The vault needs no change:
   opening it makes its whole folder exact.
10. A recorded refusal is lifted only when it is proven false. All of these must hold:
    - the marker is exact and unchanged since it was made,
    - the folder is exact, and the database and every side file pass today's checks,
    - one of those files has a shape older builds refused, which explains the marker,
    - the NTFS change number (USN) of the folder and every file is below the marker's, and none of their change times is
      later than the marker. What is checked now is then what was refused.

    The file system raises that number on every write and every permission, attribute and timestamp change, and no program
    can set it. A folder's number does not move when a file in it is removed, but its change time does. A store that was
    exposed and repaired later has changed, so it stays refused, as decided on 2026-12-05. So does a store on a volume
    without change numbers.

### Plan audit

Independent, Opus 5.6 high, 2026-12-24: no P0, no P1, ten P2. Taken: no folder for a deleted thread, the retried wake, the
check after a restore, the board list that skips a board being deleted, counted guards, waiting off the async workers, the
stall monitor, streamed files, and the logs that are rewritten (decision 9). `close_idle` was suggested for removal. It stays
because dormant boards should not be held open, but runs only at start and when a board goes dormant.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `fix/windows-board-delete-and-wal-acl` | `goat2-board`, `goat2-host-core`, `goat2-host-ports`, `goat2-host-terminal`, `goat2-thread-store`, `goat2-engine-api`, `goat2-host-kit`, `goat2-host-assets`, `goat2-host-ws` | see the pull request |

## Verification Proofs

Pending.

## Open Gaps

Pending.
