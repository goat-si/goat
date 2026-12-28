# Windows mcp-keys WAL permissions, diagnostics and shutdown checkpoint

## Goal

On Windows, a side file SQLite left behind (`mcp-keys.sqlite-wal`, `-shm`, `-journal`) that only this user
can reach no longer turns keyed MCP calls off at the next start (#7004). A store another account could have
reached is still refused, and the log says which permission entry caused it.

## Baseline & Audit Evidence

Baseline `4875288b9fdc` (`goat2`, 2026-12-22).

- Observed (code): `crates/goat2-engine-api/src/owner_acl.rs` `classify` answers only Exact, Inherited or
  Other. Descriptors that name this user alone but have two entries, a protected DACL with an inherited
  entry, or an unprotected explicit entry all read as Other, with no reason.
- Observed (code): `crates/goat2-host-ports/src/mcp/keys/windows.rs` `check` runs before the side files are
  tightened, so one Other side file writes `mcp-keys.refused` for good. Every open failure, a sharing
  violation included, is reported as "a junction, symlink or folder" and recorded too.
- Observed (code): `KeyStore` has no `Drop`, so its log is only emptied when SQLite closes the last
  connection.
- Reported (#7004): the refused `-wal` shows `<user>:(I)(F)` in icacls.
- Inferred: one inherited full-control entry already reads as Inherited, unless the DACL is protected or
  the **owner** is another account. icacls does not print the owner. Windows makes Administrators the
  owner of files an elevated process creates, so a `-wal` made by an elevated GOAT has the wrong owner
  while icacls looks right. The new diagnostic prints the owner, so the next report settles it.

## Decisions

1. `Verdict` and `classify` stay as they are for every other caller.
2. `Pinned::is_strictly_owner_only_file`: a file, owner this user, DACL present with at least one entry,
   every entry ACCESS_ALLOWED for this user, flags within INHERITED | OI | CI, every mask made of file
   rights or GENERIC_ALL, and full control between them. A lone partial grant is refused: neither GOAT
   nor SQLite writes one.
3. `Pinned::describe_acl`: owner, expected user, control bits, protection, entry count, the first eight
   entries and a reason code. It goes to the log only. The text shown to the person is unchanged.
4. `WrongObject` is the error payload for a symlink, junction or other kind, and `is_transient_lock` is true
   for Win32 errors 32 and 33.
5. Store open: folder proven Exact, then every file is opened and checked, then every file is made exact
   while its checking pin is still held. Nothing is changed when any file is refused.
6. Errors 32 and 33 are returned without the marker and without the reset instructions. An existing
   marker is never removed or ignored.
7. New side files are made exact as soon as the first tables exist, owner included, so a crash after that
   leaves files that read as Exact at the next start, also when GOAT ran elevated. Their entries must name
   this user alone, and the owner must be this user or Administrators. Anything else is refused and recorded. The
   check before SQLite's open does not use this wider owner rule: a leftover owned by another account is
   still refused. A file in use at that moment keeps its inherited entry, with a warning.
8. `Drop for KeyStore`: `try_lock`, no busy wait, `wal_checkpoint(TRUNCATE)`, result ignored. A poisoned lock
   is taken over. `db` is declared before `_pins`, so SQLite closes while the pins are held. This empties the
   log on a clean stop only. A killed process never runs it.
9. Side-file pins are released before SQLite opens, because SQLite has to delete those files. A side file
   that disappears before it is opened counts as absent.

Plan audit (independent, 2026-12-22): no P0 or P1. Its four P2 findings are in decisions 7 and 9, the goal and
the open gaps. Diff review (same reviewer, 2026-12-22): no P0 or P1. Its P2 on recording a refusal found after
the open is fixed. The rest is in the open gaps.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `fix/windows-mcp-keys-wal-acl-recovery` | JUN | `owner_acl`, `mcp/keys` | see the pull request |

## Verification Proofs

On Linux, 2026-12-22, on the branch tip:

- `cargo test --locked -p goat2-host-ports --lib mcp::keys::tests`: 12 passed.
  `closing_the_store_empties_the_log` failed before `Drop` existed (103032 bytes left in the log).
- `cargo clippy -p goat2-engine-api -p goat2-host-ports --all-targets --locked -- -D warnings`: clean.
- The same Clippy run with `--target x86_64-pc-windows-msvc`: clean. It used a stand-in C compiler that writes
  empty objects, so it type-checks and lints the Windows Rust code and tests and links nothing.
- `cargo fmt --check`, `pnpm check:ratchets`, `python3 scripts/check-layers.py --manifests`: pass.

Windows, reported by the coordinator on 2026-12-22 for `4d3b8750c434`:

- Standard user: `owner_acl::tests` 13 of 13, `mcp::keys::windows_tests` 24 of 24, `mcp::keys::tests` 12 of 12.
- Elevated CI runner (`lane=windows`, run 51011963174): `goat2-engine-api` 145 passed, 1 failed.
  `a_held_file_and_a_wrong_object_are_told_apart` held its file with an exclusive open that only read, and the
  pin still opened it.

Diagnosis of that failure: the test's setup, inferred and not yet confirmed on the runner. Microsoft documents
that `IoSetShareAccessEx` turns an exclusive read into a shared one when the opener is taken to lack write
permission. Backup semantics relax permission checks, and no source found says they relax share modes. In the
same run `a_pinned_object_cannot_be_moved` passed, so the pins' own share mode was enforced. Production code is
unchanged. Both tests that hold a file now ask for write access too, and the failing one first checks that a
plain open is refused, so another failure would tell the setup from the pin.

NOT RUN: the corrected tests on Windows, and `mcp::keys::windows_tests` in an elevated process.
NOT RUN: `cargo xwin clippy`. cargo-xwin is not installed here.

## Open Gaps

1. Run `lane=windows` again on the corrected tests. It covers `goat2-engine-api` only: `goat2-host-ports` is not
   in `WINDOWS_TEST_CRATES`, so its elevated run is by hand.
   Update 2026-12-28: the corrected `goat2-engine-api` test passes in the hosted full run 52300888436, and `goat2-host-ports` joins the
   job in [2026-12-28-windows-ci-host-ports](./2026-12-28-windows-ci-host-ports.md).
2. A side file owned by Administrators is still refused and recorded. An older elevated build that was killed
   leaves one, and so does this build when it is killed before the first tables exist or when another
   program held the file at that moment. This is the likely cause of #7004 (inferred). Accepting that owner
   for a leftover file is a separate security decision.
   Update 2026-12-28: #7257 made that decision and accepts such a file when its entries name this user alone.
3. A machine that already has `mcp-keys.refused` still needs the reset described in the refusal, and logs no
   new detail until then.
4. A side file that is being deleted can answer "access denied", which is still recorded as a refusal.
5. `the_hosts_own_folder_is_reused_and_its_side_files_secured` writes its journal as the process's default
   owner, so it should fail in an elevated process (it would before this change too).
   Update 2026-12-28: it should pass since #7257 (inferred from the code). The first elevated run will show it.
