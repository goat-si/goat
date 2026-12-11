# Thread find (Cmd+F): flicker while searching, viewport not held when find closes

## Goal

Searching a thread with Cmd+F keeps the reader's place: the view moves only to bring the selected match into view,
does not jump while older pages load or the live run streams, and closing find (Escape or the close button) leaves the
viewport where the reader was instead of following the live end.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `6a2386c01f9`.

- Reported (owner, 2026-12-12, screen recording): with find open on a long running thread (query "qr", 14/14), the
  timeline jumps by about a page three times in 5 s with no input (single-frame moves at 0.67 s, 1.76 s and 4.13 s,
  measured from per-frame differences) and ends at the live end; the active match is not visible in any frame.
- Observed (browser regression on the baseline, full app over the fake host, 200-turn thread with uneven rows and a
  live stream): typing a query that matches the last answer while the reader is at the end leaves the match about
  11,500 px below the viewport after find reads one older page; the match is never revealed.
- Inferred from code at `6a2386c01f9`:
  1. `apps/web/src/timeline/ThreadFind.tsx:60` reads older pages as soon as a query is set, while
     `apps/web/src/components/chat/MessagesTimeline.tsx:1479` turns visible-content anchoring off for find, so each
     page pushes the rows under the reader down by the page's height.
  2. `apps/web/src/components/chat/useThreadFindNavigation.ts:167` pins the match against paging only when it was
     revealed during a load; with anchoring on, its restore (`:76`) corrects a second time.
  3. `apps/web/src/timeline/ThreadFind.tsx:63` derives the opening match from the viewport anchor on every render,
     so an earlier match arriving with an older page takes the selection (the view jumps to it unasked).
  4. A list `scrollToIndex` still in flight when a page lands re-anchors on the jump's stale index (LegendList
     3.3.5 `prepareMVCP` uses `scrollingTo.index` as its anchor); `useThreadFindNavigation.ts:157` used such a
     jump even for a rendered match, and a reveal pass during the jump marked the match revealed before it landed.
  5. `apps/web/src/components/chat/timelineViewport.ts:261` re-arms follow on any end report while find is open,
     although `MessagesTimeline.tsx:290` forces live follow off; closing find then enables the end pin
     (`useTimelineEndPin.ts:93`), which snaps a reader more than a viewport away to the bottom as text streams.
  6. `apps/web/src/components/chat/ThreadFindBar.tsx:104` searches every IME composition step ("ㅋ", "큐", ...).

## Decisions

- Keep visible-content anchoring on while find is open, as outside find.
- Remove the paging pin; a rendered match is reached by scrolling the scroll node by its measured distance (no pending
  list target); a reveal finishes only after its own jump lands; a jump that ends with the match's row off the DOM
  jumps again to the row's current index, at most twice. After a reveal, a settle window (30 frames, at most 5
  corrections) keeps the match in view while rows measure; reader input in the timeline ends it.
- The match find opens on becomes the selection, so older matches only change the count.
- `useTimelineFollow` takes `suspended` (find open): end reports do not re-arm follow; closing find (same thread)
  follows the live end only when the reader is at the end, else stays released. A thread switch keeps that thread's
  own opening follow.
- The find bar shows a composition but searches it once it commits.

## Branches & Commits

- Branch `goat2_fix-cmdf-find-flicker-scroll-anchor`: fail-first tests, then the fix (see the pull request).

## Proofs

- Fail-first, on the baseline sources: `threadFindScroll.browser.test.tsx` "a match typed while older pages load"
  fails (active match not painted); `useTimelineFollow.test.tsx` "keeps follow released while find is open" fails
  (follow re-armed); both `ThreadFindIme.test.tsx` cases fail (each composition step searched).
- After the fix: the browser file passes 3/3 in three consecutive runs; find, follow, shortcut and IME unit suites,
  the timeline, bot chat and agent browser suites (24 files), the find-bar end-to-end spec (10 tests), the web
  typecheck, `pnpm run check:ratchets` and `pnpm run check:i18n` pass.

## Review round 1 (2026-12-12)

Independent review (Codex gpt-6.1-terra, high) of `82f282b5204`: APPROVE, no P0/P1. Two P2s fixed forward before
the pull request opened:

- The pinned opening match took over before a search result's message loaded from an older page. The pin now waits
  until the start message is loaded (or no older page is left). Proof: `ThreadFindStart.test.tsx` fails on
  `82f282b5204` (selection stayed on the loaded page's match) and passes after.
- Reader input ended only the settle window, so a pending jump or its retry could still pull the view. Reader input
  in the timeline now yields the current search until the next step or query. Proof:
  `useThreadFindNavigation.test.tsx` fails on `82f282b5204` (a second jump after the reader scrolled) and passes
  after.
- Size anchoring stays on during find: turning it off let rows measured after an older page landed shift a reader
  who had scrolled away; the settle watch keeps the match in its band instead.

Follow-up (observed, not in scope): outside find, a reader a few hundred pixels above the live end of a streaming
thread loses their row when an older page lands (2,000 px and more in the same harness without find).
