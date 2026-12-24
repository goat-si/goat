# Mobile at one million threads, and external jobs on the phone

## Goal

A phone paired to a host with a million threads opens at once, holds only what is active, and still reaches every
finished thread on demand. The Priority list shows one summary line per coordinator thread and per external job. A tap
opens a sheet with the threads behind that line. iOS and Android behave the same, and both keep working with older hosts.

## Baseline & Audit Evidence

Base: `0c1534da02` (`goat2`), read on 2026-12-24. Everything here is inferred from reading code unless it says otherwise.

### What exists

- The host pages cards already (`crates/goat2-contracts/src/subscribe/project_cards.rs`). `launch_pages/1` and
  `launch_pages/2` keep 10 quiet children per launcher in the first answer and serve 25 more per `children` request, with
  an opaque `before` cursor. `fleet_thread_pages/1` lists all threads by page.
- The first answer has ten roots for each project plus priority and context cards. It has no limit for the whole answer.
- `crates/goat2-client-core/src/indexes/shell.rs` holds cards in memory with counts per launcher
  (`LauncherCardSummary`: total, running, needs you, unread) and pages of children with active ones first.
- Both apps fold children under their launcher, each with its own code: `ThreadListPartition+LaunchFold.swift` and
  `ThreadListLaunchPages.swift` on iOS, `ThreadsListV2Partition.kt` and `ThreadsLaunchPages.kt` on Android.

### What is missing or wrong for this goal

1. No count limit was found on `shell_cards` in `crates/goat2-client-cache/src/shell_store/mod.rs`. Rows go away by key, by
   machine or all together.
2. `shell_launcher_counts` is computed from the rows in `shell_cards`. Evicting rows would lower the counts, so a group of
   1,475 threads would show only what is still cached. Group headers need their own storage.
3. The cold start snapshots are separate files with different limits: 50 cards in `NativeHotShellSnapshot.swift:103`, 60 in
   `HotShellDiskSnapshot.kt:303`.
4. Reading many threads sends one `mark_read` for each: `ThreadsViewModel.swift` (`runPriorityRead`) and
   `LiveThreadsAndFleetClients.kt` (`markThreadsRead`).
5. The two loops handle failure differently. iOS stops at transport backpressure and puts failed rows back. Android goes on, and
   reports success when at least one thread was accepted.
6. `buildSubscribeCardsParams` on Android always sends `launchChildren: true`. The contract says an older host refuses the field.
   iOS checks the capability once the host has said hello.

### Contracts of the other lanes

Both were locked on the board on 2026-12-24 (events 408 and 409). No code of either lane was pushed at that time.

- Lane 2A, `zero_idle_bootstrap/1`: the first request takes `zeroIdleChildren` and `initialBudget`, which must not be combined with
  `launchChildren`. The frame `group_rollups` carries one row for each group. A group page has the filters all, active and
  completed. `mark_group_read` takes the `latestSeq` and `epoch` of the row the person saw, and must not be repeated without
  a new tap when the host refuses it. There is no `mark_read_many`, so single threads keep `mark_read`.
- Lane 3A, `external_jobs/1`: `subscribe_external_jobs` sends the active jobs, `external_job_list` pages the others and
  `external_job_detail` answers threads, pull requests and artifacts. Reading and stopping take one call for each job. What
  needs the person stays on the threads and is answered with `resolve_request`.
- The group page has no unread filter. The Unread view loads pages until it has found as many unread threads as the row counts.

### Plan audit

An independent audit (Opus 5.6, high) read the first version of this plan on 2026-12-24 and asked for changes: 1 P0, 6 P1. It read code and
ran nothing. This lane checked the P0, finding 2 and the `card_seq` finding in the code. The others are reported by the audit and get
checked in the step that handles them.

| Finding | Handled in |
|---|---|
| P0: evicting cards while the sync cursor stays makes threads disappear after a cold start | Decision 3 |
| P1: without a cursor the host sends no reset, so finished threads can stay running in the cache | Decision 4 |
| P1: the first screen comes from the snapshot files, so a limit in the database does not reach it | Decision 6 |
| P1: every changed card is saved, whichever request it answers, and Android overwrites the cursor of the group | Decision 7 |
| P1: iOS always returns no next page, so it can load only the first 25 children | Step 5 |
| P1: both apps look up the read position when they send, and iOS sends the largest integer when it knows none | Decision 8 |
| P1: iOS also sends `launchChildren` before the host said hello | Step 1 |

