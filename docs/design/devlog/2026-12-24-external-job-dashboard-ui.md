# External job rows and Job Mission Control (web and desktop)

## Goal

Work that an outside agent starts over MCP shows in the Threads sidebar as one job row with the existing fold bar.
Pressing the row opens a Job Mission Control view in the main pane. It has no composer, because a job is a group of
threads and has no conversation of its own.

- An active job (`running > 0` or `needsYou > 0`) sits in Priority and in its project.
- A finished job leaves Priority and is counted in one "Past external jobs" line. No child card loads until a person
  opens a job.
- Expanding the fold bar loads child threads on demand, 25 at a time. Pressing a child opens that thread.
- A host without the `external_jobs` capability gets today's sidebar, and the web sends it no job request.

## Baseline and audit evidence

Base `0c1534da02`. Read in code on 2026-12-24.

- The fold bar is `Goat2SidebarLaunchGroup` (`apps/web/src/sidebar/Goat2SidebarLaunchGroup.tsx`). It draws from a
  summary (count, running, attention, dots), so host counts can feed it without child cards.
- `foldLaunchedThreads` (`packages/goat2-client/runtime/state/launchFold.ts`) folds a thread under the card its launcher
  names. `resolveLauncherOwnerNode` places a launcher named `goat2-local` on this machine, also for a child on another
  machine.
- The sidebar has its own card projection (`apps/web/src/threads/thread-mode/sidebarCards.tsx`). Cards changed there
  reach no other reader.
- The right panel already keeps state under a key that is not a thread (`ARTIFACTS_PAGE_PANEL_ID`).
- `cloud-agents/` shows the pattern for an optional host feature: a flag from `host_status`, deferred slots, a lazy
  string group and a scripted demo host.

## Design

### Contract adapter

`apps/web/src/external-jobs/` works on its own view model (`model.ts`). `jobsStore.ts` holds the job state, the threads of each
opened job and the past and archived pages. `jobContract.ts` maps the generated types to them. Two parts of the
contract live outside that file: `ThreadCard.externalJobId`, read through one function, and the frame routing for the job
subscription in `packages/goat2-client/src/hostClient/`, which is in the entry bundle.

### Open job state

`UiState.externalJobId` holds the open job and `threadId` is `null`. Every existing reader then sees that no thread is open,
so presence, problem reports, voice, right panel reads and card lookup send nothing. This replaces the reserved
`threadId` key of the first plan, which would have needed guards in several readers.

- `UiStore.set` clears `externalJobId` on any patch that names `threadId` and not the job, so New chat and every open
  thread action leave the job.
- History places and the Settings return context carry it.
- Its bytes in the entry are offset by removing repeated code in `uiState.ts`.
- The right panel keeps its tabs under a job key (`panelKeyOf`), also for the shortcuts and the panel host. `threadId` stays
  `null` there, so its thread reads are off.

### Sidebar

1. `jobCards.ts` adds one launcher card (`kind: "external_job"`) per active job to the sidebar's projection. The job's
   threads get a display launcher `{ kind: "launch", via: "thread_launch", environmentId: "goat2-local" }`. A thread whose own
   launcher is in the list, a pinned thread and a manually moved thread keep their place. Copies are cached per source card.
2. Finished jobs. Once the job state is complete, a thread of a job that is not active stays out of the rows. It stays
   while a search runs, while it is the open thread, and while it is pinned, snoozed, in a section the person made, moved by
   hand, at work or waiting for the person. The host guarantees that such a job is in the past or archived pages. What such a
   thread launched goes with it. An unread result under it, loaded or held by the host, keeps it and everything above it.
3. One guard for commands. `ThreadSidebarCards` owns every sidebar callback, so it is the place where a job card id is
   turned into a job action (open, mark all read) or dropped. `canNestThread` refuses a job card as source and target, which
   covers dragging and the parent picker. The row menu for a job is its own short menu.
4. Counts. Job summaries from the host replace the entry in `launchSummaryByParentKey` after the partition, as a new object
   when a count changes and without adding loaded children. The plain and the virtual list both accept a summary with no
   loaded child.
5. Paging. A job group lists needs-you and running threads plus 25, and adds 25 for each "+N more". The first expand
   requests the first page. Launch groups keep 5 and 50.
6. `ExternalJobRow` shares the row's frame classes with the thread row. It covers the card and slim forms and the detail
   line. Custom row slots do not apply to a job, so it falls back to the card form there. It has no hover preview.
7. The Priority count includes the job as one row and not its threads, like a coordinator.
8. "Past external jobs" sits after the list in every view, in the slot the Cloud section uses, as one closed line. It is
   outside the virtual list, so no new item kind is needed. It is hidden during search and in Archived. Archived jobs have a
   line of their own inside it, or in its place when no other finished job is left.
9. New code goes into new modules. `ThreadSidebarList.tsx` has 997 lines and the limit is 1,000, so the launch paging block
   moves out of it first.

### Mission Control

`ThreadMode` draws the lazy dashboard in place of the thread column and hides the thread-only header controls, the
new-chat details button included.

