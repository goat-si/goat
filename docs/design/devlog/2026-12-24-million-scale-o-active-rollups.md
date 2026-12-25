# Million-thread host engine: group rollups and zero-idle bootstrap

## Goal

With 1,000,000 stored child threads, a client that opts in gets its first thread list from work that grows with the
active threads and the groups on screen. It receives the active cards, a small recent window and exact counts per
group. It never receives, and the host never scans, the idle children. Clients that do not opt in see no change.

## Baseline & Audit Evidence

Baseline `0c1534da02` (origin/goat2, 2026-12-24). All findings below are inferred from reading code at that commit.

- `crates/goat2-thread-store/src/store/read.rs` `cards_after_locked`: a subscription without a cursor clones and sorts
  every card. With a cursor it still walks every card.
- `crates/goat2-host-ws/src/ws/cards_answer.rs` serves every card before `project_pages.rs` hides the old ones, and
  `project_pages_hidden.rs` keeps one id per hidden card per subscription.
- `crates/goat2-host-ws/src/ws/project_pages_terminal.rs`: each `children` page copies every card again.
- `crates/goat2-thread-store/src/store/card_counts.rs` `CardSet`: every card change passes `insert`, `remove` or
  `clear`, so an index kept there cannot miss one.
- `crates/goat2-host-ports/src/bot/attention.rs`: `unread` is not store data. It is "newest news line > read mark",
  with read marks in `ui-state.json` and the news position found lazily by reading the log tail.
- `crates/goat2-thread-store/src/store/write.rs` `append_locked_at`: a line that leaves the card unchanged does not
  move `cardSeq`. So `cardSeq` cannot tell whether news arrived after the client looked.
- `crates/goat2-mesh/src/cards.rs`: a hub holds at most 2,000 quiet cards per machine and only counts the rest as
  `omitted`.
- `crates/goat2-contracts/src/push.rs` `CardsOptions` refuses unknown fields, so a new field may go only to a peer
  whose hello advertises it.

## Decisions

1. **The index lives in `CardSet`** (`rollups.rs`, no I/O). Per thread it keeps the group, the counted state, the
   update time and the read state. Per group it keeps counts and members ordered by update time. Counts change by +1/-1.
   Ordered members cost O(log n) per change.
2. **Group membership depends only on the thread's own card.** Archiving a launcher therefore never regroups its children.
   Order: `organizedParentThreadId`, `parent`, `sideChatOf`, `launchedBy`, bot, project, other.
   `organizedParentThreadId: null` (moved to the top level) skips the parent and launcher steps.
3. **Archived threads are in no count.** `needsYou` wins over `running`, so one thread is never in both.
4. **`rollupSeq` is its own counter.** It moves on every count change, every news line and every thread that joins a
   group. `untilSeq` is a `rollupSeq`. The counter starts again with each store epoch, so `mark_group_read` carries the
   epoch and a stale one is refused. A client must not retry by itself: the new row can cover news nobody saw.
5. **The store keeps the news position.** `append` records news in the same lock hold as the card. Each thread also keeps
   how far its lines were looked at. Lines folded on another path (recovery, an older build) leave the thread pending.
6. **SQLite.** `cards.sqlite` gains `thread_marks` and `group_rollups` with `CREATE TABLE IF NOT EXISTS`. The schema
   version stays 1, because a new version would rebuild every index from the thread folders. A mark row names the thread's
   log epoch, so a thread created again under the same id never inherits it, and is limited to the card's `appliedSeq`. A
   group read writes its marks and its group row in one transaction. `group_rollups` is checked against the loaded cards
   at open and corrected when it differs.
7. **Read marks reach `ui-state.json` through `mark_read`.** The store takes the higher of its mark and the file's at
   open. A group read queues its threads, and the queue runs the existing `mark_read` command for each at a limited
   rate. That writes the file, withdraws held notifications and tells older clients and peers. At open, every store mark
   above the file's is queued again. `serve_with` and `serve_snapshot_with` use the higher mark at once and never call
   the store while they hold the attention lock.
