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
3. **The saved list is cut to 200 cards at launch, together with its cursors.** `NativeClientHandle::new` cuts it before an app can read a
   cursor. The same transaction removes every card cursor, so the next request asks for the list and not for changes. The
   answer fills the table before a new cursor is saved. The first version of this decision cut the list while the app ran, and needed
   a saved mark to keep cursors away. The apps read their lists from these rows while they run, so that would also have
   shortened a long list on screen. Between launches the table can be longer than 200. The table of the same name in
   `shell-store.sqlite` holds bots and stays as it is.
4. **Order.** The newest rows of the list stay first, then the newest threads folded under them, then archived ones. A plain "200 most
   recent" failed a test: 500 busy child threads pushed out every coordinator. Active flags do not count, so a thread whose end the
   phone missed cannot hold a place for good.
5. **Group headers need no table of their own.** The card of a coordinator already has the counts of its children, and it is a row of the
   list. The first screen saves the rollup line of the shown groups with the cards.
6. **The first screen shows up to 200 cards.** Both snapshot files get the same limit, and enough bytes for 200 cards with Korean text.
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
| 1 | Rust: `thread_groups` and `external_jobs` with their wire files, the 200 card cut, FFI | Done |
| 2 | Both apps: the first request from Rust, only fields the host announced, upgrade after hello | Done |
| 3 | Both apps: group and single reads with the sequence noted at the tap | Done |
| 4 | Both apps: summary row and thread sheet, with its own pages by `subId` | Done |
| 5 | Both apps: job row and job sheet | Done |
| 6 | Both apps: 200 cards on the first screen, with a timed test | Done |
| 7 | Both apps: threads of a job under their job, past jobs, the same look | Done |
| 8 | Both apps: tests against the real Rust library on a Mac | Done |
| 9 | Findings of both code reviews | Done, except the open ones below |

## What both apps do the same way

**First request.** `projectPage` comes from `initial_cards_page_json` with the announced capabilities, or none before hello. When hello
brings more than the open subscription asked for, the app subscribes again. With `zero_idle_bootstrap/1` it always asks without a
cursor, and after `cards_caught_up` it drops held cards the answer did not contain, except the thread on screen.

**Summary row.** One line under the coordinator, where the fold line is today. It reads `› 1,475 threads · 13 running · 42 unread`, with the
chevron in front and counts of zero left out. A tap opens the sheet. Nothing opens in place any more. Without `group_rollups`
the counts come from what the app counts today.

**Thread sheet.** Title of the coordinator, the summary line, then `Running`, `Unread` and `All` as one segmented control. It opens on
Running when something runs or needs the person, else on Unread when there is any, else on All. The size of the sheet does not change with
the filter. Rows are the rows of the thread list. The next 25 load near the end. The footer shows loading, a failure with Retry, or
nothing. Unread loads further pages until it has as many as the summary counts. Mark all as read is in the header, only with unread threads.

**Job row.** In Priority, among the coordinators. The first line has the title and, muted after it, the client label. The title is cut
first when both do not fit. The second line is the summary line, `› 8 threads · 2 running · Job`, like the one of a coordinator.

**Threads of a job.** A card with `externalJobId` belongs to that job on the host that sent the card. `place` decides where it goes: a thread
of an active or ended job has no row of its own, and every other thread keeps its row. So does the thread on screen. The Inbox does
not change.

**Past jobs.** When the host counts past jobs, the list ends with one quiet line, `› 4 past jobs`. It opens a sheet with those jobs, 25 per
page, from `external_job_list`. A tap on one opens its job sheet. Without this, the threads of an ended job could be found only by
search.

**Job sheet.** Title with the client label, the status in words, then chips for pull requests and artifacts, `Needs you` cards with
their actions, running threads, and completed threads 25 at a time. A chip of a pull request has an icon for its state and `#482`.
Its title and state are in the spoken label. Chips wrap. A section without content is not drawn. The answer to a card goes to the
thread with `resolve_request`, through the code that answers it today. Mark all as read is in the header as in the thread sheet, and
sends one `external_job_mark_read`.

**Closing** a sheet closes its Rust state and drops its cards.

Each step starts with a test that fails. New files stay between 150 and 350 lines, 600 at most. `crates/goat2-host-core/src` is not
touched. The sheets follow `DESIGN.md` section 1.3: neutral ink, one raised surface, nothing shown for default states, and
a sheet size that does not change with the filter or the number of threads.

## Code review of `e7168acd8a..c4d9384914` (Rust and Android)

0 P0, 3 P1, 8 P2, 7 P3. Each fixed finding has a test that failed with the old behavior.

