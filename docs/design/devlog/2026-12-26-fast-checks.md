# Restore the full-access fixtures and host-core line budget

On `goat/35dd59a6`, two unquoted fixtures now set the optional field explicitly.
Moving remote UI request checks and reply conversion into the existing ports layer
reclaims 852 production lines while keeping the 88,000 ceiling.

## Both fast checks failed on 9c4a181538

- `cargo test -p goat2-host-mcp-dispatch --lib full_access_app_tests` exited 101.
  Rust reported E0063 at `crates/goat2-host-mcp-dispatch/src/cua/desk/full_access_app_tests.rs:113`
  and `:597` for `NewInput` and `InputAccepted`.
- `node scripts/check-ratchets.ts` failed only on `host-core-src-lines` at 88,199.
  The counter in `scripts/lib/ratchet-part-hot-w4.ts:192-198` excludes test code.

## What changed and how to verify it

- `07bce3c3f9` supplies `quoted_message: None` in both fixtures.
  `crates/goat2-host-mcp-dispatch/src/cua/desk/remote_launch_person_turn_tests.rs:7,935`
  includes the file under a different module name. The file-name filter only checks
  compilation. `cargo test -p goat2-host-mcp-dispatch --lib remote_launch_person_turn`
  ran all 15 tests successfully, including the 11 from the included file.
- `66d3d47fae` moves synchronous frame handling into
  `crates/goat2-host-ports/src/mcp/remote_dispatch/panel_frames.rs:84` and
  `thread_frames.rs:97`. The original host entry points still own identity checks,
  stream closure, authority checks, deadlines, attachment forwarding and file reads.
  No manifest, protocol or policy changes. The production counter measured 87,347.
  `node scripts/check-discipline.ts origin/goat2 HEAD` reported zero findings.
- The new panel tests cover dry-run timeouts, ambiguous writes, malformed results
  and the accepted rerun count. The original bad-frame and artifact integrity tests
  follow their helpers. On the extraction, the remote dispatch filter ran 18 tests
  with no failures. The full ratchet check returned zero failures at 87,347/88,000
  (`LOWERABLE`), leaving 653 lines of room.
- Clippy reported `result_large_err` at the nine new synchronous functions that
  return the shared 128-byte `CommandError`. They pass the same type directly to
  the host handler, following `crates/goat2-host-ports/src/core/queue_revision.rs:163`
  at `9c4a181538`. Each exception names this specific lint and its reason.
  The PR records the final checked revision and local gate results.

NOT RUN: release builds and post-merge cross-platform checks. This lane ends at PR creation.