Order on the page, one flat column on the well:

1. Header: client icon, title, client label, project and branch, status summary, then "Mark all read" and "Stop running".
   Stop asks first and names how many threads it stops. The threads it did not reach are listed with their machine and the
   reason, and Stop stays until a try reaches them. A finished job has "Archive" or "Unarchive" in place of Stop.
2. Needs you: flat rows with the request text. The first row's answer dock is open. The others open on press, and only an
   open dock subscribes to its thread. The dock is the only raised surface. It is the bot panel's `WorkerAnswerDock` as it is.
   The open question stays open when a newer one arrives, and after an answer focus goes to the job's title.
3. Running now: machine, latest status line and a way into the thread. The header counts threads on offline machines.
4. Outputs: pull request and artifact chips. A pull request chip carries its source thread, and the panel tab reads that
   thread's folder and machine. An artifact tab needs only the artifact and its machine.
5. Completed: 25 rows a page.

The status summary and the section order keep the page calm when a section has nothing. Empty sections are left out, as
the bot inspector does (DESIGN.md §4.4). Header controls never move and dim when there is nothing to do.

States, each with a test: first read, error with retry, a job that no longer exists, a saved job on a host without the
flag or before `host_status`, a job that finishes while open, a partly failed stop, and an offline child machine. Jobs come
from the connected host only. A job of another host is outside this slice and gets no row.

### Design review questions (PHIL-01 to PHIL-07)

- One thing raised: the open answer dock. Everything else is flat.
- Silent by default: no zero counts, no "Healthy" labels.
- Monochrome: dots keep the fold bar's existing colours. Buttons are neutral.
- Stable shape: header controls keep their place.
- One control grammar: buttons only.

## Checks

Tests come first and must fail before the change.

- Unit: contract mapping, job cards, identity caching, finished jobs, unsupported host.
- Browser: job in Priority, finished job in the past line with zero thread requests, first expand asks for one page of 25,
  job press opens Mission Control with no composer, child press opens the thread, old host sends no job request, and the
  job row's computed geometry equals a coordinator row's.
- End to end: Light and Dark screenshots of the row and of Mission Control, with the contrast check.
- Typecheck, `check:i18n`, `lint:oxlint`, `check:frontend`, `check:ratchets`, `check-web-flat`, `check-discipline`, and
  the entry bundle against a baseline build of the same base (growth must be 0 B or less).

## Status

- 2026-12-24: plan written. Contract requested from Lane 3A on the board, and the coordinator forwarded it.
- 2026-12-24, reported by Lane 3A on the board, not final until its plan audit ends: one `host_status` flag
  (`externalJobs`), one subscription with active jobs and a past count and no child cards, paged past jobs, one job detail
  call (active thread cards, completed cards 25 a page, pull requests, artifacts), one call per job for mark all read and
  for stop running. A needs-you thread is answered with the existing `resolve_request`.
- 2026-12-24: baseline bundle on `0c1534da02`, observed with `node apps/web/scripts/check-entry-bundle.mjs` (exit 0).
  Entry JS 4,609,226 B raw and 1,379,748 B gzip. First-frame JS for threads 9,196,150 B raw and 2,905,096 B gzip.
- 2026-12-24: built. The browser run found four faults that the unit tests had not: the dashboard was outside the style scope
  and did not scroll, a failed card lookup was silent, the stop message covered the Stop button, and an answer sat in a card
  inside a card. All four are fixed.
- 2026-12-24: code review round 1 (independent Opus 5.6, high) found no P0 and three P1. The client believed it held every
  thread while the host withheld job threads (`ProjectCardPager.partial`), a job that changed off screen stayed old, and a
  change during a read was lost. Fixed, each with a test.
- 2026-12-24: merged `goat2` at `7d4c0c8129`. Rows follow its new weights, radii and unread dot. Mark all read there is one
  batched call, so `jobCallbacks.ts` splits job rows out of it. The panel host there learned about an open job.

- 2026-12-24: code review round 2 (same reviewer, all 8 screenshots seen) found no P0 and no P1. Four of its five P2 are fixed: a
  gap between stored pages, reads after a view closed, an error that stayed after recovery, and the colour of the question
  mark. The fifth is under Known limits.

- 2026-12-24: merged the host half, last at `25e484039e`. The handwritten types are gone. The merge showed that job reads carried
  a `clientRequestId`, which the host refuses and the demo host had accepted. Reads now go through `awaitHostAnswer`, and the demo
  host refuses the field too. Archive was added, and the threads that a stop did not reach are listed.
- 2026-12-24: `foldExternalJobs` and `foldDescendants` go out on one subscription. The demo host serves both, and the browser
  tests open held threads under a job's thread in the plain and in the virtual list.
- 2026-12-24: final review of `b127ef1afa` (new independent reviewer, Opus 5.6, high) found no P0 and one P1. Enter on a job in the
  search opened an empty New chat and sent the job's key as a thread id. Fixed in `93681501`, with a browser test that fails without
  the fix. Round 2 on `93681501` passed with no P0 and no P1. Its P2 (unread results that the host holds back) and three of its P3
  are fixed in `9ef5e81957`, which no reviewer has read.