| Finding | What happens now |
|---|---|
| P1: under a project or machine filter a thread of a job had no row, and neither had the job | A thread is folded only where the row of its job can show |
| P1: a thread sheet opened while the computer was away looked complete | The last counted groups stay its sources. Loading fails with Retry. A new source starts the sheet again |
| P1: a read could cover news that had arrived but was not drawn | `FfiThreadGroup` has `epoch` and `latest_seq`. They are drawn with the counts, and `mark_group_read_params_json` takes the drawn group. A single thread is read up to the `appliedSeq` of the drawn card |
| P2: frames of two computers could publish an older result last | One lock for each result |
| P2: threads of a slow linked machine left the list for a while | Left-out threads go only for the host itself and for machines named in `cursor.remotes`, also in later frames |
| P2: a reconnect took finished threads out of an open sheet | They stay while the computer still counts them. A deleted thread can stay until the sheet is opened again |
| P2: the counts of a paired computer that is away won over a live copy | Its own report is used only while it is connected |

## Code review of `67a5abc9c5` (both apps)

0 P0, 1 P1, 9 P2, 3 P3. All were on iOS, and two of them also on Android. All are fixed, each with a test that fails with the old behavior.

| Finding | What happens now |
|---|---|
| P1, iOS: a group of an older computer that is away looked complete | It fails with Retry until the computer said hello. Android does the same for every kind of host |
| P2, both: an open job sheet kept old threads after a reconnect | The first `external_jobs` frame of a connection loads it again |
| P2, both: threads left out of a new list stayed in the saved one | They leave it through the path of `card_removed` |
| P2, iOS: a group read also covered threads two levels down | Every nested coordinator has its own group read |
| P2, iOS: `externalJobAction.failed` was ignored | It is reported, and those threads stay unread |
| P2, iOS: news in a job after a read did not show | The sheet compares the counts |
| P2, iOS: paging could stop without a footer | The end of the list loads, shows progress or offers Retry |
| P2, iOS: the strings of the feature had no translations | 42 entries in 9 languages, with a test that compares them with Android |
| P2, iOS: five paging tests skipped when nothing was sent | They fail |
| P2, iOS: job cards were read on the main actor | Each is read once, off the main actor |
| P3, iOS: nested sheets, Clear read, the note about more active threads | As on Android |

Still open:

- **Archived jobs.** Their threads have no row, and past jobs do not list archived ones. Only search finds them.
- **Unread results of ended jobs.** The line of past jobs does not say that something in them is unread. The host sends no such count.
- **Running filter.** It goes through all pages of a group when more threads are active than the phone holds. The page filter `active` exists, but the
  sheet keeps one cursor for all filters.
- **Job sheet on Android.** It reads the cards of a job, up to 200 active ones, on the main thread.
- **Past jobs.** An open list of past jobs does not load again after a reconnect.
- **Computers without `launch_pages`, iOS.** They can count archived helpers. Such a sheet ends with Retry although every thread is there.
- **A deleted thread** can stay in an open sheet until it is opened again.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat/9f2efdd0` | Mobile lane 2B+3C | Rust, Android and iOS | The head of the pull request |
| `goat/916db042` | Lane 3A | Host side of external jobs, #7302 | `b16c7ba21e`. Its contract is the one used here |

After #7302 lands and the bindings are generated again, the iOS app needs a case for `external_jobs` in both switches that list every generated
case, `FfiHostFrameRouteKind` and `FfiHostFrameDomain`, or it does not compile with the library. Its count test goes from 89 to 90. The iOS app reads these
frames by their type before that router, so jobs do not wait for it.

## Verification Proofs

The results for the final commit are in the pull request. Observed before the last merge of `goat2`, on 2026-12-25:

- `67a5abc9c5`: `cargo test` for `goat2-client-core`, `goat2-client-cache` and `goat2-client-ffi`: 1,676 passed. Clippy with `-D warnings`, discipline and
  ratchets passed.
- `0493ed78a3`: Android `testPreviewDebugUnitTest`: 6,135 tests, 0 failures. Tests of this feature against the real Rust library on a Mac: 68, 0 failures.
- `e6608770a2`: `swift test` without three Inbox link tests that hang: 6,972 XCTest tests, 92 skipped, 0 failures, and 904 Swift Testing tests. Tests of this
  feature against the real Rust library on a Mac: 121, 0 failures.

NOT RUN: a real host with jobs or group counts, a phone, an emulator, TalkBack and VoiceOver, release builds, the iOS app linked with the Rust library.

## Open Gaps

1. The host code of Lane 2A is not pushed, so group counts are tested only against the published shapes.
2. Whether `failedUnread` is part of `unread` in a group row. Asked on the board.
