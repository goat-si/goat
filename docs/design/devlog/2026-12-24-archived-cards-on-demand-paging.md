# Archived cards on demand

## Goal

Opening GOAT should not download archived threads. A client that supports archived paging gets its active cards at
connect and reads archived threads in pages when a person opens an archived list. Archiving and unarchiving move a
thread between the two lists at once. A client without the capability gets what it gets today.

Class C4 (wire contract, live feed). Base: goat2 at 0c1534da02.

## Baseline & Audit Evidence

Read from code at 0c1534da02 unless marked otherwise.

- quiet() requires archived_at to be none (crates/goat2-host-ws/src/ws/project_pages.rs:127), so no page ever holds an
  archived card back and every archived card is part of the first answer.
- Archiving a paged-out thread therefore grows the first answer. Reported by the origin thread's simulation: 3,251 cards
  before and 3,496 after archiving. A smaller run on a real host is in Verification Proofs.
- The sidebar's archived view filters cards the client already holds
  (apps/web/src/sidebar/ThreadSidebarGroupedViews.tsx:600-612).
- Settings > Archived threads does the same (apps/web/src/settings/ArchivedThreadsPage.tsx:38). It would go empty if the
  host only stopped sending the cards, so it moves to pages in the same change.
- Other readers need some archived cards. An archived bot worker's card keeps its ledger row out of the Tasks list
  (apps/web/src/bot-home/botActivity.ts:40-85). An open thread lists its archived side chats and subagents.
- A paged subscription cannot resume from a cursor (connection/dispatch.rs:39). The client sends a full subscription
  while pager.partial is true (packages/goat2-client/src/hostClient/connection.ts:201).
- The client first subscribes without optional fields and subscribes again when host_status names the capabilities
  (connection.ts applyCardsCapabilities). The first subscription is dropped, but some of its frames may already be out.

## Decisions

The first version of this plan failed its audit (see Plan audit). These are the decisions after it.

1. **Capability.** archived_pages/1 in phone_hello and host_status.archivedPages. The client opts in with
   projectPage {kind: "initial", archivedPages: true}. A host that refuses the field makes the client subscribe again
   without it. Peer links never set it, so a host still holds its peers' archived cards and can page them.
2. **What is held back.** An archived thread of its own, and an archived side chat or subagent whose chain of archived
   owners ends at such a thread. Still sent:
   - bots and bot work, including a thread that a bot launched on another machine. An archived worker's card is what
     takes its row out of the Tasks list.
   - tasks delegated to another machine, which the Agents panel lists.
   - every archived card that a sent card names as its owner, launcher, fork source or chosen parent, on the same
     machine, and what those name in turn. Notifications, moves and titles of a live thread look these up. A launcher
     on another machine is not followed: those lookups stop at the machine, and the card carries the launcher's title.
   So each card held back is reachable through a page or a lookup.
3. **Order of projection.** Project and launch windows are computed over all cards, archived ones included, and the
   archived cards are removed afterwards. Removing them first would change which roots count as part of a family, and
   the initial window would disagree with the later projectPage.next reads.
4. **Live rule.** A card held back stays held back while it is archived. When a card is live, everything held back that
   goes with it is sent: its side chats and subagents, and the archived cards it names. It does not matter how the client
   got that card. A card the client has stays live, so archiving an active thread sends that change once. A removal
   always goes out. The client drops the answer of a list that closed or a search it replaced, so the host tells cards a
   read sent from cards the live feed sent. Every read sends the family again, and so does the first live card of a
   thread that only a read brought.
5. **After a gap.** A released card can be lost with a dropped frame, and the held set no longer knows it. The catch-up
   after a cursor therefore finds what goes with each changed card in the index itself, for this host and per machine.
6. **Read race.** A read marks its cards as delivered and then sends them, while the live feed runs in another task. If
   the feed held back a change of the card before the mark, same cardSeq included, the read takes the card from the index
   again. After the mark the feed sends the change itself.
7. **Page read.** projectPage {kind: "archived", before?, limit?, query?, sort?, scopes?} answers the archived threads of
   this host and its linked machines, newest archive first (or newest created), 50 by default and 100 at most. The cursor
   is bound to the sort, query, scopes and remote flag. The page has archived: true. The side chats and subagents held
   back with a listed thread come in the same answer, beyond the limit. Lookup and title search bring them too.
8. **Summary.** Each full card_page has one page per machine with archived: true and the number of threads held back,
   made when it is sent, so no replacement loses it. The client keeps it out of its project windows. It makes
   pager.partial true, so the existing lookups (open route, spaces, sections) find archived threads.
9. **Client.** A separate module holds the archived windows. Each list opens its own window, because the sidebar and
   Settings can show different searches at the same time. A window reads again after a full answer or a machine's new
   summary, and drops answers that a newer read replaced. A read that a machine's reset cut off starts again. Cards that
   pages bring are not written to the cache.
