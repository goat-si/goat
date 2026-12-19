# Bot-sprint: web first-frame entry headroom

## Goal
Give the web first frame room again for the Bot-sprint UI pull requests that add English keys (#6343, #6422, #6446,
#6464): `first-frame JS, threads with a terminal drawer` was 18 B (31 B on the brief's base) under its 2,960,000 B gzip
ceiling. Free **>= 30,720 B gzip** in that start state (target **<= 2,929,000 B**), with no budget number changed, no
change to what the first frame paints, and no raw catalog key on any screen whose code moved, in English and Korean.
TS-only, `apps/web`. Class C3: module boundaries in the web app and its idle preload; no wire contract, persisted state,
permission, dependency or translation change.

## Baseline & Audit Evidence
- Lane start base `origin/goat2` @ `63c88f8a41e4` (newer than the brief's `96ba69dc85b6`); the branch was rebased onto
  `fd921318733` before the PR and the final table below is measured there. Observed on `63c88f8a41e4` with
  `pnpm --filter @goat2/web build` (exit 0) then `node apps/web/scripts/check-entry-bundle.mjs --report`: terminal-drawer
  first frame **9,449,709 B raw / 2,959,982 B gzip**, entry closure 4,792,952 / 1,417,510 B; `src/i18n/` is 657,862 B of
  the entry's rendered bytes.
- English catalog (observed with a script over the report and the same key-literal rules as
  `src/i18n/catalogGroups.test.ts`): every core domain but six tiny ones (about 2.3 KB gzip together) has at least one
  module in the terminal-drawer first frame or the entry that names one of its keys, often a shared key in visible UI
  (`settings.memory.time.*` in `forge/pullRequestPresentation.tsx`, `settings.skillsMcp.builtin.browser.label` in
  `composer/composerChipNodes.tsx`, the `usage.*` keys the keybinding contracts name). Moving those domains into lazy
  groups would need key moves inside translation files, which this slice may not edit, so **no English domain moved**;
  the headroom came from code the first frame does not draw.
- Candidates were ranked by cutting import edges in the report's module graph and summing the rendered bytes that leave
  the terminal-drawer first frame (rendered / gzip is about 5.5 to 6.0 on app chunks, observed on six chunks). Rejected
  after reading the code: the thread details card (open by default, `rightPanelStore.ts` `inlineOpen: true`), the item
  inspector (`TimelineV2EventRow.tsx` shows it without a click), `parse5`/`rehype-raw` and the Pierre file icons
  (timeline rows draw them), the terminal surface (a restored drawer draws it), `markdown-clipboard.ts` (copy handlers
  write the clipboard synchronously).
- Found while ranking: the built entry held a materialized namespace object for `src/paper/parts.tsx`
  (`{AskedLine:()=>…, ThreadMain:()=>…, …}`), so every generated paper part (`parts/2R-1.tsx` 95 KB and
  `parts/1NEM-1.tsx` 70 KB rendered, most of it referenced by no module) stayed in the entry. Cause, observed in the
  minified output: React Compiler memoizes `<P.Rail …>` in `app/Workspace.tsx` with the namespace held in a local
  (`yn=PSn … jsx(yn.Rail, …)`), and a namespace held in a local cannot be tree-shaken. A minimal two-chunk Rolldown build
  with `import * as P` and member access only tree-shakes normally (observed), so the local is the cause.

## Decisions
- `app/Workspace.tsx`: the rail comes in by name (`import { Rail as PaperRail }`), so no namespace local remains and the
  parts no module uses drop out of the entry. Two one-name imports from `../surfaces.shell.ts` were merged to keep the
  file at its 1,000-line budget.
- Model chip picker panel: `providers/deferredModelPicker.ts` (`deferredOverlay`) loads `providers/ModelPickerPanel.tsx`
  only when a chip's popup opens, and the idle preload after the first frame (`surfaces.shell.ts`
  `preloadDeferredSurfaces`) fetches it before a first click. The popup around it (`popup/AnchoredPopup.tsx`) has no
  frame of its own, so a cold open shows nothing until the panel is there, and `providers/ModelChip.tsx` (unchanged,
  eager) keeps owning Escape (escape stack tier 3) and outside clicks while the popup is open, panel or not. A failed
  chunk shows the inline notice with Try again inside the popup, on the tray's own surface (`DeferredLoadFailedNotice`),
  because a toast's Try again sits outside the popup and the chip's outside click would close both first (C-gate round 2, P2). `needsYou` and `StatusDot`, which the chip itself draws,
  moved to `providers/modelPickerStatus.tsx`; `ModelChip.tsx` no longer re-exports `ModelPicker` (a static re-export
  would keep the panel in the first frame), so four tests import it from `ModelPickerPanel.tsx`.
- Desktop-only work after the first frame: `desktop/useDesktopStrings.ts` imports the desktop string list
  (`apps/desktop/src/i18n/desktopText.ts`) with `import()` inside its effect, only when a desktop bridge takes the
  catalog, and drops a result a newer language or an unmount superseded; `app/AppRoot.tsx` starts
  `desktop/trayMenuFeed.ts` from `import()` inside the existing desktop-only effect and stops it, or never starts it,
  on unmount. Both `import()` calls sit in module-level loaders, because React Compiler does not compile a hook or
  component body that contains one. The cross-app import site stays in `useDesktopStrings.ts`, so
  `scripts/frontend-layer-allowlist.json` is unchanged (moving it to a new file counted as allowlist growth).
- Sidebar row menu: tried and withdrawn. Loading `sidebar/threadMenu.ts` on the first right-click saved 4,111 B, but the
  C-gate (round 1, P1) showed that on a cold right-click the menu's dismissal registered only once the chunk arrived, so
  an Escape in between reached the global shortcuts (which stop a running turn) and the stale menu opened afterwards.
  GOAT 1 registers the dismissal at once. The row menu stays eager, byte-identical to the base.
- Not touched: every budget in `apps/web/scripts/check-entry-bundle.mjs` and `scripts/ratchets.json`, every translation
  JSON, `SettingsRouteContent.tsx`, `settings/machines/**`, `MachinesSettingsPage.tsx`, `fleet/FleetMode.tsx` and
  `apps/desktop/**`.

## Sizes (`node apps/web/scripts/check-entry-bundle.mjs`, same machine; before = `origin/goat2` `fd921318733`, after = `e9779406875`)

| start state | before raw | after raw | before gzip | after gzip | gzip freed | ceiling (unchanged) |
|---|---:|---:|---:|---:|---:|---:|
| entry closure | 4,792,952 | 4,650,409 | 1,417,511 | 1,391,102 | 26,409 | 1,428,000 |
| bots | 8,289,417 | 8,127,477 | 2,563,512 | 2,532,240 | 31,272 | 2,590,000 |
| bots with a split thread | 8,575,800 | 8,413,967 | 2,667,155 | 2,636,100 | 31,055 | 2,919,000 |
| bots with a worker panel | 8,322,082 | 8,160,139 | 2,574,187 | 2,542,871 | 31,316 | 2,599,000 |
| threads | 9,339,655 | 9,175,039 | 2,923,108 | 2,890,769 | 32,339 | 2,934,000 |
| **threads with a terminal drawer** | 9,449,709 | 9,285,096 | **2,959,969** | **2,927,648** | **32,321** | 2,960,000 |

Both builds pass the guard (exit 0). Lazy English keys the entry names: 0 before and after. Feature and lazy facade
chunks stay within their unchanged budgets. Terminal-drawer gzip by step (observed after each build on `63c88f8a41e4`):
desktop strings, tray feed and model picker panel -17,307 B; paper parts by name -15,305 B. Later commits on the branch
after `e9779406875` change only this devlog.

## Proofs
- Zero raw-key flash, real Chromium: `apps/web/e2e/entry-headroom-zero-flash.spec.ts` with
  `apps/web/playwright.entry-headroom.config.ts` (`vite preview` of `pnpm --filter @goat2/web build:prototype`), Playwright
  locale `en-US` and `ko-KR`, scene `1NEM-1`. Every `ModelPickerPanel`, `desktopText` and `trayMenuFeed` chunk
  response is held until the test releases it, so the first model popup opens while the panel is missing and the
  desktop bridge is checked before its chunks arrive; every animation frame and every DOM mutation is scanned for text,
  `aria-label`, `placeholder` or `title` equal to an English catalog key. 6/6 passed (3 cases x 2 languages): the held
  popup is empty, Escape on it closes it while the composer's primary action stays Stop (`data-action-state="stop"`),
  then the panel shows its search placeholder and labels in the page language; a panel chunk that keeps failing shows
  the notice inside the open popup and a real-pointer Try again brings the panel without closing the popup; the desktop
  bridge got nothing before release, then the native strings in the page language with no raw `desktop.*` value and
  a tray menu; no raw key in any frame; no "no English text" or chunk error outside the failure case. RED checks (spec
  restored after each): a raw key shown for 50 ms fails the scan (11 frames caught); a bare Escape with no popup stops
  the turn and fails the Stop assertion.
- Screenshots of the populated picker in English and Korean come from this spec (`model-picker-en.png`,
  `model-picker-ko.png`) and are on the PR.
- Unit tests touching the moved code (unit and unit-compiled): the files that open the picker before its chunk loaded
  failed first; they now preload it in `beforeAll`, as the app's idle preload does, and pass;
  `desktop/useDesktopStrings.i18n.test.tsx` waits for the send. No assertion was removed.
- On `81a8b4782ed7` (same code as the final head except the picker's failed view and the spec): `pnpm -r typecheck`,
  `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`, `pnpm lint:oxlint`, `pnpm check:i18n`
  (11,845 keys, 0 missing), `pnpm check:frontend` and `node --test apps/web/scripts/check-entry-bundle.test.mjs` exit 0.
  The final-head results are in the PR body.

## C-gate
Codex `gpt-6.3-astra` (reasoning high, service tier default), read-only, two rounds.
- Round 1 on `1ecd006125ce`: CHANGES (0 P0 / 1 P1). P1: the lazy sidebar row menu (withdrawn, see Decisions). P2: a
  failed row-menu gesture only logged (gone with the withdrawal). P2: the spec should hold each chunk until the gesture
  (done).
- Round 2 on `81a8b4782ed7`: **PASS (0 P0 / 0 P1)**. P2: the picker's failure toast could close before its Try again
  ran (fixed: inline notice in the popup, new spec case). P3: assert the Stop state explicitly (done).

## NOT RUN
NOT RUN: Rust, Go and mobile checks (no file outside `apps/web` and this devlog changes); a packaged desktop app (the
desktop bridge is a stub in the spec; the native side of `setUiStrings` and the tray is unchanged); network throttling
beyond the held chunk responses; the other `apps/web/e2e` specs and `pnpm --filter @goat2/web test:browser` (the
`ci:web` jobs run them on the PR head).

## Open gaps
- The six core English domains no first-frame module names (about 2.3 KB gzip) could become lazy groups; small, left out.
- The guard does not detect a parts namespace held in a local again; a future `<P.X>` in a compiled entry component
  could bring the whole `paper/parts` back (about 15 KB gzip). Watch for a step in the terminal-drawer size.
