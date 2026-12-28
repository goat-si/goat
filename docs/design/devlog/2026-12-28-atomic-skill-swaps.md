# P0-13: atomic skill swaps, compare-and-swap edits and checked backups

## Goal

An update of GOAT's built-in skill guides ends as the complete old or the complete new folder, also when the host dies in the
middle of it, and nothing a person wrote into the folder is lost. File edits and backups in `goat2-host-skills` and
`goat2-host-store` hold up against someone else changing the same file.

## Baseline & Audit Evidence

Baseline `5fdcd83582` (`origin/goat2`), read 2026-12-28.

- `crates/goat2-host-skills/src/skills/builtin.rs:513` wrote a guide file by file, without fsync, lock or recovery. A crash
  mixed two versions, a person's edit was overwritten without a trace, and a linked skill folder was written through.
- `crates/goat2-host-skills/src/skills/skill_approval/fs_ops.rs` `modify` checked the base, wrote a temporary file and renamed it
  without looking again.
- `crates/goat2-host-store/src/artifacts/sqlite.rs` `backup_if_migrating` deleted whatever was at the backup path first.

## Decisions

1. `goat2-host-store::safe_files` has the lock with a bounded wait, `edit_file` (content and links read again right before the
   rename, 8 tries, then `Conflict` with the file untouched) and the backups. The artifact store's lock uses it too.
2. `skills/skill_tree.rs` replaces `install_file_if_changed` and `materialize_skill_references`, which are deleted. State and
   lock are `.goat-skills.json` and `.goat-skills.lock` beside the skill folders.
3. One routine, `settle`, ends a swap after success, after an error and after a crash.
4. When an update fails, a guide that is already there stays in use and the reason is logged. A failed write used to leave the
   guide out of the session.
5. Files GOAT does not ship move along. A file that is replaced without a record that GOAT wrote it is first kept as
   `.<skill>.<file>.goat-backup-<hash>` with mode 0600. On the first start after this change there is no record yet, so the
   changed guides of the older version are kept this way once. The plan had left that case out. The review found that a
   person's file at a path GOAT ships later was lost by the same rule, so the exception is gone.
6. New guide files have mode 0600 and new folders 0700. Existing ones keep their mode.
7. `backup_if_migrating` stays: it also copies when an older `.pre-vN.bak` exists. It now refuses a link.
8. Neither crate writes a config file of another program. `edit_file` is used for the skill state and for
   `SkillApprovalGate`'s `modify`. The writers of provider config files are in other crates and are not changed here.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `fix/p0-13-atomic-skill-swaps-and-cas-config` | Lane C P0-13 | the two crates, `Cargo.lock`, this entry | the commit that adds this entry |

## Verification Proofs

- Red first on the baseline: the three tests of `builtin/install_tests.rs` failed (nothing recovered, no backup, written
  through a link).
- 14 mutations of the new code, each taking one protection out (hash check after the move, recovery, committed flag, staged
  check, path check, backup of an edit, backup without a record, restore order, check before the rename, link comparison, 0600,
  backup hash, backup link, and the old `backup_if_migrating`): each made at least one test fail.
- Crash tests stop the install and the recovery after every observed step by a panic. No destructor in the module touches the
  disk. No test stops in the middle of building or deleting a folder.
- On the final commit, Linux x86_64: `cargo test --locked -p goat2-host-skills -p goat2-host-store` (199 and 181 passed, 1 and 3
  ignored as before), `cargo clippy --locked -p goat2-host-skills -p goat2-host-store --all-targets -- -D warnings`,
  `cargo fmt --all -- --check`, `node scripts/check-discipline.ts`, `node scripts/check-ratchets.ts` and
  `scripts/check-layers.py` pass.
- On `8f1bea1ff5`, which differs from the final commit only in one test file, one comment and this entry: the swap and install tests 50 times
  in a row, `cargo check` of `goat2-host-core`, `goat2-host-engines` and `goat2-host-mcp-dispatch`, and the five session tests of
  `goat2-host-mcp-dispatch` in `capability_changes_tests.rs`.
- Independent Opus review: a plan audit (3 P1, all taken into the plan), round 1 on `d1c432d470` (1 P1, fixed test first) and
  round 2 on `8f1bea1ff5` (0 P0, 0 P1).
- NOT RUN: any build or test on Windows or macOS (no such target or machine in this lane; the `cfg(windows)` code was only
  read), the full workspace tests, `goat2-host` integration tests, a packaged app, the tests under CPU load.
- `scripts/disk-preflight.sh`: enough disk, but it exits 1 on the lane machine because kache and libssl-dev are not installed.

## Open Gaps

- A folder that cannot be swapped keeps its old guide, and each session start logs why. That is a linked skill folder, one with
  over 4,096 entries or 64 MiB, with a socket, pipe or unreadable file in it, and on Windows one with a file open in it, a
  process working in it, or a link the user may not create. A next step is to update single files there with `edit_file`.
- Files that move along are copied: they keep their mode and lose their modification time, extended attributes and Windows
  access rules. A link at the path of a guide is replaced by the guide, as before, and what it leads to stays.
- Between moving the old folder aside and naming the new one, the skill's path does not exist for a moment. A reader in that
  moment gets "not found". This happens only when a guide changes.
- An editor that keeps a file open during the swap and saves into the old handle afterwards writes into the folder that is
  deleted.
- `edit_file` cannot see a change between its last read and the rename. No portable file system call closes that gap.
- When the host dies in a swap and somebody then deletes `.goat-skills.json`, the old folder stays in its hidden
  `.goat-previous-*` place and GOAT's own guide is installed anew.
- `materialize_genui_skill` and `SkillApprovalGate` had no caller in the shipped host before this change and have none now.
- Provider config writers in other crates do not use `edit_file` yet.
