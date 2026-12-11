# Perf-R6a: clients opt in to folded settled turns

Lane: Wave 4 Perf Batch A, item PR-053. Base: `origin/goat2` @ `22663447dd4`. Builds on Perf-R3, which taught the host
to fold settled turns on a fresh replay (`crates/goat2-host-ws/src/ws/replay_fold.rs`).

## Problem

The host can leave the work of settled turns (reasoning, tool calls and output, commentary) out of a fresh
`subscribe_thread` replay and describe each folded range in `thread_caught_up.foldedTurns`, but no client asked for it:
`planThreadSubscribe` never set `foldSettledTurns`, so every thread open replayed every line of every turn in the
replay window. The web timeline then hid most of those lines behind "Worked for ..." rows anyway.

Turning the flag on alone would have been a regression: a folded turn's work lines are not on the client, so
`deriveTurnFolds` found nothing to hide and drew no fold row, leaving the turn with no way to open its work.

## Change

Client (`packages/goat2-client`):

- `planThreadSubscribe` (`commandDispatch.ts`) sends `foldSettledTurns: true` on every thread subscribe.
- `ThreadView.foldedTurns` (`hostStore.ts`) holds the replay's digests. A cursor resume sends none and keeps them; a
  reset or fresh replay starts from `emptyThread` without them.
- `expandFoldedTurn` / `HostClient.expandFoldedTurn` load one folded range with `read_page` (newest first, 500 lines a
  page, `threadSync.ts` `foldedTurnReadPage` / `nextFoldedTurnBefore`). The pages live in `ThreadView.foldPages`,
  apart from scroll-back's `pageReqId`, so `hasOlder` and the older-history control are untouched. Merged lines set
  `loadedOlder`, so live trimming does not undo an expansion. When the range is loaded the digest is dropped. A failed
  page keeps its place, and the next click retries from there.
- A reconnect (`freshThreadSubscriptions`) drops pages in flight (their answers are lost) and keeps the digests.
- The cold-start cache saves the digests whose range reaches the cached tail of lines and restores them
  (`snapshotCache.ts`, `cacheHydration.ts`), as the contract asks of clients that keep replayed lines across restarts.

Web (`apps/web`):

- `deriveTurnFolds` (`turnFolds.ts`) takes `hostFoldedTurns`. Such a turn always gets its fold row, even with nothing
  local to hide and when it would otherwise show unfolded (interrupted or failed), because the row is the only way to its
  work. The row shows the host's run time (`durationMs`).
- Opening the row, by a click or a disclosure remembered from an earlier visit, calls the client
  (`useDeferredWorkLoading`'s host branch). The row shows the work skeleton while pages arrive and "Couldn't load work.
  Click to retry." on failure.
- A turn the host folded that settled without any answer has nothing left to draw. Its row sits right after the prompt
  that started it. A run started without a prompt has its row placed before the first entry drawn after its start
  (`run.started` time from the view's lines). Either way the row lands on an entry of a later turn, which exists
  because the host never folds the latest turn.
- Thread find treats folded turns as more to load (`threadFindHistory`). With the bar open on a query, it loads the
  folded turns' work newest first (a failed one is retried first), then older pages. Their lines then land in the find
  index like any other.
- Fold pages are named by a short client id (`newId()`, then `id:before`), so a long remote thread key or run id
  can never push a reqId past the contract's 256 characters.
- Plumbing: `ThreadColumn` and the agents panel pass the view's digests, pages and loader through `V1ThreadTimeline`
  (a stable trampoline callback) to `MessagesTimeline`. Bot chat filters fold rows out and needs nothing. The lifted
  `MessagesTimeline.tsx` adaptation is recorded in `rowsFilter.test.ts`.

Mobile (`packages/client-runtime`) subscribes on its own path and does not opt in yet.

Demo host (`apps/web/src/host/fake-host/fakeFold.ts`): a fresh `subscribe_thread` with `foldSettledTurns` folds the
same item types the real host folds, so the browser demo and e2e show the real flow. Demo logs carry no checkpoint
lines, so there a turn counts as settled at its own `run.finished`.

## Verification

- RED on the base: 11 new client tests failed (subscribe frame, digest keep/reset, paged expansion, error retry, reconnect,
  cache save and restore, page planning). The 3 new web tests failed too: without host digests a folded turn had no fold
  row (`["r2"]` instead of `["r1", "r2"]`).
- GREEN: `pnpm --filter @goat2/client test` 205 files / 1977 tests passed; `turnFolds.test.ts` and `rowsFilter.test.ts`
  pass. The full web unit suite and gate results are in the PR body.

- E2E (`apps/web/e2e/fold-settled-turns.spec.ts`, demo host, Light and Dark): every `subscribe_thread` sends
  `foldSettledTurns: true`. The settled first turn keeps its "Worked for 4m 12s" row and no `read_page` goes out.
  Opening the row sends `read_page` and draws the work ("Used 1 tool, changed 1 file, and ran 2 commands"). 2 passed.

NOT RUN: a live app pass against a real host with a long thread; mobile, which does not opt in.

## Review

Round 1 (Codex `gpt-6.1-terra`, high): REQUEST_CHANGES with two P1s, both fixed red-first. First, a turn folded
without an answer had no row to open it. Second, thread find never searched folded work. Its P2 (reqId collisions) was
fixed by naming the thread in the reqId.

Round 2 (same reviewer): REQUEST_CHANGES with one P1. A folded answerless run with no prompt still had no row.
Two P2s: the thread-named reqId could pass 256 characters for long remote keys, and find retried a new fold before a
failed one. All three are fixed red-first in the final commit. The review rules allow two rounds, so these fixes were
checked by the new tests and the gates below rather than a third review.

## Hotfix: thread find and the long-thread perf test (2026-12-12)

The full CI run on the landed change failed two Chromium files.

- `threadFindScroll.browser.test.tsx`: the reader's match jumped by thousands of pixels while text streamed, and a
  match in older history was not found. The cause was `threadFindHistory`, which built a new `onLoadOlder` closure on
  every render. `ThreadFind` loads again whenever that reference changes, so every streamed delta asked for more. Find
  then loaded the folded turns one at a time and kept paging the whole thread back to its first line under the reader.
  The older page that holds a match was also reached only after every folded turn.
- `ownerLoad.performance.browser.test.tsx`: paging back counted 1994 (and, after five appended turns, 1999) loaded
  items against 2000. The 6 missing items are the folded commands of the settled turns in the fresh replay, held on
  the host and loaded on demand, so the test was counting only part of what the view holds.

Fix:

- Find loads more through one stable callback: `HostClient.readOlderForFind`, passed by `ThreadColumn` as
  `history.onFindOlder`. It starts every folded turn without a page in flight (`foldedTurnsToLoad`, newest first,
  failed ones included) together with one older page, so matches in either show after one round trip.
  `threadFindHistory` now only computes the find flags, and always returns one of the history's stable callbacks.
  Find again asks for more only when its loading state changes.
- `ownerLoad` counts the thread's items as loaded plus folded (`foldedTurns[].omittedItems`) and prints both. The
  2,000-item gate and every timing budget are unchanged.

Proof: both browser files failed on `origin/goat2` (find: the match moved 12191 px; ownerLoad: 1994 and 1999 against
2000) and pass after the fix (find 3/3 on three runs, ownerLoad 14/14). The new unit tests cover the stable loader
identity and `foldedTurnsToLoad`.
