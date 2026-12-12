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
   spilled draft deletes its blob once its grace passed (10 s, at the next write or idle reclaim pass).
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
- **No dangling references.** A new reference is written only by an idle write, after its blob committed. A
  synchronous lifecycle write keeps every draft this window changed inline (it cannot wait for a blob), and a later
  idle write moves the big ones back; drafts it did not change keep the record storage holds. On a quota error the
  fallback keeps the references of the attempted index, and for other drafts the blob this page holds for them if no
  other window wrote the index since: the current version, or an older complete one only when the current one is big
  (a small draft never brings back text the person replaced). The newest draft is written whole if that fits, else
  its last complete blob (big drafts only), else its text without pastes. Drafts not written whole stay this page's
  own, and the next change or lifecycle event writes again (final review: Grok P1, Opus P2).
- **Sweep by grace, counted by the deleting page.** A page deletes a blob it knows of only after it has seen it
  unnamed (by itself and by the index in storage) for a grace period counted from the first sweep that saw it so, on
  a monotonic clock (`performance.now`): 10 s for a blob it wrote, 2 minutes for another page's. An index write naming
  it again in between resets the count, and the index is read again right before the delete.
  Sweeps run after idle writes, after loading and in the page's idle reclaim passes (no timer of their own), so the
  blob of the last draft sent goes at the next pass after its grace. Counting by the blob's write time (the earlier
  rule) let a page that opened late delete at once a blob the page that wrote it still trusted (C-gate round 2, two
  real pages, fixed with a test that failed before).
- **Windows share one map of drafts (P15 merge).** `origin/goat2` gained thread popout windows (#5512), whose store
  takes the other window's drafts on its storage event and before each write, keeping only the drafts it changed
  since its last write. P14-6 keeps that rule inside the persistence: a page owns the drafts it changed until a write
  holds their current version. On a storage event, and before every write when the index in storage is not the one
  this page last wrote or read, it takes every other draft as the other window left it (inline, read back from its
  blob, or dropped once sent). Its writes carry those records forward as they are, and write only its own drafts. A
  read-back blob replaces an older copy of a draft this page did not change. References not read back yet follow the
  new index, so a page whose read failed never names a blob the other page replaced (C-gate round 2, fixed with a
  test that failed before). Blobs this page held for its own drafts are no longer named after such a write (its idle
  writes put them under new blobs); blobs put during that write were never named, so they stay trusted.
- **One blob database per draft index** (`blobDatabase`): a sweep only looks at the blobs of its own index.
- **Blob order without the wall clock.** A committed blob replaces another only if this page saw its version later
  (a page-local order), so a wall clock that stepped back no longer makes every idle write put the same draft again
  (final review: Opus P2, a test that failed before).
- **A clear that found nothing claims nothing.** Only a real change, or a clear of a spilled body still loading,
  makes a draft this window's own; an attachment-only send no longer deletes the popout's draft for that thread at the
  next write (final review: Opus P1, a test in #5512's cross-window suite that failed before).
- **A dead reference is replaced by this page's copy.** When a completed read finds the blob an index names gone
  and this page holds a copy of the draft, that copy becomes its own and is written (final review: Opus P2).
- **The blob store reconnects** after its connection closes (another tab deleting or upgrading the database), and a
  failed open is tried again by the next caller.
- **Read-back checks the index again.** Hydration re-reads the index after the blob read: a reference another tab
  replaced meanwhile is followed (read again), an inline record is taken as it is, a dropped key stays dropped.
  Only a read that completed can say a blob is missing: an aborted or failed read (or an unreadable index) leaves the
  references pending and named (C-gate round 1, fixed with a test that failed before).
- **Blobs distrusted after a storage event** are no longer named by idle writes (they are re-put under this page's
  own blob), but the quota fallback still names them rather than cutting the draft to its text (C-gate round 1, fixed
  with a test that failed before).
- **Blob writes are durable** (`durability: "strict"`): once a put resolves, localStorage may name the blob, so it
  must survive an OS crash too. Writes are rare and run in idle time.
- **One lifecycle write per close.** After a lifecycle write left every draft complete in storage, a second lifecycle
  event with no change since (pagehide after visibilitychange(hidden)) writes nothing again.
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
- **Both windows changed one draft:** the last write wins for that draft, as with #5512's store; the grace rule keeps
  every blob a window may still name.
- **IndexedDB code is lazy** (`composerDraftBlobs.ts`, `import()` on the first spill or a stored reference).
- **Terminal suspend = dispose the surface, keep the watch.** The viewport disposes its Ghostty surface (WASM
  terminal, canvas, render rows) and keeps `useAtomMount` on its session, so showing it again replays the bounded
  replay buffer into a new surface, as a drawer-to-panel move does: no `subscribe_terminal`, nothing sent again,
  output that arrived meanwhile included. The trade for the memory: scroll position and selection reset, and the
  restored surface holds only what the client's replay buffer kept (the last 512 KiB,
  `DEFAULT_MAX_TERMINAL_BUFFER_BYTES`), where the live surface may have held up to 10 MB of scrollback. A reload
  shows the same 512 KiB.
- **No timers.** The 60 s rule is evaluated only in reclaim passes; a terminal hidden at a thread switch is
  suspended at the first pass a minute later. Activity in the thread (output or input) restarts the minute.
- **Highlighter leases** use `useSyncExternalStore` subscriptions (not effect hooks) in the three components that
  highlight with the shared instance. `V2ItemInspector.tsx` is a lifted file with a byte-for-byte check: the lease
  is recorded as an adaptation in `apps/web/src/timeline/outputPanels.test.ts` and in `docs/PROVENANCE.md`.
  A pass releases it only when nothing used it for 30 s (a lease ending, a load settling, a render asking for it), so
  a thread switch and back keeps it, a render React retries with a settled promise still finds it, and so does a
  component that rendered but has not taken its lease yet. Releasing clears the per-language promise cache so a later
  render waits on a new one. The diff worker pool likewise ends at a pass only after no view used it for 10 s (before
  its 30 s TTL), so going back to a diff right away keeps its workers (C-gate round 2 P2s).
- **Reclaim pass deadline.** The pass's idle callback has a 10 s timeout (a hidden page may give no idle period until
  shown). It is a deadline on a pass a candidate event asked for, never a timer at rest.
