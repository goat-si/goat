# Project card windows

## Plan and audit

At `9c0b9e1923acd0bf553821e501e085d21205bff7`, the web project preview changed
to all rows on one click (`apps/web/src/sidebar/ThreadSidebarProjectsView.tsx:604`).
The web and phone boot paths at `packages/goat2-client/src/hostClient/connection.ts:67`
and `packages/client-runtime/src/goat2/shellMethod.ts:764` both asked for every card.
The store's cursor at `crates/goat2-thread-store/src/store/read.rs:113-141` is a
change position. It cannot also locate the next page in a project.

Astra and Grok plan reviews passed after revisions. Treat unloaded references as
unknown during reconciliation, resolve machine-qualified search and selected rows
directly, inspect attention overlays and restart partial sessions cursorless.
Reviewed #5982 before changing the sidebar and left its project lookup intact.

## Implementation

- `189984956b` adds an optional top-level `subscribe_cards.projectPage`. Older
  hosts ignore it. Without an initial `card_page` before `cards_caught_up`, clients
  use the complete legacy answer and issue no terminal reads. Old clients retain
  the existing full feed. A terminal read has its own subscription ID and ends
  at `card_page`. The live subscription alone moves the change cursor.
- `e192800f32` tracks per-machine/project coverage, cancels stale requests, and
  skips partial shell baseline persistence. Lookup and title search leave the
  browsing position unchanged. `34ed1ca4e8` protects read positions and Spaces.
- `78a9aa6ffd` and `ac0170b6e8` show ten ordinary rows by default and twenty more
  per step, with collapse, retry and Show less. Web honors saved preview sizes.
  Explicitly pinned, running, queued and needs-you rows and selection retain their
  own visibility. The existing older-settled shelf remains available.
- Selection scans the in-memory card index. The limit bounds transfer and client
  hydration of ordinary project roots. It does not bound host index scan cost
  or the number of priority, family, bot, snoozed or unassigned cards.
  No storage migration or host-core changes. Dropping the opt-in restores the full stream.

## Observations

Before the change the 1,000-card WS test failed with 1,000 project rows and
630,377 bytes. The same test with paging measured 630,383 bytes for a legacy
subscription and 7,200 for 10 rows plus metadata. These are JSON frame bytes.
Chromium rendered 10 then 1,000 rows on the old project view in 75.7 ms to
mount and 610.1 ms to expand. Mobile Home returned 1,000 instead of 10.
The client RED at `b6b11948fd` caught the missing opt-in. The read-state test
also reproduced loss of a manual unread mark outside the window.

Chromium with 1,000 preloaded cards rendered 10, 30, 50, then 10. One run
measured 136.9 ms to mount and 78.6 ms for the first click. The separate
HostClient browser fixture rendered the ten-card bootstrap in 50.3 ms and
issued one selection read plus two next-page reads. These are single local
measurements on a busy machine, not latency thresholds. The all-loaded mount
did not improve. See `apps/web/src/sidebar/sidebarPaging.browser.test.tsx`.

The Release Hermes Dev build succeeded locally. Device access was disabled
on the build host. Removed the temporary iOS build and DerivedData.
NOT RUN: paired simulator and screenshots on this machine. The coordinator
owns before and after verification on the machine with device access.

An additional live probe used the debug `goat2-host` on an isolated data
home with Replay (dev). Created one Atlas project and 1,000 empty user threads
through `start_thread`. On the same socket the legacy answer had 1,000 project
rows and 942,874 JSON bytes in 33.3 ms. The opt-in answer had 10 and 11,063
bytes in 8.9 ms. Fifty sequential next reads returned all 1,000 distinct IDs,
with no repeats and zero remaining. These include different fixture values
and envelope sizes than the Rust test. The scratch host required forced exit
at the end of its shutdown grace period. The probe directory was removed.

`5b9753c57d` serves bounded initial, remote and reset answers and terminal
page reads. The first-visit test for five large projects reproduced five
open previews. With no saved preference, large workspaces initially open
three and keep the selection visible. An explicit expand-all still works.
The focused preview and collapse checks then passed 28/28.

## Build checks

- `cargo test --locked -p goat2-host-ws` passed 481 tests. One existing
  benchmark was ignored. The contract suite passed 863 tests. Replaced the
  hidden set's lock expectations with the existing poisoned-lock recovery
  pattern for the Rust ratchet.
- `pnpm --filter @goat2/client test` passed 2,435 tests. The focused runtime
  suite passed 211 on rerun. One preceding run had a live batching assertion
  fail. Its unchanged file passed 4/4 in isolation.
- The mobile Home, navigation, projection, legacy shelf, inbox and catalog
  checks passed 238 tests. The React Compiler reported no bailouts on seven
  mobile production files.
- Web sidebar tests passed 249 before the extra first-visit case. The lazy
  settings route timed out once at default concurrency. Two workers passed.
  The typecheck and workspace Clippy completed successfully.

## Independent code checks

Astra traced missing history controls in Status and None and cold file, diff
and terminal popouts, then found that unscoped matches could hide a selected
project. `c92a8bf549` and `a23906776a` apply project and machine filters
before ranking and add the missing reads. Two grouped-view tests and three
browser popout tests failed first. The five grouped suites then passed 24
tests, and the popout browser suite passed 11.

Grok identified a 20-hit ceiling on title searches and unbounded idle
unread cards. The failing WS checks observed no continuation and 31 cards
instead of 11 including a local fixture. Search now returns an independent
continuation and remaining count. Web and mobile request it only on demand.
Ordinary unread completions count toward the window, while outstanding
requests and active work remain visible. Both UI regression fixtures
reproduced 31 rows before the fix. The short-query and unread checks pass
in the focused web and mobile tests.

The installed-dependency web flat check reported eight unrelated Tailwind
gaps. The same coverage check on archived `9c0b9e1923ac` sources gave
byte-identical diagnostics after replacing a new ungenerated cursor class.
A combined Rust run was interrupted at the unrelated mesh socket test
`pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once` after
more than two minutes. No transport changes were made.

On `32e5ea80b2`, Grok confirmed both corrections. Astra confirmed Status,
None and popouts and identified one more scoped-search case. A peer with
only five threads sends no continuation, so deriving message scope solely
from unfinished pages omitted that peer. The last regression failed before
the alias fix, then the three focused suites passed 24 tests. The search
adapter now includes every physical project represented by the scoped
shells, including fully loaded peers. No third independent review round.

## Fast gate follow-up

On PR #5998, the entry gate on `72efc2873701` measured 1,429,923 gzip bytes
against 1,428,000. Reproduced locally with `node apps/web/scripts/check-entry-bundle.mjs`.
After syncing `545de78fff` and retaining both adjacent client-runtime exports, the
entry still exceeded its limit, as did threads with a terminal drawer. Workspace
only mounts the sidebar rail menu when opened, so `apps/web/src/surfaces.shell.ts`
now preloads it at idle via the existing deferred-dialog loader. The entry measured
1,426,136 gzip bytes and the terminal start 2,958,341 of 2,960,000. No ceiling
changed. Both compiled and plain menu tests now wait for the initial import
before checking the original portal, keyboard, focus and reopen assertions.
The six isolation and catalog tests and 52 focused shell tests passed.
