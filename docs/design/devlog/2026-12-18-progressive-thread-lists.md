# 2026-12-18 Progressive thread lists (host, desktop, mobile)

Owner ask: list screens load a little at a time. A collapsed group shows only its count, expanding loads 25,
"Load more" adds 25, and the same causes are checked on desktop too.

## Measured problem

- Owner's fleet: 21 machines (19 online), 8,432 thread rows, one launch group with 1,344 launched threads.
- iPhone 15 Pro Max: taps took 6.6-14 s, the Library tab froze for more than 30 s, and foreground RAM grew 2.5 MB/s
  (329 Hermes young-GC samples in 6 s).

## Root causes (file:line on base 63f13bd116)

- Host: project paging (`crates/goat2-host-ws/src/ws/project_pages.rs`) hides only ordinary project roots.
  `ordinary()` rejects any card with `launched_by`, so every launched thread of every machine went to every client.
  Parent `children` counts cover subagents (`parent`), not launched threads, so a client had no count without the cards.
- Desktop: `apps/web/src/app/workspaceParts.tsx:25,36` scan every card per publish. `apps/web/src/host/cardSelectors.ts`
  `getCardIndex` rebuilds the worker index per publish. `apps/web/src/sidebar/sidebarPartitionCache.ts` gives up on
  its incremental pass for any launch-family row.
- Mobile: `packages/client-runtime/src/state/threadShell.ts` `quietThreadShellsAtom` rebuilds a map of every row per
  update. `apps/mobile/src/features/threads/useThreadListV2.ts` folds twice per render and sets state during render.

## Contract (commit 6ba8575cb2)

- Capability `launch_pages/1` (phone hello) and `host_status.launchPages`.
- `subscribe_cards.projectPage` `{kind: "initial", launchChildren: true}` keeps each launcher's 10 newest quiet
  launched threads and sends a `card_page` entry with `parentThreadId` counting the rest.
- `{kind: "children", parentThreadId, nodeId?, before}` reads 25 more.
- Clients send neither to a host without the capability. Without the opt-in the frames are unchanged.
- `packages/goat2-client/src/projectPages.ts`: `launchPage()` and `nextChildren()`, tested in `projectPages.test.ts`.

## Decisions

- Desktop sends no `known` hints: the host refuses `projectPage` together with `options.known`
  (`crates/goat2-host-ws/src/ws/connection/dispatch.rs:39`), and desktop sends `projectPage` whenever it has no cursor.

## What changed

- Host (`crates/goat2-host-ws/src/ws/project_pages.rs`, `cards_remote.rs`, `connection/dispatch.rs`,
  `feeds_status.rs`, `phone_live_view.rs`):
  - With `launchChildren`, each launcher keeps its 10 newest quiet launched threads, and the rest are counted in a
    `card_page` entry with `parentThreadId`. A `children` read pages 25 at a time with a scoped cursor.
  - A hidden thread that stops being quiet goes out live. Remote machines get their own hidden sets.
  - The host advertises `launch_pages/1` and `host_status.launchPages`.
- Host mesh (`crates/goat2-host-mesh/src/remote_links.rs`): `REMOTE_CARDS_CAP` drops from 5,000 to 1,500.
  - Startup still restores the whole cached set, and the hub's cap trims it with its truncation tracking.
  - The mirror already trims the SQLite cache to the same cap (`remote_card_mirror.rs`), so a restore holds at most
    1,500 cards per machine after the first sync.
- Shared client (`packages/goat2-client`):
  - The pager gains `launchPage`/`nextChildren`.
  - Desktop sends `set_push` when the host serves push and handles `cards_changed` and delta cursors.
  - Desktop opts into launch pages only after `host_status.launchPages`.
  - The shell reducer keeps unchanged snapshots and arrays.
- Desktop (`apps/web`):
  - Running-thread checks use a revision-driven count instead of scanning every card.
  - The worker index updates only the parents whose children changed.
  - The sidebar's incremental pass now covers launch families whose links and signature lines are unchanged. A
    streaming launched thread no longer rebuilds every shell.
  - An unchanged launch-summary map keeps its identity, which keeps the list's `extraData` stable.
  - Launch groups count the host's unsent threads, and "+N more" reads the next host page once loaded threads run
    short. Page sizes stay as they were (short list, then 50).
  - Dot counts are cached per summary. `pagesShown` and the project cache are bounded.
- Mobile (`apps/mobile`, `packages/client-runtime`):
  - `quietThreadShellsAtom`/`threadShellsAtom` reuse whole environments and rows by position. One changed row in an
    8,000-row environment no longer builds a whole-environment map.
  - `useThreadListV2` memoizes the excluded-keys fold and moves the priority update into an effect.
  - Launch groups open with 25 rows and "more" adds 25, first from loaded threads, then `nextChildren`. Collapsing
    frees the extra rows, and counts include the host's unsent threads.
  - The phone opts in only when its hello lists `launch_pages/1`.
  - Library reads quiet shells through one cached pass instead of a scan per project on every streaming tick.
  - The thread inbox no longer serializes thread arrays to detect changes.

## Decisions

- Desktop keeps its existing launch-group page sizes (5, then 50). The owner's 25-row request was about the mobile
  list, and the repository keeps desktop control behaviour unless asked.
- Launched threads the host holds back are only quiet ones (idle or failed, nothing waiting on anyone), so group dots
  and attention counts stay exact. Only the total includes unsent threads.
