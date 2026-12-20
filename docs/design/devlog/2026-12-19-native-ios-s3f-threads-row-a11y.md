# Native iOS Threads: row VoiceOver label, status and unread (P11O-08)

Lane S3, branch `goat2_nt_ios_s3f_threads_row_a11y`, stacked on #6681 (`048d838d74`), merged with the trunk at 77003e5681 after #6681 landed.

## Rows

| Row | Red | Fix | RN source |
|---|---|---|---|
| Row label, Waiting status and ready-only unread | dd9b54b006 | 8a9e55fe03 | thread-list-v2-label.ts:6-21, thread-list-v2-items.tsx:481-486,538-555 |
| Remote Read swipe and Mark as read need a ready row | cfb334d3e7 | 9c3096c6d3 | thread-list-v2-items.tsx:601,1373-1390 |

Commit 6fac847f5c only moves the existing label into `ThreadRowVoiceOver` so the red tests can read it.

## Pass 12 rows (same PR)

| Row | Red | Fix | RN source |
|---|---|---|---|
| P12O2-09 a card shows and speaks its relative time only while ready, read and not woke | d5813b4139 | 955efaab80 | threadListV2ListItems.ts:234-249,302-323, thread-list-v2-items.tsx:553,1179-1191 |
| P12O2-07 a stale project key reads as all projects (chip, empty state, list) | 79f72128f2 | 1f0e8fdf90 | HomeScreen.tsx:421-426,506, ThreadListFilters.tsx:320-322,404 |
| P12O1-07 the Priority menu opens only from its ellipsis and lists both actions | fbe1720e09 | 24fad8ff48 | thread-list-v2-priority-header.tsx:75-115 |

Refactors bc4917ad0c and 2fe80f5337 only move the time rule and the Priority menu entries into helpers.

- P12O2-09 also changes the visible row: an unread or woke ready card no longer shows a time where RN shows none.
  The visible Woke label is still the follow-up, so a woke ready card shows nothing in that slot.
- P12O2-07 replaces the pass-10 rule that printed the project part of a stale key. The page request keeps the raw
  key, so the list does not reload when the listed projects change. `Wave10ARNExactCloneTests` picked a project by
  its label; it now picks the option key.
- P12O1-07: the menu is borderless, so a tap on the label or the line no longer opens it. "Mark all as read" stays
  disabled, because its client call is still missing.
- P12O2-07 follow-up ccf6950dd0: the tab passes the matched project key to the filter row, so a stale key shows an
  unselected "All projects" chip, as RN's `selected={selectedProject !== undefined}` does (`ThreadListFilters.tsx:405`).
  RN builds project options for the picked machine only (`HomeScreen.tsx:402-411`), so a project from another machine
  also reads as all projects.
- Snapshot harness: `FleetUIStore` kept the Machines sheet pick in the standard defaults, so the empty-scope pick
  leaked into the other states and into later runs on the shared simulator. Each state now gets its own suite. The
  leaked key `goat.fleet.ui.v1` was removed from the simulator's `com.apple.dt.xctest.tool` defaults. The
  empty-scope state is now a picked machine with no threads, and `stale-project` shows a stale key.

- RN's label is the title, the status word (Woke, the status word, Waiting, Working or Unread), the time, the
  provider name, "messages queued to send", title regeneration and the worktree. It names neither the project, the
  machine nor Pinned, so the native label no longer does.
- A row the host calls ready while the lifecycle reports waiting shows and speaks Waiting, as RN's
  `resolveThreadListRowStatus` does.
- Unread (the bold title and the spoken Unread) and Woke hold only on a ready row.
- One older expectation changed: a running remote row with unread messages no longer offers Mark as read
  (`ThreadsRowActionsTests.testRemoteMenuForwardsOnlyWithTheHostCapability`), because RN's `isUnread` needs status
  ready.

Not ported: RN's provider name (only an unofficial ACP registry instance, `modelOptions.ts:23-34`), title
regeneration and the worktree part need fields `ThreadSummary` does not carry (provider instance, `titleRegeneration`,
`worktreePath`). The visible Woke label with its dismiss action and the queued-message icon remain a follow-up.

## Verification

- `swift test -j 4` (package, macOS host, merged head): 2028 XCTest tests, 48 skipped, 0 failures; 347 Swift Testing tests passed.
- `swift build -Xswiftc -warnings-as-errors`: Build complete.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD`: 0 findings.
- NOT RUN: VoiceOver on a device; interactive simulator capture through Phone Use (`device_access_disabled`).
- Pass 12 head (same trunk 77003e5681): `swift test -j 4` 2032 XCTest tests, 48 skipped, 0 failures; 347 Swift Testing
  tests passed; `swift build -Xswiftc -warnings-as-errors` Build complete; check-discipline 0 findings.
