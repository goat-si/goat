# iOS Build 25: thread list and Inbox

## Goal

Settings that change the thread list, and list and Inbox actions that Web or Android has and the native iOS app lacked.
Findings TH-01, TH-02, TH-04 to TH-09, IS-04 and PL-06 of Audit 2524. Base: 489e0e1c2d (Build 24).

## What changed

| Finding | Before | Now |
|---|---|---|
| TH-01 | Project grouping was saved and never read | The project menu and the filtered list follow all three choices at once |
| TH-02 | The list read Working section from a store nothing wrote | It reads the value Settings writes |
| TH-04 | A relayed thread had no Archive or Delete | Both are in its menu when the host reports `remoteDeleteArchive` |
| TH-05 | A message match opened the thread at its usual place | It opens at the message, through the jump that history search uses |
| TH-06 | Inbox had no search | A field above the filters searches thread, request and machine |
| TH-07 | Nothing after a delete | Undo for 5 seconds, which restores the newest delete receipt |
| TH-08 | Groups could not be moved | Move up and Move down in the group menu |
| TH-09 | No board | Open board: state, tokens and cost per member and in total, and a confirmed stop |
| IS-04 | Mark unread was never offered and always failed | It keeps a mark on the phone until the thread is opened or read |
| PL-06 | Every live terminal read Ready | Needs you and Running come from the program's own report |

## Decisions

- Group by repository path needs `repositoryIdentity.rootPath`, which iOS dropped. A project without it is grouped by its
  repository, as in `projectGrouping.ts`. That includes projects of a relayed machine, whose project list arrives on
  another call.
- A Working section value that an older build kept with the list's own preferences holds until the person sets it in Settings.
- Undo is offered only where it can work: the thread ran on a connected computer that keeps delete receipts.
- A group moves past the next group shown from the same computer and takes its place in that computer's order, as on Web.
- The board force stops a thread on a connected computer. A thread on a relayed machine gets the ordinary stop, as on Web.
  The board does not list pull requests or the text of a request, which Web's does.
- An unread mark puts the thread in Priority, as an unseen result does. The host has no unread command, so the mark does not
  reach other devices.
- Two files outside the lane were changed with the coordinator's approval. `LiveGoatCoreClientFrames+Ingestion.swift` hands
  `projects` and `terminal_status` frames to the list's store, and `LiveGoatCoreClient+HistorySearch.swift` records the
  matched message.

## Limits of the host contract

- PL-06: `terminal_list` carries no program state, and `terminal_status` goes only to a terminal's subscribers. A terminal
  this phone has not opened still reads Ready. No `hasRunningSubprocess` was found in `goat2-contracts`.
- TH-02: with Working section off, working threads join the normal list. Move up and Move down stay hidden for unpinned
  threads, because the contract has a command to reorder pinned threads only. The Settings footer still says that active
  threads cannot be moved "while this is on".

## Left open

- Regenerate title for relayed threads. Web forwards it, but `ThreadsRowActionsTests.testRemoteMenuForwardsOnlyWithTheHostCapability`
  pins the relayed menu without it, so it needs a ruling.
- TH-17 to TH-20 (P2) were not part of this work.