10. **First answer.** The web client's first subscription waits up to 250 ms for host_status (launch_pages/3) and asks for
    what the host names. When the status is late, it asks for archived pages anyway, because waiting without them would
    send every archived card. Each host since paged subscriptions began refuses an unknown field with the subscription's
    id, so an older host costs one more round trip. The first build remembered the capability in the card cache instead.
    The real app showed that this did not work: that cache needs a signed-in account, and its key changes whenever the
    host restarts.
11. **Search.** With Archived Only on, the sidebar's search field searches archived titles on the host, and its arrows and
    Enter walk those rows. Without it, search is unchanged.
12. **Spaces.** One archived thread now makes the client's cards partial, so panes of deleted threads would never be
    removed. A lookup that the host answered without the card now counts as deleted, for this host's threads.

## Together with descendant folding

launch_pages/3 (foldDescendants, 2026-12-25) landed on goat2 first and holds back finished subagents and quiet launched
threads. Both rules run on one subscription. The folding set never contains an archived card, so each card has one owner:
folding decides first, then archived cards are taken out of what is left. Four points needed code:

- A linked machine's cards are projected on a path of their own when folding is on. That path now takes the archived cards
  out too, and the full answer carries the archived counts.
- A live change of a linked machine asks the archived rule first, also when folding is on.
- Folding counts the finished subagents of an archived thread. Their page is not sent while the client does not have the
  thread. It follows when a read, an unarchive or a subagent brings the thread.
- A held subagent that starts to matter goes out with the threads it names. An archived one among them is sent as well,
  with its side chats, and stays live from then on.

A client that is refused drops archivedPages first, then one folding step at a time.

## Plan audit

Independent review by Claude Opus 5.6 (high) of the first plan at 0c1534da02, by reading code: 0 P0, 4 P1, 7 P2, 6 P3.

| Finding | Answer |
|---|---|
| P1 archived side chats and subagents stranded once their owner was read | decision 4 |
| P1 catch-up after a gap skips the release | decision 5 |
| P1 the summary counted as a project window | decision 8 |
| P1 live threads lose archived threads they name | decision 2 |
| P2 delegated tasks and unclassified bot workers | decision 2 |
| P2 same-sequence refresh lost in the read race | decision 6 |
| P2 first subscription still sends every archived card | decision 10, changed after the run in the real app |
| P2 Spaces panes of deleted threads kept | decision 12 |
| P2 summary lost when card_page is replaced, machine leaving | decisions 8 and 9 |
| P2 held set must be separate from the project windows' set | own set per machine, cleared with the machine |
| P2 usage ledger names archived threads as CLI sessions | open gap |

## Code review

Independent review by Claude Opus 5.6 (high) of 02d2ce3f3a, by reading code: 0 P0, 2 P1, 2 P2, 6 P3.

| Finding | Answer |
|---|---|
| P1 a family is sent once, although the client may drop that answer | decision 4, tested by reading twice and then unarchiving |
| P1 Settings counts side chats of live threads as listed, so Show more can disappear | unseenArchived skips side chats and subagents |
| P2 a card_page for all machines does not refresh an open list | the open list reads again |
| P2 a machine's reset leaves an open list at Retry | decision 9 |
| P3 an archived chosen parent of a paged-out live thread | lookups and pages bring the archived cards a live card names |
| P3 bot work held back depending on machine order | the first answer collects every machine's bots before it holds anything back |
| P3 empty state hides Show more | the button stays while the host has more |
| P3 leaving Archived Only clears the live list's search results | a closing list withdraws only its own results |
| P3 catch-up misses the family of a removed owner | the catch-up treats a removal like an unarchive |
| P3 devlog out of date | this update |

Round 2 of the same review, on the fixes: 0 P0, 0 P1, 2 P2, 3 P3. Every round 1 item is fixed.

| Finding | Answer |
|---|---|
| P2 a live card after a dropped read comes without its family | decision 4, tested with a read and then a refresh |
| P2 family cards of a read can scan thread logs before the answer goes out | they use the index and the background scan, as the listed cards do |
| P3 a live card can miss the archived thread it names after a dropped read or a refresh | decision 4 |
| P3 no limit on the family cards of one page | open gap |
| P3 projectPage list returns archived threads without their family | open gap, no client uses it |

## Files

| Area | File |
|---|---|
| Tests with folding | crates/goat2-host-ws/src/ws/project_pages_archived_fold_tests.rs (new) |
| Rules, page read, held set | crates/goat2-host-ws/src/ws/project_pages_archived.rs (new) |
| Hooks | project_pages.rs, project_pages_hidden.rs, project_pages_list.rs, project_pages_terminal.rs, project_pages_fold.rs, project_pages_fold_feed.rs, cards_feed.rs, cards_answer.rs, cards_remote.rs, dispatch.rs |
| Contract | crates/goat2-contracts/src/subscribe/project_cards.rs, host_frame_status.rs, generated types |
| Client | packages/goat2-client/src/archivedPages.ts (new), projectPages.ts, hostClient/connection.ts, hostStatusFlags.ts |
| Web | sidebar/archivedThreads.ts (new), ThreadSidebarGroupedViews.tsx, ThreadSidebarList.tsx, settings/ArchivedThreadsPage.tsx, useThreadMux.tsx |

