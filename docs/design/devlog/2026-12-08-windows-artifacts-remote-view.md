# Windows: artifacts_render data dir, remote worktree removal, remote workspace files

## Goal
A Windows owner gets the same answers as Unix in three places the Windows post-merge run (goat2
f98ed2aaa4 and its parent 22fff41772, reported 3/3 each) found red: a host starts on an existing data
dir it may not take ownership of, a trusted peer may remove a GOAT-owned worktree on a Windows owner,
and a remote workspace file reads through a thread whose cwd is a Windows path.

## Baseline & Audit Evidence
Baseline `origin/goat2` a94647afc4 (2026-12-08); no relevant change since f98ed2aaa4.

- `crates/goat2-host/tests/remote_thread_view.rs:1946` @ a94647afc4. Observed on the Windows box:
  `not_allowed` "cwd does not belong to the specified thread". The test starts its thread with cwd
  `/tmp` and asks for `/tmp`; `validate_peer_card_cwd` (`crates/goat2-host-ports/src/ws/remote_panel/validate.rs:123`)
  refuses a cwd that is not absolute, and `/tmp` has no drive on Windows. Test assumption.
- `crates/goat2-host/tests/remote_thread_view.rs:1208` @ a94647afc4. Observed on the Windows box:
  `remote_outdated` "Update GOAT 2 on ..." where `not_allowed` was expected. The caller checks the owner's
  `ui_thread_control.remove_worktree/1` capability before sending (`crates/goat2-host-core/src/mcp/remote_dispatch/ui_control.rs:97`),
  and `crates/goat2-host-peer/src/peer.rs:267` advertised it only `#[cfg(unix)]`, with a comment that the owner
  checked managed-record identity only on Unix. #4391 (264fb3af04) added the Windows identity (volume serial and
  file index, `crates/goat2-host-core/src/worktree/managed_record.rs:74`), so the gate was stale. Product bug: a
  Windows owner told every caller to update GOAT 2, which could never help.
- `crates/goat2-host/tests/artifacts_render.rs:59` @ a94647afc4. Did not reproduce on the Windows box from an
  unsandboxed shell (observed: serial 3/3 and parallel 5x 3/3). Observed there: the user's temp folder grants the
  Codex sandbox accounts Modify (no WRITE_OWNER). Inferred: a sandboxed test run makes its temp data dir as a sandbox
  account; `prepare_data_dir` (`crates/goat2-host-kit/src/data_dir.rs:41`) sees foreign writers and calls
  `Pinned::open`, which asked for WRITE_OWNER and failed with access denied (os error 5) before `make_exact`. A
  sandboxed reproduction could not run (its command approvals do not reach the dispatching thread).

## Decisions
- `Pinned::open` (`crates/goat2-engine-api/src/owner_acl.rs`) falls back to READ + WRITE_DAC when WRITE_OWNER is
  refused; `make_exact` keeps the owner and sets only the protected DACL when this user already owns the object,
  and still refuses (access denied) when it does not and cannot take ownership. The descriptor is read back
  as exact either way.
- `MESH_CAP_UI_REMOVE_WORKTREE` is advertised on `cfg(any(unix, windows))`, the platforms whose owner verifies
  folder identity.
  Review r1 (Terra xhigh) raised a P1: Windows has no open-handle scan (`crates/goat2-host-worktree/src/worktree/handles.rs:94`),
  so a clean checkout is removed without a holder check. Lane decision: not a blocker for this gate. A person at a
  Windows owner already removes worktrees through the same `removal.rs` flow with the same scan, so the remote
  capability gives a trusted peer the local answer; the removal renames the folder first, which Windows refuses while
  a file inside is open without delete sharing; and the write-after-the-tree-check window exists on Unix for any
  process that opens a file after the lsof scan. A Windows holder check is an open gap below.
- The large-range test uses its own temp workspace as the thread's cwd.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_windows_artifacts_remote_view | lane WIN-ARV | the three fixes | 4f8cdb320e before rebase (2026-12-08) |

## Verification Proofs
- Linux, a94647afc4 plus the test and capability edits: `cargo test -p goat2-host --test artifacts_render --test remote_thread_view`
  -> 3 passed 1 ignored; 49 passed.
- Windows, a94647afc4: remote_thread_view large-range 0/1 (cwd refusal), remove-worktree 0/1 (`remote_outdated`);
  goat2-host-kit data_dir 2/2, goat2-engine-api owner_acl 7/7.
- Windows, a94647afc4 plus only the two new tests: `an_owned_folder_without_write_owner_is_made_exact` and
  `an_owned_data_dir_without_write_owner_is_made_private_on_windows` fail with os error 5 (access denied).
- Windows, c86a1727d2: owner_acl 8/8, data_dir 3/3, goat2-host-peer remote_remove_worktree 1/1, remote_thread_view
  49/49, artifacts_render 3 passed 1 ignored (needs Chrome); the two fixed cases 3/3 each.
- Windows, 4f8cdb320e: owner_acl 8/8; `cargo clippy -p goat2-engine-api -p goat2-host-kit -p goat2-host-peer --all-targets -- -D warnings` clean
  (two Unix-only test items in goat2-engine-api were already flagged on the base; now `cfg(unix)`).
- Linux, c86a1727d2: `cargo clippy -p goat2-engine-api -p goat2-host-kit -p goat2-host-peer -p goat2-host --all-targets -- -D warnings` clean;
  `cargo test -p goat2-engine-api -p goat2-host-kit -p goat2-host-peer` green; artifacts_render 3 passed 1 ignored,
  remote_thread_view 49/49; `pnpm check:ratchets` exit 0.
- Review: Terra xhigh r1 CHANGES (P1 Windows holder scan, P3 test precondition), r2 APPROVE at 93c7f5ab2e.
- NOT RUN: the artifacts_render suite inside a Codex Windows sandbox (approvals of a sandboxed child do not reach the
  dispatching thread); the ignored real-browser artifacts test.

## Open Gaps
- The artifacts_render red was not reproduced in its original (sandboxed) setting; the new Windows unit tests
  reproduce the inferred mechanism.
- Windows has no open-handle scan for worktree removal (local and remote): a dirty checkout is always kept, and a
  clean one is removed without a holder check. Next step: a Restart Manager (`RmGetList`) holder scan in
  `crates/goat2-host-worktree/src/worktree/handles.rs`.