8. **Unknown history is reported.** A thread whose newest news line is not known yet is counted in `unreadPending`. A
   background pass resolves those threads with the existing 256-line rule and stores the answers. A group read marks a
   pending thread read, because it has had no news in this epoch.
9. **The budget is a hard limit on cards that are not active.** Parents of active children use it first, then recent
   top-level threads from this machine and linked machines, newest first.
10. **Remote pages and remote group reads go to the owning machine** over the existing peer thread stream, gated by the mesh
    capability `group_rollups/1`. A page needs `ReadCards`. A group read needs `ControlThreads`, checked per request, as
    `mark_read` needs over the RPC stream.
11. **A hub asks for rows with `options.groupRollups: true`** on its card link, only when the peer's hello lists
    `group_rollups/1`. A new owner epoch replaces all rows of that machine.
12. **Cards paged from another machine follow the hub's numbering.** The hub stamps them with its own sequence and keeps
    watching them, so later refreshes and removals arrive although the hub does not hold the card. A card the hub drops
    only to stay under its cap is not reported as removed in this mode.
13. **Recovery is a new bootstrap.** After an overflow or a store reset the client gets `cards_reset` and the bounded
    answer again. No path in this mode walks the stored cards.
14. **"Sent" is tracked per connection.** Every page or lookup on the connection adds its cards, so their refreshes arrive.

## Wire contract

Capability `zero_idle_bootstrap/1`, in `phone_hello.hello.capabilities` and as `host_status.zeroIdleBootstrap: true`.
It covers everything below. Never send these fields to a host without it.

### 1. Bootstrap

```json
{"type":"subscribe_cards","subId":"c","after":null,"includeRemote":true,
 "projectPage":{"kind":"initial","zeroIdleChildren":true,"initialBudget":35}}
```

- `initialBudget` is 1..=200, default 50. It is valid only with `zeroIdleChildren`.
- `sort` must be absent or `updated_at`. `launchChildren`, `crossMachineLaunchChildren`,
  `foldDescendants`, `archivedPages` and `foldExternalJobs` must be absent. Archived pages can still be read on their own
  (`projectPage.archived`).
- Answer order: `card_changed` for active cards and the window, bots as today, `group_rollups` with `reset: true` once
  for this host and once per linked machine, `card_page` with no pages, `cards_caught_up`.
- Active means running, queued, needs you, failed and unread, or pinned, and not archived. Each bot's session thread is always sent.
- Afterwards every changed card is sent live, as today. A refresh (same `cardSeq`) arrives for every card this connection
  was sent, by the subscription or by any page or lookup, and for any card that is active.
- `card_removed` arrives only for a card this connection was sent.
- Of a linked machine, a changed idle card arrives when the client was sent it before, or when it is a top-level thread that
  is newer than everything its machine had. The hub also reads old cards again to fill its own list, and those are not
  news. The rows of the groups always change.
- After an overflow the host sends `cards_reset` without `machine`, then the whole answer again. Drop all cards, all rows and
  all page cursors at that reset.
- A machine that joins late sends its active cards and rows. It gets window cards only if the budget is not used up.

### 2. Group rows

```ts
type GroupRollups = {
  type: "group_rollups"; subId: string;
  nodeId?: string;        // absent: this host
  epoch: string; seq: number;
  reset?: boolean;        // true: drop this machine's rows first
  rows: GroupRollupSummary[];
  totals: { total; running; needsYou; failedUnread; unread };  // numbers, every group of the machine
  groupCount: number;     // groups with total > 0, also those not in rows
  unreadPending?: number; // threads whose unread state is not known yet
  omittedCount?: number;  // only for a machine without this capability: threads the counts miss
  stale?: boolean;        // the machine is offline: these are its last known counts
};
type GroupRollupSummary = {
  groupKey: string;       // opaque
  kind: "thread" | "bot" | "project" | "other";
  ownerThreadId?: string; ownerNodeId?: string; // kind thread. ownerNodeId: launched from that machine
  ownerMissing?: boolean; // the owner on this machine is archived or deleted
  botId?: string; projectId?: string;
  // running includes queued. A thread that needs you is not counted as running.
  total: number; running: number; needsYou: number; failedUnread: number; unread: number;
  latestActivityAt?: string; latestSeq: number;
};
```

