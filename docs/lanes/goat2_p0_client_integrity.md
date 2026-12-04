# Lane goat2_p0_client_integrity

GOAT 1 catchup rows checked on GOAT 2 (TS only: `apps/web` without bot files, `apps/mobile`, `packages/v1/client-runtime`).
Class C2, light check. Each row is proven on GOAT 2 with a failing test first, or recorded N/A with file:line evidence.
Rows are listed in the order the lane works them (rows outside the bot coordinator's paths first).

| Row | Source | Verdict | Evidence |
|---|---|---|---|
| R1 | `docs/prd/catchup/P0.md:42` P0-03.1, GOAT 1 #3302 | FIXED, LANDED goat2 `83298b56dfe` | see R1 |
| R2 | `docs/prd/catchup/P0.md:29` P0-02.1, GOAT 1 #3585 | N/A | see R2 |
| R3 | `docs/prd/catchup/P0.md:30` P0-02.2, GOAT 1 #3633 | FIXED on mobile, LANDED goat2 `13ba2b11709`; web N/A | see R3 |
| R4 | `docs/backlog/P1.md:116` composer banners: goal, interrupt, start hold | TS part FIXED, LANDED goat2 `6d0c6dd1f85`; goal feed, start hold and Stop hold state need host + contract work | see R4 |
| R5 | `docs/prd/catchup/P1.md:61` P1-04.3 desktop updater UX | FIXED (4 items), LANDED goat2 `b04e0e5d841` | see R5 |
| R6 | `docs/prd/catchup/P1.md:62` P1-04.4 item 4 | Already on GOAT 2 / N/A | see R6 |

## R1 · chat markdown `data-alert="constructor"` crash (P0-03.1)

Defect present on GOAT 2 at `18f046018`. The chat sanitizer kept any `dataAlert` value
(`apps/web/src/v1/packages/shared/src/markdownPipeline.ts:245`, the byte-identical v1 lift), and
`ChatMarkdown.tsx:834-835` looked the value up in a plain object
(`apps/web/src/v1/components/chat/markdownAlertPresentations.ts:10`). Raw HTML
`<blockquote data-alert="constructor">` resolved to `Object`, and React threw "Element type is invalid … Check the render
method of `MarkdownBlockquote`". A second path skips the sanitizer: `parseRawHtml={false}` with `extraRemarkPlugins`
(user messages, `TimelineUserMessageRow.tsx:982-983`).

Fix, two layers:

- The seam sanitizer (`apps/web/src/v1/seam/packages/shared/src/markdownPipeline.ts`, fourth delta) keeps `dataAlert`
  only for the six kinds ChatMarkdown presents: note, tip, important, warning, caution, insight.
- `markdownAlertPresentations.ts` exports a null-prototype table, so a lookup by any other key finds nothing. Recorded
  as `adapted:` in `scripts/v1-lift.d/markdown.txt` and in `docs/PROVENANCE.md`.

Test `apps/web/src/v1/seam/components/chat/ChatMarkdownAlerts.test.tsx`: red before the fix (5 of 7 failing on the
sanitized path with the crash above, then 3 more on the unsanitized path), 11/11 green after.

## R2 · mobile DB migration and orphaned empty DB (P0-02.1)

N/A on GOAT 2. GOAT 1 #3585 describes iOS installs that ran the pre-#3582 build, whose un-awaited move left an empty
`goat-client.db` over the kept `t3code-client.db`; recovery was for those existing installs.

- GOAT 2 never ran that build. Its migration is the post-#3582 code, byte-identical to GOAT 1 `916b5ccc1b2`
  (`apps/mobile/src/persistence/mobile-database-migration.ts:51` awaits `temporary.move(target)` and `:53` drops the
  publishing record before `:56` opens `goat-client.db`). The ordering is pinned by
  `apps/mobile/src/persistence/mobile-database-migration.test.ts:139-163` (`move`, `delete publishing`, then
  `open:goat-client.db`); 14/14 green on 2026-12-04.
- GOAT 2 mobile cannot inherit a GOAT 1 SQLite folder: it ships as `si.goat.goat2.mobile` (`.dev`, `.preview`)
  (`packages/v1/shared/src/mobileAppIdentity.ts:24-39`, used by `apps/mobile/app.config.ts:12`), while GOAT 1 ships as
  `si.goat.mobile` (`packages/shared/src/mobileAppIdentity.ts:24-39` @ `916b5ccc1b2`). Different bundle ids and
  Android packages get separate app containers, so no GOAT 2 install holds a GOAT 1 `t3code-client.db` with an empty
  `goat-client.db` beside it.

## R3 · Hub removal and Change hub drop the machines behind the hub (P0-02.2)

Defect present on GOAT 2 mobile; N/A on GOAT 2 web.

- Mobile runs GOAT 1's connection layer (`apps/mobile/src/connection/runtime.ts:617` `Connection.layerWithOptions`),
  which starts `watchRemovedHubProxyRoutes`. When a hub leaves the registry it drops every route through it
  (`packages/v1/client-runtime/src/connection/hubProxyDiscovery.ts`), the registry forgets an environment whose last
  route went (`registry.ts` `removeRoute` -> `removeLocked`), and that clears the thread outbox and composer drafts
  for it (`apps/mobile/src/connection/environment-owned-data-cleanup.ts:32-33`). The Remove dialog only said
  "Forget <hub> and its cached threads on this device" (`apps/mobile/src/state/use-remote-environment-registry.ts`),
  and Change hub removed the old hub right after pairing with no question (`connectHubIntent.ts` `finishHubPairing`).
- Fix: `environmentsReachableOnlyThroughHub` (client-runtime `hubProxyDiscovery.ts`, the same route test the watcher
  uses) feeds `hubDependentsNotice` (`apps/mobile/src/state/hub-dependents.ts`). The Remove dialog adds "Studio and Lab
  are reached only through Home hub, so they go too, with their drafts and unsent messages." Change hub asks
  "Remove <old hub>?" with "Keep <old hub>" before removing an old hub that machines depend on
  (`apps/mobile/src/features/connection/confirmHubRemoval.ts`, `finishHubPairing` `confirmRemoval`); declining keeps it
  saved. A hub nothing depends on keeps the old wording and is removed without a question, as before.
  The removal also stops when the pairing attempt ended while the question was open (`finishHubPairing` `isCurrent`,
  light check round 1 P1).
- Tests, red before the fix: `use-remote-environment-registry.removal.test.tsx` (dialog names Studio and Lab, not Laptop
  which has a direct route), `connectHubIntent.test.ts` "keeps the old hub when the person declines removing it",
  `ConnectionsNewRouteScreen.test.tsx` "asks before removing an old hub …" (also red with only the screen wiring
  removed). `connectHubIntent.test.ts` "does not remove the old hub when the pairing attempt ended while the question was
  open" (red before the guard). Helper test in `hubProxyDiscovery.test.ts`. No edit under `apps/mobile/src/connection/**`
  (goat2_mobile_1hop_s2d); the fix only reads `environmentCatalog.catalogValueAtom`.
- Web N/A: GOAT 2 web's connection catalog is a seam over its own host (`apps/web/src/v1/seam/connection/catalog.ts:6`);
  `apps/web/src` has no hub removal UI, no `ConnectionEnvironmentsSection` and no `watchRemovedHubProxyRoutes`
  (`rg` 2026-12-04, translations only).
- Not changed: keeping a machine's drafts when the new hub reaches it too. The new hub's routes arrive by discovery after
  pairing, so a machine both hubs reach may still be listed and removed if the person confirms right away.

## R4 · composer banners: goal, interrupt and start hold (backlog P1:116)

Split by what GOAT 2 can show today.

- **Fixed in this lane (TS):** an admitted start (`input.accepted startsRun`) that waits for its `run.started` after
  an interrupted run ends, or that a checkpoint restores (`Fold.startingInputIds`), was projected as a queued run with
  `queueHeld: true` (`packages/v1/client-runtime/src/goat2/threadProjection.ts:1495` set it on every queued run
  whenever no run was active). `queueHeld` is the Stop hold: the phone reads it as `queueWorkflow.isHeld`
  (`apps/mobile/src/state/use-thread-composer-state.ts:403-409`) and offers Resume for a thread the host is about to
  start. The host admits a start only with no Stop hold (`crates/goat2-contracts/src/log.rs:615-620`), so a queued
  run whose input is still an admitted start no longer carries the marker; a start the host withdraws
  (`input.changed startsRun: false`) and ordinary queued inputs keep it. Test
  `threadProjection.test.ts` "never marks an admitted start as a Stop-held queue, live or replayed from a checkpoint":
  red before (`expected true to be undefined`), green after.
- **Needs host and contract work (outside this TS lane):** the provider goal feed and the start hold banner read
  `card.goal` and `card.startHold` (`apps/web/src/v1/seam/goat2/composer/threadComposerBanners.ts:598-640`), which
  no host contract carries (`crates/goat2-contracts/src/card.rs`, `log.rs`); an unowned Codex turn fails the run
  instead of producing a start hold (`crates/goat2-host-core/src/core/actor.rs:6094`). The real Stop hold is host
  state (`crates/goat2-host-core/src/core/mod.rs:2457`) that no log line or card field carries, so neither client can
  tell a Stop-held queue from a queue waiting for a run slot after `startsRun: false`; an in-flight Stop sent from
  another device is not on the wire either. These need a contract-first slice and host lanes.

## R5 · desktop updater UX (P1-04.3)

FIXED, LANDED goat2 `b04e0e5d841` (built stacked on `goat2_update_auto` @ `aee0f18ef9e` with the coordinator's OK, rebased onto goat2 after it landed as `e35f2c94d`). GOAT 1 never shipped
this UX (PRs #3989, #3991, #3992 and #3993 were closed unmerged), so each item was proven missing on GOAT 2 first:

1. Manual check feedback (#3989): the app menu's "Check for Updates…" ran a check and threw the result away
   (`apps/desktop/src/main.ts:1666-1669` before the fix); only Settings › About showed it. Now
   `apps/desktop/src/updates/menuUpdateCheck.ts` answers with GOAT 1's native dialogs (up to date, available with
   Download, downloading, ready with Restart, install failed, check failed, unavailable) lifted from
   `DesktopApplicationMenu.ts:68-162` @ `916b5ccc1b2`, plus "already checking". Test `menuUpdateCheck.test.ts` (8).
2. Release notes (#3991): the update state carried notes (`apps/web/src/env.d.ts:72-73`) but nothing rendered them.
   Settings › About now shows "What's changed" under the Updates row, lifted from GOAT 1's
   `SidebarUpdateReleaseNotes.tsx`, with cut-off changes and releases counted (EN/KO). Test
   `AboutSettingsScreen.test.tsx` "shows what changed in an offered update".
3. Awaiting-workspace confirmation (#3992): startup deleted an applied update's install record before any window opened
   (`updateInstallRecord.ts` `readNotAppliedInstallVersion`), so a blank window left no trace. The record now moves to
   `phase: "awaiting-workspace"` and stays until the web workspace mounts and confirms over trusted IPC
   (`goat2:update-confirm-workspace`, preload `confirmUpdateWorkspace`, `apps/web/src/desktop/ConfirmUpdateWorkspace.tsx`
   in `App.tsx`); record writes, removals and confirmations run one at a time, and a late confirmation never removes the
   next install's record. Tests `FileUpdateStorage.test.ts` (3 new, 1 changed), `DesktopUpdaterIpc.test.ts`,
   `preload.updates.test.ts`, `ConfirmUpdateWorkspace.test.tsx`.
4. Install failure diagnostics (#3993): a failed install left the state at `downloaded` with the raw error appended, so
   About still read "ready to install". `EACCES`/`EPERM` and `EROFS` now become guidance (`updateFailures.ts`
   `installFailureMessage`); About says "Could not install update vX", offers "Retry install" and links the version's
   release page `https://github.com/goat-si/goat2-releases/releases/tag/goat2-v<version>` (the tag format of
   `.github/workflows/goat2-release.yml`), also after a failed download. Tests `DesktopUpdates.test.ts` (4 new),
   `desktopUpdates.test.ts` (3 new), `AboutSettingsScreen.test.tsx` manual download.

Every test above was red before its fix. Gates on the rebased branch: `pnpm -r typecheck`, `pnpm check:ratchets`,
desktop suite 817 tests (812 pass, 0 fail, 5 skipped), full apps/web unit suite 3,500 of 3,504 tests with 4 failures in
`ShortcutsSettingsScreen.test.tsx` and `checkpointRollback.guards.test.tsx` at load average ~12 on 4 cores; neither file
is touched, both pass 17/17 alone. Light check: terra round 1 found one P1 (the workspace confirmation sat outside the
screen's error boundary), fixed red-first with `ConfirmUpdateWorkspace.app.test.tsx`; round 2 APPROVE.

## R6 · mobile tail, anchoring, Pen batching, Swift self-capture (P1-04.4 item 4)

Already on GOAT 2 or N/A; no red test is possible.

- Bottom 3-turn tail (GOAT 1 #4047): `crates/goat2-contracts/src/limits.rs:132-134` (`COMPACT_REPLAY_MAX_TURNS = 3`,
  128 KiB) requested by `packages/v1/client-runtime/src/goat2/threadMethod.ts:1082` (`compactWindow`), landed in
  `07f89a866`.
- Zero-jump anchoring (#4047): size buckets in `resolveThreadFeedItemType`
  (`apps/mobile/src/features/threads/thread-feed-landing.ts:157`), `maintainScrollAtEndThreshold` infinite while
  settling (`ThreadFeed.tsx:3324`), load-earlier live-follow exit (`useThreadFeedHistoryAndEndPin.ts:125`),
  projected-entry cache keyed on `row.item` (`apps/mobile/src/lib/threadFeedProjectedCache.ts:19-25`), same commit.
- Pen socket event batching (#4052): GOAT 2's Pen module is `apps/mobile/modules/goat-pen`, which coalesces inbound
  frames (2 ms, 64 frames, 256 KiB) on iOS (`ios/GoatPenModule.swift:94-96`, `:771-777`) and Android
  (`GoatPenModule.kt:65-72`, `:690-712`) into `onSocketMessages` (`index.ts:762`).
- Swift self-capture and Metro release export (#4050): both edits target `modules/goat-pen-socket` and a Metro
  `getTransformOptions` block; GOAT 2 has neither (`apps/mobile/modules` lists no `goat-pen-socket`,
  `apps/mobile/metro.config.js` has no `inlineRequires` block).
- Rerun 2026-12-04: `thread-feed-landing.test.ts`, `thread-feed-live-follow.test.ts`, `threadActivityCache.test.ts`,
  `modules/goat-pen/index.test.ts` 4 files, 62 tests green.