crates/goat2-host-core/src is not touched.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| goat/4f192cf0 (PR 7293) | archived paging | 567a100100, then merges of goat2 at 3cf5ebd1fd and 2dabcb1fe3 |

## Verification Proofs

### With descendant folding (merge of goat2 at 3cf5ebd1fd)

Run on 2026-12-24 on Linux, on the merged tree.

- cargo test -p goat2-host-ws --lib: 737 passed, 0 failed, 1 ignored. Five of them run foldDescendants and archivedPages on
  one subscription, for this host and for a linked machine that is there at connect or syncs later.
- The five fail when the folding set no longer asks what the archive leaves out.
- cargo test -p goat2-contracts, tests generated, project_cards, host_status, dev_import, pr_card_state and roundtrip:
  77 passed.
- cargo clippy --all-targets -- -D warnings for goat2-host-ws and goat2-contracts: clean.
- pnpm --filter @goat2/client test: 4158 passed. Web unit tests for host, sidebar, settings, thread mode, palette, spaces,
  bot home, agents and orchestration: 3092 passed. Both typechecks are clean.
- check-discipline, check-ratchets, check-surface-parity, check-web-i18n, check-client-parity-pairs, check-perf-guards,
  cargo fmt --check and check-layers: clean.
- NOT RUN: the web app against a real host after this merge, the other goat2-contracts tests, and an independent review of
  the merge.

### After the desktop look (merge of goat2 at 2dabcb1fe3)

One conflict, in the test fixture of useThreadMux.test.tsx, which keeps both sides. Thread mode, sidebar, host and archived
settings tests: 1120 passed, 1 failed. The failure is in failedMarks.test.tsx, which looks for a line of
crates/goat2-host-core/src/core/actor/support.rs that goat2 itself no longer has. The entry bundle check passes. The merge
changed no card paging code in Rust. NOT RUN after it: Rust tests and Clippy.

### Archived paging alone (e7168acd8a)

Run on 2026-12-24 on Linux. Results are for the final tree on e7168acd8a unless a line says otherwise.

- cargo test -p goat2-host-ws --lib: 719 passed, 0 failed, 1 ignored.
- cargo test -p goat2-contracts: 1033 passed, 0 failed, on the tree based on b0c18a7b07. After the merge and a comment
  change in project_cards.rs, only its generated and project_cards tests ran again, and they passed.
- cargo clippy -p goat2-contracts -p goat2-host-ws --all-targets -- -D warnings: clean.
- pnpm --filter @goat2/client test: 4142 passed. Web unit tests for host, sidebar, settings, thread mode, palette, spaces
  and bot home: 2839 passed. Both typechecks are clean.
- check-discipline, check-ratchets, check-surface-parity, check-web-i18n, check-client-parity-pairs, check-perf-guards,
  cargo fmt --check and check-layers: clean.
- The client and web tests for the round 1 findings fail on the code before the fixes (3 in archivedPages.test.ts, 3 in
  the web tests). The host test for bot work failed before every machine's bots were read first.

Real host, seeded with 62 archived and 3 active threads, first answer of one connection:

| Request | Cards | Archived | JSON bytes |
|---|---|---|---|
| paged, without archivedPages | 66 | 62 | 105,058 |
| paged, with archivedPages | 4 | 0 | 6,040 |

The web app against that host, in Light and Dark: no archived card at connect, 50 rows when Archived Only opens, the rest
after Show more, search answered by the host, and an unarchived thread back in the active list. The nightly host
0.1.0-nightly.20261224.2 refuses the new field with the subscription's id, as decision 10 expects.

- NOT RUN: a real second machine. Remote paging is covered by host tests with a simulated peer.
- NOT RUN: macOS, Windows, the desktop app and the native phone apps.
- NOT RUN: an independent review of the changes made after round 2 (the answers to its P2 and P3 findings, and
  decision 10).

## Open Gaps

- The phone apps do not opt in. They keep receiving archived cards.
- The usage ledger names an archived thread that is not loaded as a CLI session.
- When a machine with a bot syncs for the first time during a connection, archived threads that bot launched on other
  machines stay held back until the next full answer.
- A page's limit counts listed threads. Archived side chats and subagents that belong to them come on top, without a
  limit of their own, and come again with every read.
- projectPage {kind: "list"} returns archived threads without their side chats and subagents. No client uses it for them.
