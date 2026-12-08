# Third-machine launch fold (cross-machine launched children)

## Goal
A thread launched from Machine A onto Machine B folds under its launcher row on every client, including a third
machine (Machine C: another desktop, the phone) that holds both A's and B's cards as remote cards.

## Baseline & Audit Evidence
Baseline `origin/goat2` 4ff50f2b10 (2026-12-08).

- Reported (origin lane, 2026-12-08): on a third machine every A->B launched child sat at the top level; same-machine
  launches folded.
- Inferred from code at 4ff50f2b10: B stores `launched_by.environment_id` = the launching peer's Pen 2 node id
  (`crates/goat2-host-core/src/mcp/remote_dispatch/peer_launch.rs` `origin_peer_env_id`), while every client holds
  A's cards under A's device id (`MachineRef.node_id`, from A's mesh hello; `pen_links` bindings map Pen node ->
  device id). The web sidebar (`apps/web/src/v1/seam/goat2/sidebar/cardShell.ts` `resolveLauncher`) looked up
  `threadKey(launcher, { nodeId: <Pen id> })` and then the raw local id: on A the local fallback hid the bug, on C
  both missed.
- The phone already resolves an unknown id through the shared `@goat2/client` `makeLauncherOwnerIndex`
  (`packages/goat2-client/src/cardSync.ts`), used by `packages/v1/client-runtime/src/goat2/shellMethod.ts`;
  `shellMethod.test.ts` "folds remote threads under the phone's host when their launcher names the host by another
  node id" covers the third-machine case.
- Routing and authorization never read `launched_by.environment_id` across machines: reports, cancel, decisions and
  peer auth use `RemoteOriginBinding::origin_peer_node_id`; `bot/routing.rs` compares it with this machine's device
  id; other readers only test `is_none()`.

## Decisions
- Web resolves a launcher with the shared index (`apps/web/src/host/threadIdentity.ts` `resolveLauncherOwnerNode`,
  cached per published card map). Rules: no id -> child's machine; `goat2-local` -> here; a held machine's id -> that
  machine; any other id -> here when the launcher thread is held here (the web does not know its own host's ids),
  else the one remote machine holding the thread id, else unplaced (two or more holders, or none: fail closed).
  Used by `cardShell` `resolveLauncher` (sidebar fold, background tasks), `matchesThreadParent`,
  `resolveLauncherOwnerKey`, `seam/state/entities.ts`, `inbox/feed.ts`, `threads/botCodingFold.ts`.
- Shared index: an unknown id whose launcher no machine holds is unplaced (`undefined`), never this host (origin
  lane request, 2026-12-08).
- Host stores the TOFU-bound device id for new launches (`bound_origin_environment_id`, falls back to the Pen id
  without a binding), also for the `restore_watchers` backfill, and overlays it when serving older stored cards
  (`Inner::with_fence`, origin lane request, 2026-12-08). Stored cards are not migrated. Pen identity validation and
  `origin_peer_node_id` routing are unchanged.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_3rd_machine_launch_fold | FIX-3RD-MACHINE-LAUNCH-FOLD | web + shared client + host | see PR (2026-12-08) |

## Verification Proofs
On ffb2a511f2 unless noted (2026-12-08):
- `apps/web` `vitest run src/v1/seam/goat2/sidebar/launchFoldThirdMachine.test.ts` before the web fix: 2 failed
  (child left in roots, no background task); after: passes.
- `cargo test -p goat2-host --test remote_dispatch_pen2 remote_launch` with the peer_launch change removed: the new
  test failed (stored the Pen id); with the change: 14 passed, 0 failed.
- `apps/web` vitest over the 115 files that touch the changed modules: 115 files, 821 tests passed.
- `packages/goat2-client` vitest: 13 files, 92 tests passed. `packages/v1/client-runtime` `vp test run src/goat2`:
  65 files, 512 tests passed. `apps/mobile` `src/features/threads`: 166 files passed under vitest, the other 2
  pass under the package runner `vp test run`.
- `pnpm run typecheck` in apps/web, packages/goat2-client, packages/v1/client-runtime, apps/mobile: exit 0.
- `cargo fmt --all -- --check`, `pnpm check:ratchets`, `node scripts/check-discipline.ts`: exit 0.
- `cargo clippy -p goat2-host-core --all-targets -- -D warnings` and
  `cargo clippy -p goat2-host --test remote_dispatch_pen2 -- -D warnings`: exit 0.
- Independent review (Codex gpt-6.1-terra xhigh, one round): no P0/P1; two P2 recorded below.
- NOT RUN: full `cargo test --workspace`, Playwright e2e, a live three-machine check in the packaged app.

## Open Gaps
- P2 (review): a viewer that holds the launcher thread id both locally and on the launcher's machine folds a legacy
  Pen-id child under its local thread (the web keeps its local preference because it does not know its own host ids;
  thread ids are 128-bit random, so this needs copied data). Next step: give the web its host's node and device ids
  and drop the local preference.
- P2 (review): a binding learned after a card was served changes the served lineage without a card refresh, so a
  subscriber keeps the Pen id until the card changes or resets (clients still place it by the unique holder).
  Next step: refresh cards whose stored lineage names a node when its binding is first made.
- A launcher thread id held on two machines, or one no client holds, never folds (by design).

