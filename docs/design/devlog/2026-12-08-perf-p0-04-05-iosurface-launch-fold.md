# PERF-P0-04 / PERF-P0-05: macOS IOSurfaces and folded launch renders

## Goal

Two owner backlog rows (docs/backlog/P0.md, "Performance (PRD Part 11, owner 2026-12-05)"), lane R4-PERF-IOSURFACE:

- PERF-P0-04: find what holds the GPU process's IOSurfaces on the macOS threads screen (83 measured, target < 20) and
  remove what can go without changing how the screen looks.
- PERF-P0-05: a routine card frame of a launched thread folded under its launcher costs the client 0 renders.

## Baseline & Audit Evidence

Baseline `origin/goat2` 124cbe6f24. Measured on an Apple M5 Pro (15 logical CPUs), macOS 27.0 (26A5378n), a lane machine
without other load.

Observed, PERF-P0-05 (`apps/web/src/v1/seam/goat2/perf/threadsScreenRenders.browser.test.tsx`, 140 cards, 11 running):

- A folded launched thread's routine card frame (`contextUsage`, `updatedAt`, seqs) cost 1 commit and 32 renders, all
  from `ThreadSidebarCards` handing the list a new cards map. The sidebar draws none of those fields for a folded thread,
  and its quiet rule (`apps/web/src/threads/quietCards.ts`) held only a running thread's streaming fields, never
  `contextUsage`.
- The real-host proof in docs/lanes/goat2_mac_measure.md left 4 renders (PreviewSessionStack, its surface, its cards,
  AgentScreenCardsToggle). `createActiveProjection` (`useComputerUseSessions.ts`) put each active card object into its
  change inputs, so every routine frame of a running local thread made a new projection.
- The web client never sends `subscribe_cards.options.foldLaunched` and does not handle `launch_fold`. Turning the host
  fold on needs the open-group set (`set_cards_open`) and the summaries wired. Not done here (Open Gaps).

Observed, PERF-P0-04, GPU process IOSurface regions (`vmmap -summary -wide <gpu pid>`, the IOSurface row's region count,
the pid from CDP `SystemInfo.getProcessInfo`). Chrome 157 headless with `--enable-gpu --use-angle=metal`
(`gpu_compositing: enabled`), 1440 × 900. Read while the page appends text every animation frame, after 120 frames, each
sample in a fresh browser:

| Page | IOSurface regions |
|---|---:|
| blank page | 25 (25/26/25) |
| one streaming text block | 30 (31/30/29) |
| same, plus 10 / 30 `will-change: transform` boxes | 30 / 30 |
| same, plus one `backdrop-filter` panel | 27 |
| vitest browser runner page, App mounted but hidden | 21 |
| threads screen (the surfaces test's world, open running thread streaming) | 83 (as in goat2_mac_measure.md) |

The < 20 target is below what Chromium maps for a blank page. Attribution on the threads screen, one CSS change each
(single runs unless noted):

| Change | Regions |
|---|---:|
| none | 83 |
| sidebar list hidden | 50 |
| timeline hidden | 60 |
| every opacity forced to 1 | 63 |
| only the sidebar row cards at opacity 1 | 63 |
| filters, backdrop filters, shadows, clips, masks, opacity off | 64 |
| sidebar animations off | 72 |
| every animation and transition off | 73 |
| border radius off | 75 |
| overflow hidden everywhere | 77 |
| box shadows off / filters off | 83 / 83 |

The five sidebar rows that recede while working (`opacity-70` on the whole row, v1
`apps/web/src/components/sidebar/SidebarThreadRow.tsx` @ 916b5ccc1b2) each contain the rotating spinner. Opacity over a
composited animation makes the compositor draw each row offscreen every frame: 20 regions.

Delegated research (Codex gpt-6.1-terra xhigh, read-only) on the Electron shell (`apps/desktop/src`): the 83 came from a
fresh headless Chrome, so no desktop-shell change can explain or fix that number. Hidden tabs are hibernated after 240 s
idle (`Goat2BrowserHost.tsx`, `browserWarmSet.ts`). The mini HUD and the permission helper are created on demand and
destroyed afterwards. No desktop change was made.

## Decisions

- PERF-P0-05, client side: `ThreadSidebarList` publishes the store keys of the launched threads it folds out of sight (in
  no open group on a drawn path; none while searching) through `SidebarFoldedKeysContext`. For those keys
  `useSidebarCards` holds a running thread's frame that moves only the host fold's `ROUTINE_CARD_FIELDS` (the streaming
  fields plus `contextUsage`), keeping v1's first-answer and status rules. A key that leaves the set (its group opened)
  takes the live cards at once. Visible rows keep today's rule, so the other perf tests' `contextUsage` stimulus still
  measures a visible change.
- PERF-P0-05, preview sessions: the projection's change inputs are the fields its readers use (id, title, run, archive,
  fence, machine) and the views; a routine frame keeps the result and its cards.
