# Perf-R4: web plain-typing keydown fast path, layout-free reading anchor, scrollbar-on-hover containment

## Goal

Typing in the composer (letters, Space, Backspace, Hangul under IME) does no DOM work in the app-level shortcut and
modifier listeners, the timeline's reading-position keeper stops forcing layout to read its width, and a
`.scrollbar-on-hover` list's children keep one `scrollbar-color` across hover and focus. Every existing shortcut
(Escape stop, `?`, Cmd/Ctrl chords during IME composition, user bare-key bindings, F6) behaves as before.

## Baseline & Audit Evidence

Baseline `ef7957215c` (goat2, 2026-12-11).

- Observed (red-first tests on the baseline): one plain keydown through `dispatchDailyShortcut` made 13 DOM calls
  (9 for an IME `Process` key): `readDomShortcutContext`'s `closest()` walks plus the document-wide
  `querySelectorAll(MODAL_OR_POPOVER_SELECTOR)` (`apps/web/src/ui-state/shortcuts.ts`); `Workspace.tsx` also built
  the state snapshot (`client.getSnapshot().state.cards`) for every key first.
- Observed: the editable-ignoring modifier store walked `closest()` once per keydown and keyup (8 calls for 4 keys)
  through `isEditableFocused` (`apps/web/src/v1/shortcutModifierState.ts`).
- Observed: `preserveReadingPosition` read `scroller.clientWidth` 11 times in one mount, scroll, input and resize
  sequence (`apps/web/src/v1/lib/preserveReadingPosition.ts`).
- Observed (trace): the live resolver itself reads the DOM. `resolveContext` in `apps/web/src/v1/keybindings.ts`
  calls `isFileViewFocused()` and `isFileTreeFocused()` (`activeElement.closest`) on every
  `resolveCommandForKeyboardEvent` call, so a fast path cannot ask the live `resolveCommand`: probing 8 focus
  contexts cost 32 `closest()` calls per key.
- Observed (CSSOM dump in Chromium): the lift scopes the v1 utility to `:where([data-v1]) .scrollbar-on-hover`, and
  `apps/web/src/app.css` already carries the unlayered `[data-v1] .scrollbar-on-hover > :where(:not(.scrollbar-on-hover))
  { scrollbar-color: auto }` pin (#5142).
- GOAT 1 (`916b5ccc1b2`): `apps/web/src/shortcutModifierState.ts` and `apps/web/src/lib/preserveReadingPosition.ts`
  are the lifted originals; GOAT 1 has no app-level daily dispatcher (its listeners resolve per surface).

## Decisions

- `mayMatchDailyShortcutEvent(event, lookup?, platform?)` in `shortcuts.ts`: false for prevented or repeated events;
  true for Cmd/Ctrl/Alt, Escape/Esc and `?`; otherwise true only when the lookup binds the key to a command that
  `resolveDailyShortcut` turns into an action. `isDailyShortcutCommand` asks `resolveDailyShortcut` itself with a
  permissive context (memoized), so it cannot drift from the switch; usage-page keys (`c`, `t`, `l`) and file-tree
  keys (`PageUp`/`PageDown`) stay on the fast path. Called at the top of `Workspace.tsx`'s keydown listener (before
  the state snapshot) and of `dispatchDailyShortcut` (before `readDomShortcutContext`).
- The cached bare-key lookup lives in the keybindings seam: `unmodifiedKeybindingCommands` in
  `apps/web/src/v1/seam/goat2/keybindingsStore.ts`, exported through `@v1/surfaces` (`surfaces.ts`,
  `surfaces.types.ts`) and wired as `liveDailyShortcutLookup.unmodifiedKeyCommands`. It indexes rules without
  Cmd/Ctrl/Alt by shortcut key and rebuilds only when `getResolvedKeybindings()` returns a new array (every upsert,
  remove, host push and storage event replaces it), so no subscription is needed. Reason: the resolved bindings and
  any change signal are only reachable there; this extends the lane's file list by those three seam files (additive,
  no overlap with the excluded areas). Lookups without the index (forwarded menu commands, test lookups) are asked
  with explicit context in all 8 focus combinations.
- `shortcutModifierState.ts`: with no modifier held, a non-modifier key returns before the editable walk. Broader
  than "no modifier flag on the event" and still exact: every next flag is `currentState.x && event.x`.
- `preserveReadingPosition.ts`: width comes from the observer entry (`contentBoxSize[0].inlineSize`, falling back to
  `contentRect.width`), null until the first delivery. The capture guard that compared a live `clientWidth` is gone; a
  width change and a programmatic scroll in the same frame before the observer runs can now capture at the new
  layout (wheel and touch scrolling still go through `interrupt`). Both lifted files are recorded as `adapted:` in
  `scripts/v1-lift.d/timeline.txt`.
- `index.css`: no change. The proposed `& > *` pin inside `@utility scrollbar-on-hover` duplicates the app.css rule
  above in the only scope the utility exists in, and a literal `& > *` would also unhide a nested list at rest. A
  browser test now covers focus inside the list, which the existing hover test did not.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_perf_r4_typing_layout` | Perf-R4 lead (cc-03) | web TS/CSS only | see PR (2026-12-11) |

## Verification Proofs

On the branch tip (2026-12-11):

- `vitest --project unit` on the new tests: red on the baseline (16 failures: 13/9 DOM calls per key, 8 `closest()`,
  11 `clientWidth` reads, missing helper), green after.
- `vitest --project browser src/shell/overlayScrollbars.browser.test.ts`: 13 passed.
- `pnpm test` (web unit + unit-compiled): 1043 files, 7304 passed, 1 skipped.
- `pnpm test:browser`: 164 of 165 files, 859 of 860 tests passed. The one failure,
  `src/v1/seam/goat2/perf/threadsScreenSurfaces.browser.test.tsx` "measures compositor work on the threads screen while
  the open thread streams" (64 `goat-word-reveal@span` animations, expected none), fails the same way with this
  slice's 8 source files reset to `ef7957215c`: pre-existing on the base, outside this lane's files.
- `NODE_OPTIONS=--max-old-space-size=6144 pnpm -r --workspace-concurrency=1 typecheck`: exit 0.
- `pnpm check:ratchets`, `pnpm check:parity`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`,
  `node scripts/check-discipline.ts`: exit 0, 0 findings.
- Independent review, Codex gpt-6.1-terra (reasoning high), round 1 on `b377aa8cb4`: APPROVE, 0 P0/P1, one P2 (below).

## Open Gaps

- P2 (review round 1, fix forward): `preserveReadingPosition` no longer has GOAT 1's synchronous guards. A width change
  before the observer's first delivery is taken as the starting width, and a scroll or input event after a width
  change but before the observer delivers it replaces the anchor before restore. Wheel and touch scrolling still go
  through `interrupt`; no failing case is known in the app. Next step if one shows up: capture only after the frame's
  observer delivery.