### Observed at `9ef5e81957`

| Check | Result |
|---|---|
| Playwright `e2e/external-jobs.spec.ts` | 16 passed |
| All web unit tests | 11,778 passed, 19 failed, 3 skipped. 17 of the 19 fail on `25e484039e` too. The other two passed when their files ran by themselves |
| Browser-mode unit tests in `sidebar`, `threads`, `rightPanel` and `bot-home` | 152 passed, 1 failed (`pinnedAndSideChatFileLink`), the same on `25e484039e` |
| All client tests | 4,172 passed |
| Entry JS | 4,613,007 B raw and 1,384,695 B gzip |
| Entry JS of the host half (`b16c7ba21e`, same web code as `25e484039e`) | 4,614,642 B raw and 1,384,702 B gzip |
| First-frame JS for threads | 9,192,191 B raw and 2,918,740 B gzip, +33,937 B and +12,524 B, inside its budget |
| Typecheck of web and client | exit 0 |
| `check:ratchets` | exit 0, `device-action-and-frame-parity` 0/0, `rust-file-lines-over-1000` 118/118 |
| `check:i18n`, `check:frontend`, `check:parity`, `check:regex-linear`, `lint:oxlint` | exit 0 |
| `check-discipline`, `check-web-flat` | no findings |

The entry stays below its base because the pull request watch strings now load with the timeline (`i18n/groups/prWatch.ts`) and
repeated code in the client was shortened. The gzip margin is 7 B, and chunk names alone move it by a few bytes.

NOT RUN: a real host with external jobs. The browser tests use the demo host (`demo=external-jobs`). This machine does not meet the
requirements for Rust builds.
NOT RUN: the other browser-mode unit tests, Rust tests, the Desktop app build and a real screen reader.

### Known limits

- Jobs come from the connected host only. A job kept by another machine gets no row in this window.
- A thread that runs and waits counts under "needs you" on this page. The stop dialog counts it as running, because Stop
  reaches it.
- On a host with external jobs the client never assumes that it holds every thread. The pane of a deleted thread therefore
  stays in a Space, and a reconnect reads the cards in full. Hosts with more than one page of threads already behave so.
- Keys 1 to 9 do not pick an answer in the open question, as in the bot panel.
- Cmd+1 to 9 count threads only, so the numbers after a job's row are one less than its place in the list.
- A quiet thread under a settled launcher of a finished job becomes a row of its own while a thread that it launched still runs.
- After a Stop from the row's menu that left threads out, Stop is available again once their machine is connected.

## Plan audit

Round 1, independent Opus 5.6 (high), 2026-12-24: no P0, five P1, nine P2, four P3. The design above is the revised one.

- P1-1 contract boundary: the card field is locked, and the client routing is named as part of the contract.
- P1-2 fold bar without children and paging: Sidebar 4 and 5.
- P1-3 reserved key sent as a thread id: replaced by `UiState.externalJobId`.
- P1-4 dropping a thread on a job: Sidebar 3.
- P1-5 pull request chips without a folder: Mission Control 4.
- P2: search (Sidebar 2), mark all read (Sidebar 3), dock styles, focus and subscriptions (Mission Control 2), row forms
  (Sidebar 6), file limits (Sidebar 9), place of past jobs (Sidebar 8), states (listed).
- P3: previous and next thread from a job behave as they do from a new chat. Row count: Sidebar 7. Topbar: hidden. Empty
  sections: left out, with the reason above.

## On-demand code (2026-12-25)

After `goat2` was merged at `aa43d2b51b`, the first screen "threads with a terminal drawer" was 2,966,181 B gzip, over its
2,960,000 B ceiling. `goat2` alone was 2,954,050 B, so the job code had added 12,131 B, and most people have no job.

- The row, the row menu, the past list, the card projection, the page reads and their strings are one chunk
  (`sidebarJobs.ts`). `jobsCode.ts` loads it when the host sends its first job list.
- `jobsStore.ts` publishes no job before the chunk is there, so no view sees a job without its code. While it loads only the
  newest list is kept, and a host that stops serving jobs in that time leaves none.
- When the chunk does not load, the sidebar stays as on a host without jobs. The next frame tries again, and a reconnect
  brings one.
- Result: 2,958,711 B gzip. The ceiling is unchanged.

The artifact library (#7313) then took most of the room that was left, and the same screen was at 2,963,691 B. Two parts that a
person does not see in the first frame load after it, with `deferredSurface` as their neighbours do:

- The panel of the sidebar's organize popover (`SidebarOrganizePanel.tsx`). It is in the idle preload, so a first open finds it.
  The trigger, the open state and the panel's look are the same.
- The computer use apps in a thread's details (`ComputerUseAppsSection`). It showed nothing before the host's answer already.

Result: 2,955,302 B gzip under the same ceiling.