## Decisions

All by this lane, open to the audit, except where the brief is named.

1. **Rules live in Rust, wire formats in one file for each contract.** `domains/thread_groups/` and `domains/external_jobs/` in
   `goat2-client-core` own budget, rollup lines, read plans, paging, sorting and filtering. Only `wire.rs` in each folder knows
   field names. No `wire.rs` is written before its contract is published, and no field name is guessed.
2. **The first request asks for 35 cards (brief).** The number is one Rust constant. It is a request to the host. The client never
   drops a card that needs the person because the host sent more than 35.
3. **The disk cache keeps 200 cards (brief), and a cut cache has no cursor.** The transaction that evicts cards also removes every card
   cursor and sets a saved mark that the cache is cut. No cursor can be saved while the mark is set. The next start asks for a
   first page instead of changes. The limit is for `shell_cards` in `conversations.sqlite` only. The table of the same
   name in `shell-store.sqlite` holds bots and stays as it is.
4. **Order of eviction.** Needs the person, pinned, running, parents of kept children, unread, then the most recently updated. This is not
   purely the 200 most recent of the brief, because an old thread that waits for an answer matters more than a new finished
   one. After a complete answer, threads of that machine it did not contain lose their active flags before anything is evicted.
5. **Group headers get their own table**, keyed by owning machine and thread, with a mark whether the counts came from the host. A
   local count never replaces a host count. Machine and project counts must not fall with eviction either. Removing a
   machine removes its headers.
6. **One selection for the first screen.** Rust picks the cards and headers for the snapshot files of both apps. The 256 KiB limit of the
   files is checked against 200 cards.
7. **Pages opened in the sheet stay in memory.** Their answers are told apart by `subId` before anything is saved. Each sheet has its own
   cursor. Closing the sheet releases the threads, and later changes of quiet released threads are ignored.
8. **One read plan for both apps.** The apps note machine, thread and the sequence on screen at the tap. Rust turns that into group
   calls or single calls for each owning machine. No sequence is ever guessed. Only accepted threads without newer activity
   become read, and every failure is put back and reported.
9. **Older hosts.** With `launch_pages/1` or `/2` the sheet pages through `children`. Those hosts never hold back unread or active
   children, so only All can be incomplete. Without those capabilities the host sends every child. Without the external jobs
   capability no job row appears and no job request is sent.

## Plan

| Step | Work | Needs a contract |
|---|---|---|
| 1 | Both apps send `launchChildren` only to a host known to support it, and upgrade after hello | No |
| 2 | `thread_groups`: summary line, sheet state with filters and pages of 25 | No |
| 3 | Read plan with the sequence noted at the tap, used by both apps on today's `mark_read` | No |
| 4 | Cache: card sequence saved, 200 card limit without cursor, stale flags, headers, first screen, migration | No |
| 5 | Sheet pages: answers by `subId`, own cursor, a page reader on iOS that ends with its `card_page` | No |
| 6 | iOS and Android: summary row and thread sheet, running on `launch_pages` | No |
| 7 | `thread_groups/wire.rs`: first request with 35 cards, rollups, group page, group read | Lane 2A |
| 8 | `external_jobs`: model, order, sheet state, `wire.rs`, FFI, then the job row and sheet in both apps | Lane 3A |

Each step starts with a test that fails. New files stay between 150 and 350 lines, 600 at most. `crates/goat2-host-core/src` is not
touched. The sheets follow `DESIGN.md` section 1.3: neutral ink, one raised surface, nothing shown for default states, and
a sheet size that does not change with the filter or the number of threads.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat/9f2efdd0` | Mobile lane 2B+3C | This entry | Not pushed (2026-12-24) |

## Verification Proofs

NOT RUN: Rust tests, Clippy, `swift test`, Android unit tests, ratchets, screenshots. No product code has changed yet.

## Open Gaps

1. The host code of Lane 2A and Lane 3A is not pushed, so steps 7 and 8 can be tested only against the published shapes.
2. Whether `failedUnread` is part of `unread` in a group row. Asked on the board.
3. How the rules behave in the builds without the Rust library (`uniffiStub` on Android, plain `swift test` on iOS).