- `failedUnread` is part of `unread`. Never add the two.
- Several rows can name the same owner: one per machine its threads run on, and on one machine a second one when a thread was
  launched from another machine that recorded this one as its own. Add them.
- A row replaces the row with the same (`nodeId`, `groupKey`). `total: 0` removes it. `cards_reset` with a
  `machine` removes that machine's rows.
- A `reset` frame for a machine always follows that machine's `cards_reset`. A new `epoch` always comes with `reset: true`.
- Per machine and epoch, a frame never has a lower `seq` than an earlier one on the same connection, so a client may ignore a
  lower one. A page from a linked machine is numbered as the rows this host has sent on its own, although its rows can be newer.
- A linked machine without a frame has not reported yet. Show its counts as unknown.
- When an owner is archived, deleted or restored, its group's row is sent again with the new `ownerMissing`.
- Changes arrive as `group_rollups` without `reset`, at most one frame per machine every 500 ms.
- A reset carries at most 500 rows: groups that own a sent card, then bot, project and other groups, then the most recent.
  Any other row arrives with the page or live change that sends its owner's card, or when it changes.

### 3. One group's threads

```json
{"type":"subscribe_cards","subId":"g1","after":null,"includeRemote":true,
 "projectPage":{"kind":"group","groupKey":"thread:abc","nodeId":"node-b","filter":"completed","limit":25,"before":null}}
```

- One-shot read with a fresh `subId`, as `children` is. `filter` is `all` (default), `active` or `completed`.
  `completed` is everything that is not running, queued or needing you. `limit` is 1..=100, default 25.
- Answer: `card_changed` per card, newest update first, `group_rollups` for groups those cards own, then one
  `card_page` whose single page has `groupKey`, `before`, `totalCount` and `remaining`. `before: null` ends it.
- `remaining` is exact for the first page and may drift by threads that moved while paging. `before` decides whether more
  exist.
- Errors end the read with `error` and the `subId`: `bad_frame`, `remote_unreachable` or `remote_outdated`.

### 4. Group read

```json
{"type":"mark_group_read","reqId":"r","clientRequestId":"k","groupKey":"thread:abc",
 "untilSeq":812,"epoch":"<epoch of the row>","machine":{"nodeId":"node-b","name":"B"}}
```

- `untilSeq` is the `latestSeq` of the row the person saw. It covers only direct members of that group on that
  machine whose newest news is at or below it. A thread with later news stays unread.
- Result: `command_result` with `value.groupRead: { groupKey, marked, unread, latestSeq }`, and one `group_rollups`
  frame. Cards the client already holds also get their usual `card_changed`.
- An unknown group, an `untilSeq` above the current sequence or another epoch is refused with `invalid_request` and changes
  nothing. Do not retry automatically. Show the current row and let the person choose again, with a new
  `clientRequestId`.
- The request is idempotent within one epoch. An offline or older machine answers `remote_unreachable` or
  `remote_outdated`.
