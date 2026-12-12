# P14-6: composer drafts off the typing path, IME without whole-document scans, page idle reclaim

## Goal

One Ready PR against `goat2` (merge left to the owner) that:

1. **Composer drafts (zero synchronous storage I/O while typing).** Typing never writes `localStorage` in the
   keystroke's call stack or in a timer task: the write waits for a 300 ms pause and then an idle period
   (`requestIdleCallback`, bounded timeout; a timer where the browser has none). Discrete changes (a paste chip, a
   send, a clear) wait only for the next idle period. `pagehide`, `beforeunload` and `visibilitychange(hidden)`
   still write synchronously. A draft whose JSON is over 16 KiB (UTF-8) lives in IndexedDB and `localStorage` keeps
   a reference of a few bytes; without IndexedDB (or after it refused a write) every draft stays inline as before.
   A reload reads inline drafts at once and spilled ones from IndexedDB, never over text typed meanwhile; clearing a
   spilled draft deletes its blob.
2. **IME.** While ProseMirror composes (Korean, Japanese, Chinese, dead keys), the composer's update handler no
   longer builds `doc.textContent` per composition step: the empty check stops at the first text.
3. **Page idle reclaim** (`apps/web/src/lib/idleMemoryReclaim.ts`, new): the page's half of Perf-R1. With no timer,
   after the same candidate events the desktop controller uses (thread switch, panel close, stream idle, window
   hidden, window blur), one pass in the next idle callback lets owners drop memory only the page holds: the Ghostty
   surface of a terminal hidden for 60 s with a quiet thread (mirrors the host's 60 s idle scrollback suspend), the
   shared syntax highlighter (no mounted user, no load in flight, no `<diffs-container>`, no streaming turn), an
   unused diff worker pool (before its 30 s TTL), the idle image worker and the font probe canvas. Each comes back
   on its next use.

Class: C3 with a C4 element (the persisted draft format gains a spilled-reference record). Independent review
before the PR.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `41e5670357` (2026-12-12). The Part 14 PRD is not in this repository; scope, pillars
and gates come from the lane brief (reported by the origin thread, 2026-12-12). Read in code at `41e5670357`:

- `apps/web/src/composer/composerDraftStore.ts:224-259` (`persistDrafts`): `JSON.stringify` of every draft plus
  `localStorage.setItem` in one go, run by a 300 ms debounce timer (`:310-327`, cleared and set again on every
  keystroke) and synchronously on every discrete change (`:311-314`, including the send's `clearAfterSend`).
- `apps/web/src/composer/ComposerPromptEditor.tsx:568` (`onUpdate`): `updated.state.doc.textContent.length` ran
  before the composing check, so every composition step built the whole draft's text. `:342` did the same on
  every keydown while a suggestion is offered.
- `apps/web/src/lib/idleMemoryReclaim.ts` does not exist. The reclaim controller is the desktop main process's
  (`apps/desktop/src/window/idleMemoryReclaim.ts`); the page only reports view signals
  (`apps/web/src/host/desktopIdleReclaim.ts`), and only inside the desktop app.
- Hidden terminal drawers stay mounted (PERF-P1-04, up to 3 recent and 10 active threads), each with a Ghostty WASM
  terminal (`apps/web/src/terminal/ghostty/core.ts:16`, up to 10 MB of scrollback) and a full-size canvas. The host
  watch keeps a 512 KiB replay buffer per terminal (`DEFAULT_MAX_TERMINAL_BUFFER_BYTES`).
- The shared highlighter (`apps/web/src/lib/syntaxHighlighting.ts`) lives for the page; the diff worker pool
  (`apps/web/src/components/DiffWorkerPoolProvider.tsx`) ends 30 s after its last view; the image worker and the
  font probe canvas live for the page.
- Ratchets at baseline that shape the design: `react-effect-hooks` 139/139 and `react-effect-hooks-justified`
  397/397 (no new effect hooks), `web-components-dir-files` 713/713 (no new files under `components/`),
  `ts-orphan-exports-and-stubs` 254/254, `file-lines-over-1000` 0/0.

## Decisions

- **Debounce, then idle.** The quiet-window timer is armed once per pause and re-armed from the last edit when it
  fires (never cleared and set per keystroke); the write itself runs in an idle callback (timeout 1 s; 250 ms for
  discrete changes). Same shape as `@goat2/client`'s snapshot cache store.
- **Spill format.** `goat2:composer-drafts:v1` keeps `version: 1`; a spilled draft is
  `{"spill":{"id":"<key>\u0000<time>.<page>.<seq>","bytes":N},"updatedAt":T}` and the payload carries `"blobs":1`
  while IndexedDB may hold blobs, so a later page sweeps orphans. Every idle write of a changed big draft is a new
  blob (never overwritten), so deleting an old version can never remove a newer one. An older client reads a
  reference as an empty draft and drops it on its next save (a downgrade loses spilled drafts; no crash).
- **No dangling references.** A reference is written only by an idle write, after its blob committed. A synchronous
  lifecycle write keeps every draft it holds inline, as the store did before P14-6 (it cannot check a blob), and a
  later idle write moves the big ones back. On a quota error the fallback keeps a reference to every draft a committed
  blob holds (an older but complete version rather than none), the unread references, and the newest draft's text
  without pastes when no blob holds it.
- **Sweep by ownership and age.** After each idle write a page deletes the blobs it knows of that no reference in it
  names and that the index in storage does not name now; a blob another page wrote only once it is 2 minutes old (a
  page still holding it has seen the storage event by then). After a storage event a page trusts only the blobs it
  wrote itself, so it never names one another page may delete.
- **Read-back checks the index again.** Hydration re-reads the index after the blob read: a reference another tab
  replaced meanwhile is followed (read again), an inline record is taken as it is, a dropped key stays dropped.
- **Hydration never clobbers typing.** Any change to a key whose spilled body is still loading supersedes that body.
  Only a real change (or a discrete clear) does: the editor reporting unchanged chips or records on mount leaves the
  body to load (A-gate finding, fixed with a test that failed before).
- **A lifecycle flush during an idle write still writes.** The idle write clears its dirty flag before it awaits the
  blob; a `pagehide` in that window used to find nothing dirty. It now also writes while an idle write is in flight
  (A-gate finding, fixed with a test that failed before).
- **A rebuilt terminal surface keeps the exit state** the last one synced (no reset to `closed`), so an exit during
  the suspension is handled on show and an exit already handled gets its "Process exited" line back.
- **A late blob never names older text.** When an idle write finds a draft whose newest version has no committed blob
  yet, the index keeps what storage holds if it is at least as new as the blob, else the blob's version, and the draft
  inline when storage's copy is unknown (another tab rewrote the index); another idle write then spills it. A test
  that records every index write failed before (a reference to the older blob after the newer text was written).
- **A reset (tests) bumps a generation**, so an idle write from before it changes nothing after it.
- **Two tabs stay last-writer-wins**, as before P14-6: each tab writes the whole index from its own drafts. P14-6 only
  ensures no tab names a blob that may be gone.
- **IndexedDB code is lazy** (`composerDraftBlobs.ts`, `import()` on the first spill or a stored reference).
- **Terminal suspend = dispose the surface, keep the watch.** The viewport disposes its Ghostty surface (WASM
  terminal, canvas, render rows) and keeps `useAtomMount` on its session, so showing it again replays the bounded
  replay buffer into a new surface, as a drawer-to-panel move does: no `subscribe_terminal`, nothing sent again,
  output that arrived meanwhile included. Scroll position and selection reset (the trade for the memory).
- **No timers.** The 60 s rule is evaluated only in reclaim passes; a terminal hidden at a thread switch is
  suspended at the first pass a minute later. Activity in the thread (output or input) restarts the minute.
- **Highlighter leases** use `useSyncExternalStore` subscriptions (not effect hooks) in the three components that
  highlight with the shared instance. `V2ItemInspector.tsx` is a lifted file with a byte-for-byte check: the lease
  is recorded as an adaptation in `apps/web/src/timeline/outputPanels.test.ts` and in `docs/PROVENANCE.md`.
  A load that settled since the last pass keeps the highlighter for one more pass (React may retry a suspended render
  with the settled promise), and releasing clears the per-language promise cache so a later render waits on a new
  one.
- **Reclaim pass deadline.** The pass's idle callback has a 10 s timeout (a hidden page may give no idle period until
  shown). It is a deadline on a pass a candidate event asked for, never a timer at rest.
- **busy in every browser.** `WorkspaceCardSync` now computes the streaming state outside the desktop app too (the
  page reclaim keeps highlighters while a turn streams); `desktopIdleReclaimAvailable` had no other caller and is
  removed.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/d415b506` (worktree branch) | P14-6 lane | this slice | see the PR (2026-12-12) |

## Verification Proofs

RED on the baseline code, GREEN on the branch (each test run with the changed source reverted, then restored):

- `vitest --project unit src/composer/composerDraftPersistence.test.ts`: baseline 3 failed (60 timers for 60
  keystrokes; a synchronous `setItem` on a paste chip; a write in the debounce task), branch 4/4 passed.
- `vitest --project browser src/composer/composerDraftSpill.browser.test.ts`: baseline 4 failed (no spill, no
  blob), branch 7/7 passed; the two-tab test failed before the storage-event fix and passes after it.
- `vitest --project unit src/composer/composerImeComposition.test.tsx`: baseline 6 whole-document `textContent`
  builds for 6 composition steps, branch 0.
- `vitest --project browser src/terminal/terminalIdleSuspend.browser.test.tsx`: baseline the canvas stays after a
  minute hidden, branch suspended and restored with the same history, the output written meanwhile, no new
  subscription and no host replay.
- `vitest --project browser src/lib/idleMemoryReclaim.browser.test.tsx`: baseline 4 failed, branch 4/4.

Measurements (`vitest --project browser-perf src/perf/p14IdleIo.performance.browser.test.tsx`, headless Chromium,
real `localStorage` and IndexedDB, Apple silicon Mac mini):

| Measurement | Baseline | Branch |
|---|---|---|
| Typing 200 keys beside a 1.2 MB pasted log: `localStorage` writes in timer tasks | 4 (1,286,277 B each, max 1.7 ms) | 0 |
| Same: writes in idle periods / after the blob commit | 0 | 4 idle tasks (max 0.2 ms) + 4 writes of 11,594 B |
| One IME composition update on a 3,000-line draft (empty check) | 68.4 us, 133,890 chars built | 0.2 us |
| Terminal hidden 61 s then shown (~200 KB output) | stays mounted | canvas 6.2 MB freed, restore 176-182 ms, 0 long tasks, 0 new subscriptions |

NOT RUN (filled in at the C stage): see the PR.

## Open Gaps

- A terminal hidden less than a minute before the last candidate event of a session is suspended only at the next
  candidate (no timer by design).
- WASM memory is reused by later terminals, never returned to the OS (a WebAssembly memory cannot shrink).
