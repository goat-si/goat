# Server-side folding of finished subagents and quiet launch groups

## Goal

A desktop window on a host with thousands of threads receives the cards it can show, and page counts for the rest.
Opening a thread loads its finished subagents. A closed launch group still shows its exact thread count, dots and
unread state.

## Baseline & Audit Evidence

Baseline `origin/goat2` = `0c1534da02` (2026-12-24).

- Reported by the coordinator: a host with 3,534 cards sends 3,251 cards (6.69 MB of JSON) in the first answer. 2,390
  of them are finished subagents. 59% of one coordinator's quiet launched threads once had a subagent.
- Read in code: `quiet()` (`crates/goat2-host-ws/src/ws/project_pages.rs:119`) requires `kind == User`, no `parent` and
  `children.total == 0`, so a finished subagent and a launched thread that ever had one are always sent.
- Read in code: `folded_launcher` (`project_pages.rs:168`) refuses a thread that any other card names (`family`), and an
  unread thread, because clients count unread dots from the cards they hold.
- Read in code: `ChildCounts` (`crates/goat2-contracts/src/card.rs:182`) already carries running, needs-you, failed, done
  and total counts of a parent's subagents. A parent row does not need the subagent cards for those numbers.

## Contract

Capability `launch_pages/3` in `phone_hello.hello.capabilities`, and `host_status.descendantPages`. Every new field is
omitted when it is false or zero, so frames to a client that does not opt in are byte-identical.

- `projectPage.initial.foldDescendants` opts in. It implies `crossMachineLaunchChildren`.
- `projectPage.children.subagents` reads the finished subagents of `parentThreadId`, 100 at a time.
- `projectPage.children.unreadOnly` reads the unread threads held anywhere under one launcher, for "Mark all as read".
- `ProjectCardPage.subagents` marks a page that counts subagents. `ProjectCardPage.unreadCount` counts the unread
  threads held in a launch group, including those held under another held thread.
- `card_page.update` merges the listed pages into the ones the client has. The host sends it when a held set changes.

## What the host holds back

A card is held when all of these are true.

1. It is at rest: idle or failed, no run, request, resend, queue hold, start hold, run stop, provider wait, background
   process, pin, snooze, wake, fence, "active" settle override, organized parent or archive mark, and
   `children.running` and `children.needsYou` are zero.
2. It is not an unread failure (a failed run or a failed workspace preparation). Those stay visible in every group, so the
   red dot is always counted from a real card.
3. It has a place to be found again.
   - A subagent has its parent card on the same machine, and that parent is not a bot.
   - A launched thread folds under a live row by the client's own rule. The row is its launcher itself: a launch of a
     subagent stays a card, because the sidebar files it under the subagent's owner and the subagent's own details list
     it too. The row is filed under the same project (on another machine, the same repository), because a view of one
     project filters before it folds. Unread work is not held under a snoozed launcher, however deep.
4. No visible card names it as parent, launcher, fork source, side chat owner or organized parent. A visible card keeps
   everything it names visible, all the way up, so an active descendant always shows its ancestor chain.
5. Its chain of owners ends at a visible card. A loop in copied records stays visible.

Bots' own workers, delegated tasks on other machines, side chats, forks, organized threads and archived cards are sent as
before. A launcher with a row of its own keeps its 10 newest quiet launched threads. A launcher inside another group gets
only its page.

## Counts

The page describes only what the host holds: `remaining` counts the direct threads of the group, and `unreadCount` the
unread ones including those held under another held thread. The client adds that to the cards it has. Rules 1 and 2 mean a
held thread is never running, waiting on a person or an unread failure, so the client's own running, needs-you and failed
counts are complete.

This departs from the brief, which listed `running`, `needsYou` and `failed` as page fields: they would always be zero. A
whole-group total on the page would need a new page for every status change of a visible child and would race with the card
that caused it. The plan audit judged this sound.

## Live changes

The feed keeps one held set per subscription (`project_pages_fold.rs`). Live changes, the delta after an overflow, the
changes after restart recovery and the delta of another machine all go through the same transition.

