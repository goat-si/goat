# Desktop CUA security guards

## Goal
Fail closed on secret-file opens, destructive chords, web-app shims, stale snapshot diffs, and Windows background-pointer promotion. Linux and Windows pixel points cover drag, scroll, and move_cursor.

## Baseline
Branch goat2-cua-desktop-security-guards from origin/goat2 at 6b22610466. Observed: key canonicalization and a prefix web-app shim already existed; open_file had no path guard; non-mac drag, scroll, and move_cursor returned unsupported; snapshot since was not a host baseline.

## Decisions
- open_file checks the path before any handler runs: absolute, no dot-dot, no control bytes, at most 1024 bytes, no symlink that leaves the allowed roots, no secret extension, ~/.ssh/id_*, ~/.gnupg, or a private-key header in the first 256 bytes. Hard-blocked handlers include archive and disk-image utilities, terminals, and protected vault bundles.
- A webapp segment with a following component is a shim, in addition to the existing prefixes, and excluded apps use the same check.
- macOS command-shift delete/backspace, and Linux control-q and control-alt-l, join the existing destructive-chord list.
- observe with since keeps an in-memory baseline of path, role, ref, and digest. Secure and password fields are skipped. A refmap over 1 MiB is not cached. Missing baselines return SNAPSHOT_NOT_FOUND with reason expired, pruned, or unknown. Partial reads omit unchanged and removed.
- Linux and Windows drag, scroll, and move_cursor take screenshot pixels with the same basis id as click. The v1 golden rows for those calls were updated to the new results.
- A background pointer failure strips any foreground escalation hint. headed: true is an explicit foreground request; the failed call itself is not promoted. Legacy 32-bit GDI captures force alpha to 0xFF. On Windows, an interaction lease directory must have a user-only DACL.

## Proof
Observed: cargo clippy -p goat2-host-cua --all-targets -- -D warnings exited 0. cargo test -p goat2-host-cua --lib filters open_file, snapshot_delta, windows_confine, and desktop_ports_match_v1_golden passed after the final edit.

NOT RUN: full cargo test -p goat2-host-cua, cargo test -p goat2-contracts, hosted CI, a Windows DACL probe on a Windows machine.

## Review fold-back
The first dual review failed with no P0 and several P1s. The follow-up stops trusting caller-supplied home and roots, matches secret directories case-insensitively, treats Windows reparse points as links, refuses document extensions the OS would hand to a blocked handler, and runs that check from launch_plan. Snapshot baselines use the same secure-field test as private mode and do not hash those values. Windows lease directories are narrowed with private_fs before the owner-only check. PNG captures whose alpha is entirely zero but whose color is not are rewritten opaque, which is the path a delivered screenshot actually takes.

The second dual review of 13b9176b66 failed with no P0 and one P1. Launch planning sent every absolute executable through the document symlink jail, so a symlink outside the home directory, or one whose target contains `..`, was refused before the app could start. The approved path is no longer replaced. An executable file or app bundle keeps the caller's path. A document symlink still has to stay inside the home directory. Blocked document types, secret files, private-key headers, parent segments, and control characters are still refused.

## Proof (symlink correction)
RED, before refuse_launch_path existed: cargo test -p goat2-host-cua --lib desktop::launch::tests::a_symlink_executable_outside_home_keeps_its_launch_path -- --exact failed to compile (exit 101, E0425).

GREEN: cargo fmt -p goat2-host-cua -- --check exited 0. cargo test -p goat2-host-cua --lib desktop:: exited 0 (193 passed). cargo clippy -p goat2-host-cua --all-targets -- -D warnings exited 0.

NOT RUN: full cargo test -p goat2-host-cua, cargo test -p goat2-contracts, hosted CI, a Windows DACL probe on a Windows machine, a real Linux launch through the driver.

The third review of a2a894a9da split. One reviewer passed with a P2: reading an app-bundle directory returned unreadable. The other failed with two P1s: every directory symlink skipped the jail, and an executable symlink did not check the resolved file for a secret extension or secret directory.

A directory is now kept only when the resolved name is an app bundle, and that path is not read. Other directory symlinks use the document jail. An executable keeps the caller's path, including a relative symlink target, and is refused when the resolved file is a blocked document, a secret extension, a secret directory, or a private-key header. A relative launch string that contains a parent segment is refused. Plain command names are not.

## Proof (resolved target)
RED, on a2a894a9da plus the new tests and before this classification change: five launch tests failed. Executable symlinks to a secret file and to a secret directory returned Ok. An app-bundle directory returned open_file_unreadable. Directory symlinks returned open_file_unreadable instead of the jail result.

GREEN: cargo fmt -p goat2-host-cua exited 0. cargo test -p goat2-host-cua --lib for the launch and open_file tests exited 0 (18 passed). cargo clippy -p goat2-host-cua --all-targets -- -D warnings exited 0.

NOT RUN: full cargo test -p goat2-host-cua, cargo test -p goat2-contracts, hosted CI, a Windows DACL probe on a Windows machine, a real Linux launch through the driver.

## CI on the open pull request
The Windows target check failed to compile a symlink test that used the Unix symlink API. That assertion is now compiled only on Unix. The ratchet for unlocked pipes matched a helper named pipe in the snapshot TTL parser. The TTL is now built with Duration::from_secs directly.

Observed: cargo test -p goat2-host-cua --lib for the snapshot delta tests and the secret-file open test passed (3). cargo clippy -p goat2-host-cua --all-targets -- -D warnings exited 0.

NOT RUN: a local Windows cross check. This machine has no Windows SDK headers, so cargo check for x86_64-pc-windows-msvc stops in dependency C builds. The hosted Windows check is the proof for that target.
