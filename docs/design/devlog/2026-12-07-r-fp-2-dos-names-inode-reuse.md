# 2026-12-07 R-FP-2: DOS device names and ext4 inode reuse

Lane `goat2_r_fp_2_assets_store` (R-FP manifest batch 2, P1 Rust). Corpus `lidge-jun/fuck-powershell` `328df8a`,
cases `reserved-dos-device-names` and `ext4-inode-reuse`. Base: origin/goat2 `1fcdc7f21a`. Files: `crates/goat2-host-assets/`,
`crates/goat2-thread-store/`.

## ext4-inode-reuse

The thread store keeps the hot log's identity (`store.rs` `FileId::Unix`) and checks it whenever it reopens
`goat.jsonl` by path: an append handle closed by the `max_open_logs` cap, the recovery check, tail verification and
steer recovery. On unix that identity was device and inode only. ext4 hands a freed inode number to the next file
created, so a log deleted and written again with the same bytes outside the store passed the check and the store
appended into the foreign file.

- `FileId::Unix` adds the birth time (statx via `Metadata::created`) and on Linux the inode generation
  (`FS_IOC_GETVERSION` on the open handle). Neither changes when the store appends; a value present on one side and
  missing on the other never compares equal. Where a file system records neither (older tmpfs, some network file
  systems) only device and inode remain, as before: timestamps and generations are strong evidence, not a proof, and
  refusing writes on those volumes was judged worse than the remaining gap.
- `files/watch.rs` folder identity (the re-arm check for a watched root moved or replaced) adds the birth time for
  the same reason: a watched root deleted and made again could come back on the same inode and stay un-rearmed.

## reserved-dos-device-names

`goat2_thread_store::is_windows_reserved_device_name` (`fsutil.rs`): CON, PRN, AUX, NUL, COM1-9, LPT1-9, the
superscript COM/LPT forms, CONIN$ and CONOUT$, any case, with an extension, after trailing dots/spaces and spaces before
`.`/`:`. Used by:

- Thread store: `create_thread` and `restore_thread_dir` refuse such an id on every platform (`validate_new_thread_id`;
  thread folders move between hosts). Startup's `validate_thread_id` is unchanged, so an existing folder still loads.
- Host assets: a new attachment id (`valid_new_attachment_id`: thread blob, tool-output image, adopted upload; names
  `blobs/<id>.<ext>`) is refused on every platform; looking one up (`valid_attachment_id`) refuses it on Windows only, so a
  blob already stored under such an id on Linux or macOS stays readable. Workspace write/create (`resolve_write_target`),
  workspace read (`resolve_read_target`) and agent file admission (`admit`) refuse a device-name segment on Windows only
  (`PathNotFile` / `NotAFile`); elsewhere these are ordinary names.
- `goat2-thread-store` moved from a dev-dependency to a dependency of `goat2-host-assets` (layer 2 -> 0, no lockfile change).

## Proof

- RED before the fix (Linux ext4): `open_logs::a_log_recreated_on_a_reused_inode_is_still_refused` (inode reused on the
  first try; the append landed in the recreated file), `log_and_fold::thread_ids_naming_a_dos_device_are_refused`,
  `assets::tests::attachment_ids_naming_a_dos_device_are_refused`,
  `file_io::device_name_tests::windows_refuses_dos_device_names_in_a_workspace_write` (Windows branch driven by a
  parameter), `watch::identity_tests::a_folder_made_again_on_a_reused_inode_has_another_identity`.
- GREEN: `cargo test -p goat2-host-assets -p goat2-thread-store`, `cargo clippy -p goat2-host-assets -p goat2-thread-store
  --tests -- -D warnings`, `pnpm check:ratchets`, `scripts/check-layers.py --manifests`. Linux (cloud VM, ext4).
- NOT RUN: native Windows run of the device-name refusals (Windows CI cross-check on the PR), macOS (APFS birth time),
  a filesystem without birth time or generation.

## Review

Terra (gpt-6.1-terra xhigh): plan audit REQUEST_CHANGES (tool-image ids, both-None fallback) handled above; C review of
`ad882f9958` APPROVE with P2s. Fixed forward: lookups of existing attachment ids. Left as P2: the inode-reuse tests still
pass (and print `inode reused = false`) on a file system that never reuses the number; the Windows path tests run the
Windows rule through Linux path parsing, so backslash and drive-prefix splitting needs the native Windows run.