- A changed or refreshed card stays held while the hold rule still allows it, and only the count moves. Otherwise it goes
  out, after the held cards it names.
- Every card that goes out by any path (live, page read, lookup, search, list) brings the held cards it names.
- A launcher that is archived or moves to another project releases its held launched threads. A settled one releases the
  unsettled, a snoozed one the unread.
- A removed card releases what is held under it.
- Each change marks its group. One `card_page` with `update` follows within 100 ms, after any coalesced cards. Until then
  a released card can be counted twice.
- After an overflow the feed sends again the cards it released and every page, because their `cardSeq` did not move.
- A peer that syncs late, starts over or leaves is projected again over the cards still held. When an overflow drops
  that projection before its `cards_caught_up`, the recovery resets the peer and projects it once more.
- A `cards_reset` is queued under the lock of the held set, and so is every read. The feed remembers which cards went out
  since the last reset, so a projection never holds a card the client just received.
- A page is built and queued under the lock of the held set, so an older count never follows a newer one.

## Client

- The desktop client holds a connection's first full cards subscription until `host_status` arrives, for at most 250 ms.
  Before, every connection asked for the unpaged answer first and for the paged one after `host_status`, so the host built
  and sent both.
- It asks for `foldDescendants` only after this connection's `host_status` offers it, and steps down one level at a time on
  `bad_frame`.
- An answer to a page read counts at once, even when the view that asked is gone or another machine started over
  meanwhile, because the host sends those cards once. A read that times out starts the subscription over. After a
  second timeout the connection falls back to `launch_pages/2`.
- `ProjectCardPager` keeps subagent pages apart from launch pages. A watched thread with held subagents loads all of them,
  and a first page of launched threads when none was sent.
- The sidebar adds held threads to the count, dots and legend, passes held unread counts into the fold and its cache key,
  and draws a group whose threads are all held. Opening such a group loads its first page.
- "Mark all as read" and "Clear read" load the held unread threads first, then mark each one.
- A launcher hidden from Projects loads its held threads, because they are rows of their own there.

## Consumers of subagent and launched cards

| Consumer | Needs | Kept by |
|---|---|---|
| Parent row's running state | running children | `children.running`, and running cards are sent |
| Requests, keep-awake, notifications | active or waiting cards | rule 1 |
| Agents panel, timeline rows, composer banners, shortcuts | all subagents of the open thread | load on watch |
| Thread details, "Launched" | launched threads of the open thread | held count in the total, "show more" reads a page |
| Orchestration Board | every member's status, tokens and cost | lookup of missing members while the Board is open |
| Bot home and inspector | a bot's direct workers | bots' workers are never held |
| Archived threads page | archived cards | archived cards are never held |
| Search, links, Spaces, sections | one card by id | existing `lookup` when `pager.partial` |
| Tray recents | newest finished threads | a row's 10 newest launches are sent. See Open Gaps |

## Mobile

iOS and Android do not send `foldDescendants`, so their cards frames do not change. The hello and `host_status` carry one
more capability, which both ignore. `goat2-client-core` parses the new optional fields through `goat2-contracts`.

## Plan audit (Opus 5.6, high): FAIL, 0 P0, 7 P1, 6 P2

| Finding | Outcome |
|---|---|
| P1 the first answer on each connection is still unfolded | first subscription waits for `host_status` |
| P1 a cancelled or timed-out read loses cards | answers count at once, resets drop only that machine's cards, timeouts resubscribe |
| P1 project views hide held threads | same project rule, and hidden launchers load their pages |
| P1 overflow recovery needs the live transitions | one transition for every path |
| P1 held unread must enter the fold | `heldUnseen` in `decide()`, and the partition's key and signature |
| P1 "Launched" and the Board missing | both read what is held |
| P1 reads must deliver named cards | done for every kind of read, tested |
| P2 wording, settled held launcher, new cards naming held ones | in the rules above and in the host's model test |

