# P4-C frame 1: web entry fixture diet and an opening thread's composer

## Goal
Part 4 P4-C follow-up. (1) Check, on the current tip, whether the fake host and demo fixtures still reach the production
entry chunk, and move out anything demo-only that does. (2) Make the composer usable from the first frame when a thread is
opened before the host's cards arrive: no dropped keystrokes, no layout shift, every demo/e2e path unchanged.

## Baseline & Audit Evidence
- Baseline `goat2` @ `32c2eb4c6e` (2026-12-10), `pnpm --filter @goat2/web build` with a module-stats plugin.
- Observed: the entry chunk `assets/index-*.js` is 10,425,911 bytes, 3,770 modules. The fake host and its demo world are
  NOT in it: they are the separate `demoHost-*.js` chunk (33 modules, 282,400 bytes minified), imported only for `?fake=`
  and the prototype demo (`apps/web/src/main.tsx`, `host/HostProvider.tsx` `loadHostFromLocation`), and `index.html`
  does not preload it. The earlier P4-C split (#4700) and its build guard (`apps/web/vite-plugin-entry-isolation.ts`) hold.
- Observed: one test-only module was still in the entry: `v1/seam/fixture/V1Fixture.tsx` (3,026 rendered bytes, the
  `?v1fixture` CSS-scoping page of `e2e/v1fixture.spec.ts`), reached statically through `v1/seam/goat2/surfaces.ts`.
- Observed: while an open thread's card has not arrived and the cards are not caught up (cold start without a cache, the
  hosted web whose client has no cache, a `cards_reset`), `threads/ThreadMode.tsx` rendered only the "Updating" line and no
  composer. Keys typed then went nowhere, and when the card landed the started canvas and its composer mounted in their place.
- GOAT 1 focuses the composer on every thread entry (`apps/web/src/components/chat/useFocusComposerOnThreadOpen.ts:18-37`
  @ `916b5ccc1b2`); `docs/PROVENANCE.md` records that per-thread focus on entry as not ported, so this slice keeps that
  decision and only makes sure the composer exists, keeps its focus and keeps its text from frame 1.

## Decisions
- `?v1fixture`: `surfaces.ts` exports `loadV1Fixture()` (a dynamic import) instead of the component; `main.tsx` calls it.
  `apps/web/entryIsolation.ts` lists `v1/seam/fixture/`, so the build and `src/test/entryIsolation.test.ts` fail if it returns.
- Opening thread: `ThreadMode` renders `V1StartedThreadCanvas` keyed by the thread key it will have, with
  `ThreadColumn pendingThread={{ id, machine }}`. The canvas takes `card: null` and keeps its children in the same slot
  (preview sessions wait for the card), so the composer is the same editor element before and after. The details card is
  mounted from the first frame as an empty shell (`data-thread-details-pending`): it holds the chat lane it keeps, so the
  composer does not narrow when the card's details fill in (review round 1 P2).
- `ThreadColumn` with `pendingThread`: the composer edits the thread's own draft (`composerDraftKeyForThread(id)`, the raw id
  the card will have), the pane above shows the existing `thread.opening.*` status (`data-thread-opening`), and nothing is
  sent: `submit` returns early and `canSend` is false, so Enter neither sends nor starts a new thread. The new-thread toolbar,
  hero, spacer, new-thread model target and the NEW_THREAD_COMPOSER publication (Browser Ask) stay off; the runtime and plan
  toggles change nothing, and pasted or dropped folders go to the machine the opening thread's key names.
- Unchanged: a remote thread whose cards have caught up without its card still shows `RemoteThreadPending`; a thread id
  that shows the new-thread draft after the cards caught up keeps it through a reset.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_part4_p4c_frame1_composer` | Part 4 P4-C frame-1 lane | entry fixture diet, opening composer | see PR (2026-12-10) |

## Verification Proofs
- Entry chunk (same machine and command, before -> after): 10,425,911 -> 10,424,997 bytes (-914; gzip 3,238.67 -> 3,238.40
  kB), 3,770 -> 3,769 modules; `V1Fixture` is now its own 1,726-byte chunk. The opening composer and details shell add
  about 1.2 KB rendered to the entry.
- Red first: with `v1/seam/fixture/` listed and the code unchanged, `src/test/entryIsolation.test.ts` fails
  (`main.tsx -> v1/seam/goat2/surfaces.ts -> v1/seam/fixture/V1Fixture.tsx`) and `pnpm build` exits 1 ("Entry chunk holds
  modules that must load on demand"); both pass after the move.
- Red first: `src/v1/seam/goat2/threadOpeningComposer.browser.test.tsx` (Chromium, real ThreadMode) fails on the baseline
  (`expected null not to be null`: no composer while opening) and passes after: "abc" typed while opening, Enter sends
  nothing, the card arrives, the editor is the same element, still focused, its composer box at the same top/left/width/
  height, and "def" continues to "abcdef" with no frame written. At 1280x800, after the thread view catches up and the
  inline details card measures itself, the composer box is still unchanged: without the details shell this fails
  (width 1,235 -> 943 px), with it it passes.
- `pnpm --filter @goat2/web typecheck`; unit + unit-compiled for `src/threads`, `details`, `sideChat`, `remote`,
  `entryIsolation`, `hostSelection` (64 files, 421 passed, 1 skipped); browser project for the new test, `details`, `remote`,
  breadcrumb, send-bottom and provider composers (13 files, 51 passed).
- Playwright `e2e/v1fixture.spec.ts`, `e2e/boards-thread.spec.ts`, `e2e/boards-thread-new.spec.ts`: 32 passed, 17 failed; the
  same 17 fail on the unchanged baseline (31 passed there; v1fixture was not part of that run);
  the opening and cards_reset specs (`boards-thread.spec.ts:395`, `:421`; `boards-thread-new.spec.ts:577`) pass.
- `pnpm check:i18n`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2`: 0 problems.
- Independent review (codex `xai/grok-4.7` xhigh, read-only, `855c88bb51`): PASS, no P0/P1. P2 pending column wore new-thread
  controls (runtime/plan/folders fixed; the model chip still shows the new-thread selection until the card lands), P2 details
  card narrowed the composer after the measured frame (fixed, test extended), P3 stale comment (fixed); P2 orphaned draft
  left as an open gap below.
- After the fixes: web typecheck, `pnpm -r typecheck`, unit (54 files) and browser (8 files) around the thread screen and
  details, Playwright opening/cards_reset/v1fixture specs (6 passed), i18n, ratchets, v1-lift, discipline.
- NOT RUN: Rust (TS-only slice); full `@goat2/web` unit suite (targeted files only).

## Open Gaps
- The 17 baseline Playwright failures in `boards-thread*.spec.ts` predate this slice (for example the sidebar's "New thread"
  button and Settings > Archived threads are not found); they need their own lane.
- The opening composer's model chip shows the new-thread selection until the card lands (a content change, no movement).
- Text typed while a thread was opening stays in that thread id's draft if the cards then catch up without its card (the
  id becomes a new-thread draft, which uses the new-thread draft).