- **busy in every browser.** `WorkspaceCardSync` now computes the streaming state outside the desktop app too (the
  page reclaim keeps highlighters while a turn streams); `desktopIdleReclaimAvailable` had no other caller and is
  removed.

## PABCD receipts

- **P (plan).** Class C3 with a C4 element (persisted draft format). Scope, invariants and gates as in Goal above;
  the IME Enter guard (`ime-enter-guard-missing`) stays with PR #5525.
- **A (pre-build audit).** Independent audit (codex, xai/grok-4.7, xhigh) at `70877cdcf2c`: 4 P1 (late blob naming
  older text, read-back applying a replaced blob, sweep racing another tab's reference, quota fallback dropping a
  committed reference), all fixed with tests that failed before (`0a532342c00`, `8a1bcd75f02`).
- **B (build).** Atomic commits on `goat/d415b506`, each with its tests; no ratchet raised.
- **C (check).** Gate round 1 (grok-4.7 at `8a1bcd75f02`): 2 P1 (failed read dropping references; quota fallback
  after a storage event), fixed in `4bf8a99a845`. Gate round 2 (claude-opus-5-5, two real Chromium pages): 1 P1 (a
  page trusting its own blob after another page took the draft over, while that page aged the blob by write time),
  fixed with the trust and grace rules above and a two-page test; its P2s (highlighter and diff pool churn, the
  terminal scrollback statement) and P3s (blob durability, the double lifecycle write) fixed too. Final review at
  `bbf8e9b316e` (grok-4.7 and claude-opus-5-5, both xhigh, after the merge with #5512): 2 P1 (a no-op clear deleting
  the popout's draft; the quota fallback naming an older blob over shorter current text and never retrying), fixed
  with tests that failed before, with the P2s (fallback naming blobs another window deleted, dead references kept, a
  backward clock looping puts, sweep not re-reading the index) and P3s (monotonic grace clock, reconnect, retrying a
  failed open, pruning distrusted ids). Known and kept: a terminal whose shell exits while suspended is closed when it
  is shown, not while hidden; like #5512, two windows have no cross-window lock (GOAT 1 used a Web Lock,
  `composerDraftPersistStorage.ts` at `916b5ccc1b2`), so a blob a window deletes relies on every other window seeing
  the storage event within the grace period.
  Verification round at `49b692b066a` (same reviewers, `continueFrom`): grok-4.7 PASS, claude-opus-5-5 PASS (0 P0/P1;
  10 randomized two-tab Chromium runs with clock steps, no-op clears, reloads and aged sweeps: 0 references to
  missing blobs, 0 lost last edits). Its P2 (after IndexedDB refused a write, a page kept trusting an older blob its
  own inline write stopped naming, so a later quota fallback could name it after another window deleted it) is fixed
  with a test that failed before: a full write drops a committed blob that is neither named nor current, and a
  fallback that leaves out a draft's whole stored version makes that draft this page's own again. Follow-ups, not
  fixed here: chips of a spilled draft read back after the composer mounted with uploads already available start no
  upload (`useThreadComposerState.ts` starts them on mount, #5562); a viewer edit of a multi-MB chip is an immediate
  write (`replaceComposerLargePaste`, #5562); the quota fallback keeps only references and the newest draft
  (inherited from #5512); a blob delete can still race another window's write inside the IndexedDB transaction.
- **D (done).** Ready PR against `goat2`, merge left to the owner (see the PR).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/d415b506` (worktree branch) | P14-6 lane | this slice | see the PR (2026-12-12) |

## Verification Proofs

RED on the baseline code, GREEN on the branch (each test run with the changed source reverted, then restored):

- `vitest --project unit src/composer/composerDraftPersistence.test.ts`: baseline 3 failed (60 timers for 60
  keystrokes; a synchronous `setItem` on a paste chip; a write in the debounce task), branch 4/4 passed.
- `vitest --project browser src/composer/composerDraftSpill.browser.test.ts`: baseline 4 failed (no spill, no
  blob), branch 16/16 passed; the simulated storage-event test failed before the storage-event fix and passes after.
- `vitest --project browser src/composer/composerDraftTwoPages.browser.test.ts` (two pages in same-origin iframes,
  each with its own module copy, sharing the origin's real localStorage, IndexedDB and storage events): with the
  persistence at `4bf8a99a845` 3 failed (the late page deleted the blob the first page still trusted; a page did not
  take the other page's draft; a page whose read failed named the blob the other page replaced), branch 3/3.
- `vitest --project unit src/composer/composerDraftStore.crossWindow.test.ts` (#5512's popout drafts) passes on the
  merged persistence; its clear step now flushes, since a clear is written in the next idle period.
- Final review fixes: the new no-op clear case in that suite and three spill tests (a shorter newest draft written
  whole under the quota, then the rest on the next lifecycle event; a dead reference replaced by this page's copy; a
  draft edited after the clock stepped back moved to its blob with one put) fail 4/4 on `bbf8e9b316e` and pass.
- `vitest --project browser src/lib/idleMemoryReclaim.browser.test.tsx`: with the previous highlighter and diff
  pool code, a pass right after the last view left released both (2 failed); branch 4/4.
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