## Code review (Opus 5.6, high) of the first commit: PASS, 0 P0, 0 P1, 7 P2

| Finding | Outcome |
|---|---|
| P2 cards held again after a peer restart are sent by an overflow resend | `resend()` leaves out held cards, and the model test resends |
| P2 a held owner is lost when a peer restarts before the first `cards_caught_up` | that machine's changes are not applied before its reset |
| P2 a full reset cancels reads the host already answered | reads stay open, and their cards and pages join the full answer |
| P2 repeated read timeouts resubscribe without limit | second timeout falls back to `launch_pages/2` |
| P2 "Launched" counts a subagent's launches it cannot list | a subagent's launches are never held |
| P2 the virtual list can keep an old count | launch pages are part of `extraData` |
| P2 "Mark all as read" can leave nested threads | an unread read returns every held unread thread |

## Final review (Opus 5.6, high) of `a1ea498d49`: PASS, 0 P0, 0 P1, 3 P2, 3 P3

| Finding | Outcome |
|---|---|
| P2 a read during a new full answer loses a card the client still shows | it counts as part of that answer at any `cardSeq`. The new test failed before the fix |
| P2 a read between a reset and the next projection is counted twice | resets and reads share the held set's lock, and released cards are not held again |
| P2 an overflow during a late peer sync loses that projection | the peer is reset and projected again |
| P3 a peer that arrived unseen before the first `cards_caught_up` is not projected | projected like a cold one |
| P3 a large unread read counts against the send budget | it counts as one burst |
| P3 missing tests | tests for the late sync and the unseen peer, and reads after a reset in the model test |

## Test plan (red first)

- Host: finished subagents and launched threads with past subagents are absent from the first answer. Running, waiting and
  unread-failed ones are present with their ancestors. Counts from cards plus pages equal counts from the full answer, on
  a generated tree with several seeds. Paging returns every held card once. A client without the flag gets the same bytes.
  Live reveal, read refresh, archive, settle, snooze, removal, overflow, late peer, peer reset and peer departure.
- Client: negotiation and fallback, page merging, load on watch, unread loading.
- Sidebar: count, legend, unread lift and a group with no loaded child.

## Verification Proofs

Run on Linux at `60389cc7f0`, the merge of this branch with `goat2` `ad85f5ca06`.

- Synthetic host with 3,495 cards, 2,390 of them finished subagents (`a_fleet_like_the_measured_one`, measured at
  `a1ea498d49`). First answer without the capability: 3,016 cards, 2,008,102 JSON bytes. With it: 66 cards, 54,870 JSON
  bytes. The merged head passes the same test, which requires at least 20 times fewer cards and 15 times fewer bytes.
- `goat2-host-ws`: 728 passed, 1 ignored. `goat2-contracts` (lib, generated, project_cards, host_status): 283 passed. All
  1,033 of its tests passed at `a1ea498d49`. `goat2-client-core` lib: 751 passed.
- `goat2-host` `admission` and `phone_ws`: 49 passed. They needed `LIBRARY_PATH` set to GCC 13's folder to link here.
- Clippy with `-D warnings` on `goat2-contracts`, `goat2-host-ws` and `goat2-client-core` (lib and tests): clean.
- `@goat2/client`: typecheck clean, 4,137 passed. Web: typecheck clean, 981 passed and 1 skipped in the sidebar, agents,
  orchestration and threads folders.
- Ratchets, parity, oxlint, discipline, layers and `cargo fmt --check` pass. `goat2-host-core/src` has no changed lines.
- Red first: the model test and the two new websocket tests fail with their fixes disabled, and the new client test fails
  without its fix.
- Independent review covers the branch up to `a1ea498d49`. The later fixes and the merge were not reviewed again (two
  rounds at most, `AGENTS.md`).

NOT RUN: the live app and a real mesh. The measured production host. macOS and Windows. The iOS and Android builds. The
rest of the web and `goat2-host` suites. `cargo test --workspace`. `scripts/disk-preflight.sh` refused this machine
because it has no kache, and the builds ran without it.
