# goat2_win_store_identity: thread store file identity on Windows

Branch `goat2_win_store_identity` (Windows lane, 2026-12-05). Store = risky class: full independent review.

## What changed

- `goat2-thread-store` identifies the hot `goat.jsonl` by the open handle on every platform: unix (device, inode);
  Windows `GetFileInformationByHandleEx(FileIdInfo)` (64-bit volume serial, 128-bit file id), or the 64-bit file
  index only on NTFS where `FileIdInfo` is unsupported. Identities are tagged (`FileId` enum) and compare only within
  one scheme.
- `check_recovery_head` runs the same checks on Windows as on unix (length, identity, header epoch/start, trailing
  newline), so merge-back, fork and recovery work on Windows hosts.
- Fail closed: an append handle (also the first one of a slot) whose identity cannot be read is refused, nothing is
  appended, the thread stays usable and the next write tries again; a recorded identity is never overwritten.

## Rule: on Windows the data folder must be on a local NTFS or ReFS drive (coordinator decision 2026-12-05)

The store trusts a Windows file id only when the volume holding the data folder is a local drive formatted NTFS or
ReFS. FAT32/exFAT volumes and network shares (Microsoft documents that file ids there may change) give no trusted
identity, so on them:

- every thread write is refused with a CorruptLog that names the volume (e.g. "an exFAT volume", "a network share")
  and says: move the data folder to an NTFS or ReFS drive and point `GOAT2_DATA_DIR` (or `goat2-host --data-dir`)
  at it. The desktop app reads the same `GOAT2_DATA_DIR` (default `~/.goat2`, `~/.goat2-dev` for Dev);
- the host says so once at start: one host log error (category `data_dir_volume`) and `dataDirVolume` {kind,
  message} in every `host.diagnostics` snapshot (`goat2_thread_store::data_dir_volume_problem`, checked in
  `goat2-host-core` `core/mod.rs` when diagnostics open). No contracts change.

macOS and Linux are unaffected (device and inode are always available).

## Known gaps left for other slices

- MCP keyed records are memory-only on Windows (`goat2-host-ports/src/mcp/keys.rs` `open_handle`): merge-back
  receipts and the fork coordinator still refuse on Windows until a verified owner-only ACL check lands (keyed MCP
  slice).
- `fsutil::sync_dir` is a no-op off unix; `sync_tree` opens files for writing on Windows; `blob::open_no_follow`
  off unix checks symlinks by path only.
