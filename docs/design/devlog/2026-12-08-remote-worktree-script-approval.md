# Remote approval of worktree setup scripts and Git hooks

## Goal
A person on one machine (for example a laptop linked over Pen 2) creates a worktree thread on another
machine. When that repository has an unapproved `goat.json` setup script or `post-checkout` hook, the
refusal card on the laptop offers Approve & Run with the full SHA-256. Approving it records the approval on
the thread's machine and retries the preparation there. An older host or owner keeps the existing
"Open this thread on its host machine" guidance with no button. Delete thread is offered on the same card
when the connected host forwards delete.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` 4ff50f2b10 (2026-12-08).
- Reported (lane brief, observed live from a laptop to `mbp-hub`): the hook refusal on a remote thread only said
  to open the thread on its host machine.
- Inferred from code at 4ff50f2b10: `approve_worktree_script` had no `machine` field (closed frame), the
  client table marked it unsupported for remote threads (`packages/contracts-rs/src/remoteThreadOps.ts:100`),
  and `apps/web/src/threads/ThreadMode.tsx:1999` nulled Approve and Cancel for any card with a machine.
- Observed red on 4ff50f2b10 plus the new tests: a remote approve frame was refused as a malformed frame, and
  the person got no answer (`remote_thread_view` tests timed out on `frame deadline`); the contract test
  rejected `machine` as `invalid client frame`; the web client sent nothing even with the host flag.
- The owner's fence is unchanged and shared: `crates/goat2-host-core/src/core/actor/preparation.rs:455`
  (refusal run, shown digest, file still hashes to it).

## Decisions
- Lane decision: the trust level is `ControlThreads` plus `ManageThreads` (full, owner-trusted peers only), the same
  gate as delete, archive and worktree removal, because an approval lets repository code run on the owner
  (`crates/goat2-host-peer/src/thread_commands.rs:47`).
- The owner admits only `{threadId, expectedRunId, expectedDigest}` (`crates/goat2-host-peer/src/rpc.rs:629`), keys the receipt
  per peer (`crates/goat2-host-core/src/mcp/remote_dispatch/peer_entry.rs:234`), and runs the same actor fence.
- The sending host forwards it before its own receipt cache (`crates/goat2-host-core/src/core/commands/routing.rs:110`):
  a replay after the owner narrows trust is refused there, as for `remove_worktree`.
- Versioning: mesh capability `ui_thread_control.worktree_scripts/1` (`crates/goat2-host-peer/src/peer.rs:85`), an older
  owner gets `remote_outdated` before anything is sent
  (`crates/goat2-host-core/src/mcp/remote_dispatch/ui_control.rs:93`); `host_status.remoteWorktreeScripts` gates the
  clients (`packages/contracts-rs/src/remoteThreadOps.ts:101`).
- Phones are unchanged: `approve_worktree_script` stays `LocalUiOnly` with or without `machine` (R1-L1b,
  `crates/goat2-host-ws/src/ws/phone.rs:1400`); mobile never offers it, so it needs no change.
- Delete thread on remote refusals (finding P1-4 from the AUDIT-SAME-PEN-UNIFIED-UX scan): offered when the host
  forwards delete (`apps/web/src/threads/ThreadMode.tsx:1250`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_remote_hook_approval` | FIX-REMOTE-HOOK-APPROVAL | contract, peers, host, web | see PR (2026-12-08) |

## Verification Proofs
Pinned paths above are at 42b655bd8a.
- `cargo test -p goat2-host --test remote_thread_view -- remote_approve_worktree_script_requires_trust_and_the_shown_digest
  an_older_owner_gets_the_update_reason_and_no_thread_command remote_remove_worktree` -> 3 passed (red before: 2 failed).
- `cargo test -p goat2-contracts -p goat2-host-peer -p goat2-host-ws` -> 987 passed, 0 failed.
- `cargo clippy -p goat2-contracts -p goat2-host-peer -p goat2-host-core -p goat2-host-ws -p goat2-host --all-targets -- -D warnings`
  -> clean; `cargo fmt --all --check` -> clean.
- `pnpm --filter @goat2/web test` -> 790 files, 5409 passed, 1 skipped (existing `planMode` switch); `pnpm --filter @goat2/web typecheck` -> 0.
- `pnpm check:ratchets`, `node scripts/check-discipline.ts` (0 findings), `python3 scripts/check-layers.py --manifests` -> ok.
- `cargo test -p goat2-host --test remote_thread_view --test remote_panels --test admission` -> 49, 32, 24 passed;
  `cargo test -p goat2-host --test worktree_threads -- approve skip_setup` -> local Approve & Run and Skip pass.
- `cargo test -p goat2-host-core --lib` -> 1351 passed, 1 failed: `mcp::extra_dispatch::tests::pull_request_watch_rate_limit_and_eight_failures`
  (`crates/goat2-host-core/src/mcp/extra_dispatch/tests.rs:797`, failures 0 vs 1). It fails the same way on the base 4ff50f2b10
  run alone, so it predates this branch, which does not touch PR watches.
- Independent review (Codex gpt-6.1-terra xhigh, diff 4ff50f2b10..d02403d600): APPROVE, no findings.
- NOT RUN: `pnpm check:i18n` (no keys added); mobile tests (mobile unchanged); `cargo test --workspace`; Windows post-merge
  run of the host change.

## Open Gaps
- Pre-existing red on base: `pull_request_watch_rate_limit_and_eight_failures` (goat2-host-core), owner of PR watches to fix.
- None known for desktop approval. Phone approval remains a deliberate R1-L1b boundary; changing it needs an owner decision.