- For threads that are not one whole group, use `mark_read_many` (#7336) or `mark_read`. Both move the group counts too.

## Test plan

The plan was to show each test failing before the code that satisfies it. That did not happen: the tests were written
beside the code and first ran against finished code. Verification Proofs lists what was done to check that they can fail.

- Rollups after a random sequence of create, run, finish, fail, read, archive, delete and reparent equal a full scan.
- 100,000 rows: bootstrap returns at most budget + active cards, and its counts equal a full scan.
- Reopen, a missing table, a damaged table row and an append by an older build all end with exact counts.
- Group read: news above `untilSeq` stays unread, including news that did not move `cardSeq`. One frame goes out.
- A linked machine with more than 1,500 threads reports exact counts, and its deep pages come from the owner.
- Older clients: the existing `project_pages` tests pass unchanged.

## Plan audit

Independent review, Opus 5.6 (high), 2026-12-24, on the first version of this plan: no P0, nine P1, nine P2.
All P1 findings changed the plan. They are decisions 4 to 7 and 10 to 14 and the retry, reset and error rules of the
contract. One differs from the proposed fix: the reviewer wanted the remote group read on the RPC stream. It stays on
the thread stream with its own `ControlThreads` check, because the RPC route needs new host-core code.
Pre-existing and unchanged: a mark in `ui-state.json` names no log epoch, so a thread created again under a deleted id can
inherit a short stale mark after a crash.

## Code review

Independent review, Opus 5.6 (high), 2026-12-24, on `4e96a72516`: no P0, three P1, fifteen P2.

- P1: the background history scan now tells clients which threads turned out to be unread.
- P1: a thread that comes back into a group (unarchived, restored, moved) counts as later than any row a person has seen.
- P1: a linked machine's last row update is sent again when the stream dropped it.
- P2: twelve are fixed. One of them is a page from another machine that was older than what the hub already knew: the
  page's threads are watched first, the owner is asked once more, and a card the hub does not hold is numbered as of the
  question, so a later change wins.
- P2, changed differently: the hub watches 65,536 paged threads per machine, up from 4,096, and a thread paged again
  counts as new. A client is still not told when a thread falls out of that list.
- P2, kept: a group read is one transaction and holds the store lock while it runs, because the lane brief asks for one
  transaction. Its time for a group of 100,000 unread threads was not measured.
- P2, left to the lane that adds it: the shared TypeScript pager has no group page request yet. When it gets one, its cards must not
  be treated as temporary, and a card with an equal `cardSeq` must replace the held one.

Round 2, same reviewer, 2026-12-25, on `87266567b8`: no P0 and no P1 in this branch, and the three P1 of round 1 are fixed.

- P2, fixed: a bulk deletion no longer sends `card_removed` for threads the client was never sent.
- P2, fixed: the counts this host makes for older machines share one sequence, so a phone that replaces its subscription does
  not ignore the new counts.
- P1 and P2 in the phone apps already on goat2, reported to the mobile lane: both apps ask for cards before the hello, so
  a large host still builds most cards for that first request. Android also counts late cards of an old subscription.

## Merge with external jobs (#7302), 2026-12-25

This came after the code review, so the review did not read it.

- External jobs belong to the host that serves a card. A group page from another machine passed on the owner's
  `externalJobId` and `originClient` for a thread the hub does not hold. Such a card now gets this host's labels only
  (`RemoteCards::label_card`), as every held card does.
- `zeroIdleChildren` refuses `foldExternalJobs` with `bad_frame`, as it refuses the other rules that shorten the first
  answer. No client sends both.
- Each side added one host frame, so the frame counts in Rust, iOS and Android are 91.
- The hub's group methods are in `crates/goat2-mesh/src/remote_groups.rs`.

## Implementation notes

- The feed is its own loop in `crates/goat2-host-ws/src/ws/project_pages_rollups.rs`, with `_machines.rs` (linked machines) and
  `_reads.rs` (group pages, group reads, the rows a peer asks for). `project_pages.rs` gains one line.
- The first `cards_caught_up` does not wait for a linked machine that has not sent its cards. That machine joins later with its
  own reset, active cards and rows.
- A hub is sent the rows of the 5,000 groups that changed last when its link starts, and every change after that. `totals` and
  `groupCount` cover all groups. The rows of any other group arrive with the page that sends its owner's card.
- The shared TypeScript client keeps the rows (`packages/goat2-client/src/groupRollups.ts`: `watchGroupRollups`,
  `markGroupRead`). Web and desktop do not ask for the zero-idle answer yet. The iOS and Android apps do (#7319).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_2a_group_rollups` | Phase 2 lane 2A | host, hub, store, contracts, shared client | compiled and tested, pull request open, not landed |

## Verification Proofs

Linux, Rust 1.95, debug builds, umask 0022, 2026-12-25. Each line names the commit it ran on. `44eeecf5c9` is `f4ef747d92`
with one more commit of `goat2` merged (#7358), which changes the release build profile and no crate source.

| Command | Result | Commit |
|---|---|---|
| `cargo check --workspace --all-targets` | clean | `44eeecf5c9` |
| `cargo clippy --all-targets -- -D warnings`, the 13 changed crates | clean | `44eeecf5c9` |
| `cargo fmt --all --check` | clean | `44eeecf5c9` |
| `cargo test -p goat2-contracts` | 1,074 passed, 0 failed | `f4ef747d92` |
| `cargo test -p goat2-thread-store` | 556 passed, 0 failed, 2 ignored | `f4ef747d92` |
| `cargo test -p goat2-mesh` | 258 passed, 0 failed | `f4ef747d92` |
| `cargo test -p goat2-host-ws` | 786 passed, 0 failed, 1 ignored | `f4ef747d92` |
| `cargo test` for host-api, host-ports, host-peer, host-store and host-search | 1,141 passed, 0 failed, 5 ignored | `f4ef747d92` |
| `cargo test -p goat2-host-mesh` | 487 passed, 0 failed, 5 ignored (one earlier run failed, see below) | `44eeecf5c9` |
| `cargo test` for client-core and client-ffi | 1,579 passed, 0 failed | `f4ef747d92` |
| `cargo test -p goat2-host-core --lib` | 741 passed, 0 failed, 2 ignored | `f4ef747d92` |
| `cargo test -p goat2-host`, ten test targets | 698 passed, 0 failed, 2 ignored | `f4ef747d92` |
| Typecheck of contracts-rs, goat2-client, web and desktop | clean | `44eeecf5c9` |
| `pnpm --filter @goat2/client test` | 4,226 passed | `44eeecf5c9` |
| `pnpm check:ratchets`, `node scripts/check-discipline.ts`, `pnpm check:parity` | clean | `44eeecf5c9` |

- The ten `goat2-host` targets: admission, phone_ws, pen_links_two_hosts, ws_host, mark_read_many, core_behaviour,
  end_to_end, remote_thread_view, slot_cards and thread_actions.
- 100,000 idle children: built in 0.96 s, first answer 1.11 ms, one page 19 µs.
- First answer for 1,044 threads: 32,723 bytes zero-idle, 685,491 bytes with every card.
- The two-host rollup test passed 10 of 10 repeats on `44eeecf5c9`.
- One full run of goat2-host-mesh on `f4ef747d92`, while other builds loaded the machine, failed three `control_plane` tests:
  no leader was elected in time. This branch does not change that module. The next full run on the same commit passed, and
  so did 10 of 10 repeats of the three tests. The cause was not looked for, and `goat2` alone was not run.
- Six tests of goat2-host-ws were shown to fail when their fix is undone: page numbering, counts of an older machine,
  removals, cards refreshed together, job labels of a paged card, and the refusal of `foldExternalJobs`.
- With umask 0002, eight `cloud_auth` tests of goat2-client-ffi fail, on `0c1534da02` too.

One behaviour was wrong and is fixed. A page from another machine used the hub's held copy of a card, which could say read
while the owner's answer and counts said unread. A copy held since before the question now takes the answer's unread
state.

NOT RUN: the iOS build and its tests, an Android app build (only the unit test classes `Beta20FfiWire3HostFramesTest` and
`LaunchedThreadsWireTest` ran, 21 passed, with the stand-in bindings), a live app, a phone or a real Pen link, and any run
on macOS or Windows.

## Open Gaps

- The peer card link still replays every card of a linked machine when it connects without a cursor.
- The store still loads every card into memory at start, so start time and memory grow with the stored threads.
- Pages have no `unread` filter. The mobile lane asked for one as a later addition.
- The mobile apps ask for the zero-idle answer as soon as a host announces it (#7319), so landing this turns it on for phones.
  Until the apps wait for the hello, their first request on a connection is still the plain one, and a large host answers
  it with every launched thread. The apps were tested against the published shapes only. No phone has run against this host, and the iOS build was not run.
