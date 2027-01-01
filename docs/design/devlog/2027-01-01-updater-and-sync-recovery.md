# PR 8296 recovery review

Base `a9fed4a142613597e04faff09223e4b29b188aad`. GOAT 1 at `916b5ccc1b2`, `apps/desktop/src/electron/ElectronUpdater.ts:206-215`, delegates installation to Electron. The two helpers and the Pen sync journal are GOAT 2 code.

## C4 plan

- Exercise an acknowledged memory journal through corruption, snapshot and reopen. Persist a fresh origin and use it in MemoryStore so host hello, tombstones and outgoing operations agree. Keep the existing protocol.
- Check missing main files and occupied quarantine names. Move the main database first in sync, schedule and screen storage, preserving the four source file checks.
- Stage the POSIX exchange at its recovery path. Require a Windows backup before setup. Keep it available after any uncertain restore. Preserve existing install locks through health verification and allow the new app to pass the boot guard.
- Use the install record's awaiting-workspace phase to distinguish the first launch from a retry. Preserve the backup until confirmation. Publish blocked versions atomically and deny installation on unreadable markers.
- Run the three affected Rust suites, formatting, Clippy, updater tests, recursive typecheck, discipline and ratchets. Return the pushed head to the coordinator for independent C4 review before merge.

## Regression evidence

On the pinned base the three missing-main tests returned success and the interior corruption test returned an empty batch for the peer that already acknowledged eight operations. The focused Rust run then passed all seven recovery cases. The new checks in `apps/desktop/src/updates/updaterRollbackAndCancel.test.ts` failed on an occupied rollback path, a missing lock at relaunch, malformed markers and Windows script ordering. An isolated two-launch probe also observed an unblocked retry. A second red run showed a competing storage instance could overwrite or remove the pending record.

The POSIX helper now exchanges the staged app directly at the backup name. Its generation stays locked and publishes the existing boot guard's relaunch field. The Windows helper publishes its verified copy by directory rename and keeps the lock through the final result. Startup marks an applied record awaiting workspace confirmation. A subsequent boot without that confirmation blocks the version. The install-on-quit record also refuses replacement until confirmed. The first Linux run of `node --test apps/desktop/src/updates/*.test.ts` reported 391 passed, 0 failed and 2 skipped.

NOT RUN: native Windows and macOS installer execution on this Linux host. Windows coverage checks the generated PowerShell. Independent C4 review and remote CI belong to the coordinator before merge.

## Round 2 C4 plan

Base `ee007a9aff4944ac02288551ca0049eb8b1ff469`. Supersedes the fresh-origin decision above.
Pen checks the bound device in `crates/goat2-host-memory/src/memory/links.rs:277` and
`crates/goat2-host-memory/src/memory/peer.rs:131`. Preserve it, persist issued sequences outside
SQLite and reconcile self watermarks during snapshot import. Advertise lost history through the floor
vector because `crates/goat2-memory/src/store_sync.rs:97` buffers gaps. No wire changes.
Before creating any of the three stores, isolate orphan journals and refuse unsafe files/sidecars.
Retain the updater's block evidence through marker failure on both platforms without arming
`rollbackPendingBlock` on pre-swap or installer failures. After single-instance acquisition, persist
first launch before workspace startup and hand failed boots to the existing swap helpers (including
Windows `-RollbackOnly` and Linux separate `.previous-<tag>` backups). Confirmed mounts release
`.rollback` backups. Exercise crash, retry, pre-swap failure, symlink refusal and success paths, run
affected Rust and updater suites, typecheck, discipline and ratchets, then hand off for review.

NOT RUN: native Windows and macOS installer execution on this Linux host. Windows coverage checks
the generated PowerShell and helper argument/handoff contract. Independent C4 review and remote CI
belong to the coordinator before merge.
