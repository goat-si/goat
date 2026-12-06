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
- Creating a thread runs the same check: the volume first (an unsupported one creates nothing, not even the creation
  intent), then the identity of the new, still empty `goat.jsonl` handle before the header is written. A refusal
  removes the empty log, the folder and the creation intent and announces nothing; the created log's identity is
  recorded, so the first append handle must match it.

## Every path that creates or writes a goat.jsonl (crates/goat2-thread-store/src)

- `store.rs` `create_reserved` (`log::create_empty` + `log::write_initial`): the only creator of a new log; checked
  as above. Fork and merge-back create their threads through `create_thread` and write through the append paths.
- `store.rs` `writer` (`log::open_append`): every append (`append*`, `append_recovery_*`, settlement, merge-back
  target inputs) gets its handle here; checked (identity readable and equal to the recorded one).
- `store.rs` compaction swap and startup finish of an interrupted swap (`segment::rewrite_hot`): rewrite the store's own
  hot file, then clear the recorded identity; the next append goes through `writer`, which must read one.
- `store.rs` `restore_thread_dir`: renames a staged folder in; the store writes no log bytes there, later appends go
  through `writer`.
- `log.rs` `verify_tail` (startup and reopen): truncates a torn tail of the store's own log; no new bytes, not gated.
- `store.rs` sync of a thread whose handle was closed (`log::open_append` only to fsync): writes nothing.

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

- Fix forward (final delta check, 2026-12-05):
  - P2: the remote/local test is path based (`GetVolumePathNameW` + `GetDriveTypeW` on the log path), and
    `Store::open` keeps a relative data dir as given; a junction or a relative path can name a different volume than
    the handle's. Classify from the handle (or canonicalize the data dir at open).
  - P2: startup settlement appends run in `Store::open` before `host.diagnostics` exists, so on an unsupported volume a
    host with threads to settle fails to start and the `dataDirVolume` diagnostic is never shown; check the volume
    before settlement and report it there.
- MCP keyed records are memory-only on Windows (`goat2-host-ports/src/mcp/keys.rs` `open_handle`): merge-back
  receipts and the fork coordinator still refuse on Windows until a verified owner-only ACL check lands (keyed MCP
  slice).
- `fsutil::sync_dir` is a no-op off unix; `sync_tree` opens files for writing on Windows; `blob::open_no_follow`
  off unix checks symlinks by path only.
