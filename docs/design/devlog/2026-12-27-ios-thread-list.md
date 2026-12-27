# iOS thread list: every thread, sort, and a view by project (2026-12-27)

Branch `feat/ios-threads-paging-sort-projects`. The shared core is the same as on Android.

## Problem

A host with `zero_idle_bootstrap/1` sends its active threads and at most 35 others in the first answer. The phone never asked
for the rest, so the list ended there without Show more, and there was no way to change its order.

## What it does now

- After the first answer the phone reads every group of the main list in the background, three pages at a time and up to 500
  threads. Show more goes on from there. The order of the reads is in `crates/goat2-client-core` (`FillPlannerHandle`).
- Idle threads stand in the shelf Threads, as on desktop. Its number has a plus while threads may be missing.
- A menu chooses Default or By project, and Last activity or Created. Both choices stay on the device.
- By project uses the rule of the web sidebar. The web's own code makes the vectors that the Rust rule is tested against
  (`project-sections.json`). For that, the rule moved from `ThreadSidebarProjectsView.tsx` to `projectBuckets.ts` unchanged.
- One difference from web is intended: the thread of a linked machine goes to its own project when the phone knows that project.

## Decisions

- **A thread leaves only when something says so.** Its group was read to the end without it, the host no longer names its group,
  or the host removed it. A failed page, a lost connection or a `cards_reset` removes nothing.
- **Saved rows stay until their machine was answered in full.** That holds for a paired computer that is away, for a linked machine
  whose first card came before its pages, and for a connection on which nobody answers. Before, one early card of a linked machine
  took its other saved threads off the list, and a computer that is away was left with what the saved first screen had room for.
- **No timer for late cards.** While a group is read, every live card of that host counts as present. What a host said live is
  newer than a page that was on its way. When the host starts over, its old word no longer counts.
- **Frame order.** The bridge has an urgent and a bulk queue. The end of a main list page and `group_rollups` take the bulk queue,
  behind the cards and resets before them. In the urgent queue, the end of a page could overtake its own cards.
- **Saved threads and `cards_reset`.** The core cleared the saved threads of a machine at a reset, before their pages came. iOS
  sets `keep_saved_cards_on_reset`. It counts only for a host with `zero_idle_bootstrap/1`, because nothing else would remove the
  deleted threads of an older host. The core reads that from `hello.capabilities` of the host's `phone_hello`. `thread_missing` still clears them.
- **A computer that is paired but away.** When a hub answers for it, the hub's answer also cleans up its saved threads. Only a
  computer with a connection of its own is left alone.
- **Numbers of a project.** The header shows the host's number. The last row shows that number less the rows on screen.

## Proof

- `MainListFillTests`, `MainListFillCoreTests`, `ThreadsProjectViewTests`, `ThreadsProjectViewCoreTests`, `ThreadsListEdgesTests`.
- `MainListRealHostTests` runs the app's client, queues and store against an isolated scratch host with 300 or 700 threads. It is
  skipped unless `GOAT_LIST_HOST_JSON` names a seeded host. The results for the released commit are in the pull request.

## Known limits

- A host names at most 500 groups. Beyond that, threads of a deleted coordinator may be missing, and the plus stays.
- A saved thread without its project on the card is removed only once its whole machine was read.
- A launch starts with the 200 most important saved cards of all computers together (#7319, `MAX_OFFLINE_CARDS`). Without a
  connection the list has no more than those, and its number has no plus.
- Offline, threads whose coordinator is gone may be missing until the computer answers.
- A thread that moved to a project beyond the limit of 500 is missing until Show more reaches it. The plus stays meanwhile.
- A thread that moved or became active while the end of its old page was on the way is listed, but can be missing from the saved
  list until its next change. The core saves a card before the app handles it, so the removal of the old copy can come later.

NOT RUN: a second linked machine on a live host, about 2,000 threads under one coordinator on a live host, and timing on a slow network.