- PERF-P0-04: a receding working card row dims its parts instead of the whole row (docs/parity/sidebar-row-recede.md).
  Rows that also draw a tint, ring, hint or badge keep v1's whole-row opacity.
- Host fold opt-in (`foldLaunched`, `set_cards_open`, `launch_fold` in the web client): left for a contract-aware lane.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_r4_perf_iosurface_launch_fold | R4-PERF-IOSURFACE | web client (sidebar cards, preview projection, adapted lifted row), docs | pending (2026-12-08) |

## Verification Proofs

Red before the change, on 124cbe6f24 (the tests in this branch, with the change reverted):

- threadsScreenRenders, folded launched card change: 1 commit / 32 renders (expected 0).
- useComputerUseSessions.test, routine frame: a new projection object (expected the same).
- threadsScreenSurfaces with the original row: a translucent row over a running spinner; no row dimmed by parts.

After the change:

- threadsScreenRenders: folded launched card change 0 commits / 0 renders; a visible running card change still 1 / 53.
- GPU Chrome, threads screen: 63 / 63 / 63 IOSurface regions (was 83).
- GPU Chrome, one receding row with animations paused, v1 markup against the adapted markup: 68 of 12,768 pixels differ,
  at most 1 of 255. The surfaces test's parts-against-whole comparison: at most 2 of 255.

Review round 1 (Codex gpt-6.1-terra xhigh, read-only, on 04fb672525): PASS with P2s, no P0/P1. Fixed forward:

- P2: a folded thread's frame that also moves its read state (a new answer or a later applied seq) no longer has its
  context usage held, so unread and the group's read actions stay current (`quietForSidebar`, unit test in
  quietCards.test.ts).
- P2: a snoozed running card shows its wake label in the status slot; it keeps v1's whole-row opacity.
- P3: the pixel test waits for the started opacity transitions to finish instead of a fixed delay.

Gates on the branch head (after the review fixes):

- `pnpm --filter @goat2/web typecheck` and `pnpm --filter @goat2/desktop typecheck`: exit 0.
- `cd apps/desktop && pnpm test`: 1,155 pass, 0 fail, 1 skipped.
- `apps/web` `vitest run --project unit`: 5,370 pass, 1 skipped, 1 fail. The failure is `src/host/remoteThreadOps.test.ts`
  (REMOTE_THREAD_OPS lacks `list_computer_use_apps`, `revoke_computer_use_app`), which fails the same way on the clean
  124cbe6f24 tree; this change does not touch it.
- `apps/web` browser project: threadsScreen*, sidebar, preview-sessions, RemoteDescendantOpen: 11 files, 42 tests pass;
  `--project browser-perf`: 9 files, 28 pass, 2 skipped by the suite.
- `pnpm check:ratchets` exit 0 (TS files over 1000 lines 15 / 15); `node scripts/check-discipline.ts` 0 findings;
  `python3 scripts/check-layers.py --manifests` ok; `python3 scripts/v1-lift.py --check` 0 problems.

NOT RUN: packaged Electron app measurement; real-host folded-child rerun; Linux and Windows full CI.

## Open Gaps

1. PERF-P0-04 target: < 20 regions is below Chromium's floor (25 on a blank page). Owner to restate it, for example as
   regions above a blank page on the same build. What remains is the sidebar list beyond the dimmed rows (about 13) and
   the timeline (about 23); no single style accounts for more.
2. PERF-P0-05 real host: rerun the folded-child proof of goat2_mac_measure.md with the real host. Expected 0 renders.
   NOT RUN.
3. Host fold opt-in in the web client (`foldLaunched`, `set_cards_open` on group open, `launch_fold` summaries) would
   also drop the frames on the wire. It needs the client's closed-group summary to accept the host's.
4. Packaged Electron app on macOS: NOT RUN. The numbers above are Chrome 157 with Metal, as in the earlier measurement.
