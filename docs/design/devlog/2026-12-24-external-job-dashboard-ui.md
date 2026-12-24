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

`apps/web/src/external-jobs/` works on its own view model (`model.ts`) and a `JobPort` interface: job state, past pages, job
detail, completed pages, mark all read, stop running. `jobContract.ts` maps Lane 3A's wire names to them. Two parts of the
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
- The right panel keeps its tabs under a job key. A new `threadless` prop on `V1ThreadRightPanel` turns off its thread reads,
  the Agents tab and Ask.

### Sidebar

1. `jobCards.ts` adds one launcher card (`kind: "external_job"`) per active job to the sidebar's projection. The job's
   threads get a display launcher `{ kind: "launch", via: "thread_launch", environmentId: "goat2-local" }`. A thread whose own
   launcher is in the list, a pinned thread and a manually moved thread keep their place. Copies are cached per source card.
2. Finished jobs. Once the job state is complete, a thread of a job that is not active stays out of the rows. It stays
   while a search runs, while it is the open thread, and while it is pinned. This rule waits for Lane 3A's guarantee.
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
   outside the virtual list, so no new item kind is needed. It is hidden during search and in Archived.
9. New code goes into new modules. `ThreadSidebarList.tsx` has 997 lines and the limit is 1,000, so the launch paging block
   moves out of it first.

### Mission Control

`ThreadMode` draws the lazy dashboard in place of the thread column and hides the thread-only header controls, the
new-chat details button included.

Order on the page, one flat column on the well:

1. Header: client icon, title, client label, project and branch, status summary, then "Mark all read" and "Stop running".
   Stop asks first and names how many threads it stops. If some threads did not stop, the header says how many and offers
   to try again.
2. Needs you: flat rows with the request text. The first row's answer dock is open. The others open on press, and only an
   open dock subscribes to its thread. The dock is the only raised surface. Its core moves out of `WorkerAnswerDock` with
   its own styles and a focus target, and the bot panel uses the same core.
3. Running now: machine, latest status line and a way into the thread. A thread on an offline machine says so.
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
- NOT RUN: every check above on a changed tree. No product code exists yet.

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

## Open

- Lane 3A's final names for the flag, the subscription, the past pages, the job detail and the two job commands.
- Settled on the board (seq 403 and 405): `ThreadCard.externalJobId?: string` links a thread to its job, and
  `ThreadCard.originClient?: OriginClient` is for display only. The id names a job of the host that served the card, also
  for a thread on another machine.
- Finished or unknown job. Past jobs arrive as a count, so an id missing from the active list can mean either. Asked
  Lane 3A to guarantee that every served `externalJobId` is active or in the past pages, and that the first full snapshot
  is marked. With both, a thread outside the active list stays out of the thread list. Until then it is a normal row.