- When a hidden thread is revealed live, its group's total counts it twice until the next page read. Project pages
  already behave this way.

## Verification (this worktree)

- `cargo test -p goat2-host-ws project_pages`: 15 passed.
- `cargo test -p goat2-host-ws --test wire_budget`: 6 passed.
- `cargo test -p goat2-host-mesh remote_links`: 13 passed.
- `cargo test -p goat2-host-mesh control_plane`: 31 passed, three times in a row.
- `cargo clippy -p goat2-host-ws -p goat2-host-mesh -p goat2-contracts --all-targets -- -D warnings` and
  `cargo fmt --check`: clean.
- `cargo test -p goat2-host-mesh` (whole crate): one Raft control-plane test failed per run under load, a different
  test each time. Those tests do not touch remote cards, and the module passes on its own.
- `packages/goat2-client` vitest: 2,610 passed.
- `apps/web` vitest: sidebar 347 passed; host, desktop and app 884 passed.
- `packages/client-runtime` vitest: 5,087 passed.
- `apps/mobile` threads, home and workspace: 1,713 passed.
- Typechecks for web, client, client-runtime and mobile: clean.
- `pnpm lint:oxlint`, `node scripts/check-discipline.ts` (0 findings) and `git diff --check`: clean.
- NOT RUN: iOS Simulator and web screenshots (the coordinator captures them). Load test on real hardware.

## Review round 1 (gpt-6.3-astra, high, on 1f02eec8e8): 1 P0, 8 P1, all fixed

- P0: desktop sent `launchChildren` on reconnect before that connection's host advertised it. Each connection now
  learns launch pages from its own `host_status`. A refusal (`bad_frame`) falls back for the rest of that
  connection, and the earlier cards subscription is ended (`packages/goat2-client/src/hostClient/connection.ts`).
- P1 unreachable children: the host hides only threads a client folds:
  - a plain launch, not a delegated task, not organized and not unread;
  - launched by a launcher on the same machine (`environmentId` null) that is held and not archived
    (`folded_launcher` in `project_pages.rs`).
- P1 unread cap and P1 hidden rows above the cursor: any change to a hidden launched thread now sends it live, locally
  and for remote machines.
- P1 restore: the keyset restore is reverted (see above). Restoring only the newest cards lost the older ones for good,
  because the link resumes from the saved cursor.
- P1 stalled settled paging: `ProjectCardPager.getSnapshot()` holds only project and search pages again. Launch pages
  have `getLaunchSnapshot()`, so no project reader pages them.
- P1 stale fold on unpin: the incremental sidebar pass treats any linked card as a family change.
- P1 phone search: a transport whose launchers hold back threads searches titles unscoped.
- P1 expansion showing 10: opening a mobile group with fewer than 25 threads reads a launch page.
- Each fix has a test that fails on the reviewed code.

## Review round 2 (same reviewer, on 78cb094b06): 0 P0, 3 P1, fixed (no third round, per AGENTS.md)

- P1 settled launcher: clients keep a finished thread that is not settled out of a settled launcher's group
  (`packages/shared/src/threadLaunchState.ts` `staysFoldedUnderLauncher`). The host now hides it only
  when the launcher is not settled or the thread is settled too (`folds_under`).
- P1 launcher archived, settled or removed after the answer: the hidden set keeps its launched threads by launcher.
  Such a change releases them, and the feed sends them live (local: `release_launched` in `cards_feed.rs`;
  remote: `cards_remote.rs`).
- P1 desktop search with only launch pages: the sidebar passes the pager whenever launchers hold back threads, and
  that title read is unscoped (`usePagedThreadSearch` `titleUnscoped`).
- Each fix has a test that fails on the reviewed code: `a_settled_launcher_keeps_its_unsettled_launched_threads`,
  `an_archived_local_launcher_sends_its_hidden_launched_threads`,
  `a_removed_remote_launcher_sends_its_hidden_launched_threads`, and "reads titles from the host when only launched
  threads are held back".
- P2, open: a mobile group already open from a saved or route expansion lists its loaded threads (10 or more) until
  "more". Only a group opened by a tap reads the first page at once.

## Final verification (HEAD of the pull request)

- `cargo test -p goat2-host-ws`: 524 passed and 1 ignored. Its integration binaries pass, including
  `--test wire_budget` (6 passed).
- `cargo test -p goat2-host-mesh remote_links`: 12 passed.
- `cargo test -p goat2-contracts`: passed.
- `cargo clippy -p goat2-host-ws -p goat2-host-mesh -p goat2-contracts --all-targets -- -D warnings` and
  `cargo fmt --check`: clean.
- Vitest:
  - `packages/goat2-client`: 2,613 passed.
  - `apps/web` sidebar, host, desktop and app: 1,233 passed.
  - `packages/client-runtime`: 5,087 passed.
  - `apps/mobile` threads, home and workspace: 1,716 passed.
- Typechecks for web, client, client-runtime and mobile: clean.
- `pnpm lint:oxlint`, `pnpm check:ratchets` (no regressions), `node scripts/check-discipline.ts`
  (0 findings) and `git diff --check`: clean.
- NOT RUN: iOS Simulator and web screenshots (the coordinator captures them), real-device timing of this build, and
  the full `cargo test -p goat2-host-mesh`. In this worktree that run failed one Raft control-plane test per run
  under load, a different one each time. The control-plane tests do not reference the remote-card code, and their module
  passed three runs alone.
