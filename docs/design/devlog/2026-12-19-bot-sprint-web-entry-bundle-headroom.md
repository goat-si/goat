# Bot-sprint: web first-frame entry headroom

## Goal
Give the web first frame room again for the Bot-sprint UI pull requests that add English keys (#6343, #6422, #6446,
#6464): `first-frame JS, threads with a terminal drawer` was 18 B (31 B on the brief's base) under its 2,960,000 B gzip
ceiling. Free **>= 30,720 B gzip** in that start state (target **<= 2,929,000 B**), with no budget number changed, no
change to what the first frame paints, and no raw catalog key on any screen whose code moved, in English and Korean.
TS-only, `apps/web`. Class C3: module boundaries in the web app and its idle preload; no wire contract, persisted state,
permission, dependency or translation change.

## Baseline & Audit Evidence
- Pinned base `origin/goat2` @ `63c88f8a41e4` (newer than the brief's `96ba69dc85b6`). Observed with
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
  chunk shows the existing deferred-load toast with Try again. `needsYou` and `StatusDot`, which the chip itself draws,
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

## Sizes (`node apps/web/scripts/check-entry-bundle.mjs`, same machine; before = base `63c88f8a41e4`, after = head `81a8b4782ed7`)

| start state | before raw | after raw | before gzip | after gzip | gzip freed | ceiling (unchanged) |
|---|---:|---:|---:|---:|---:|---:|
| entry closure | 4,792,952 | 4,650,237 | 1,417,510 | 1,391,056 | 26,454 | 1,428,000 |
| bots | 8,289,417 | 8,127,305 | 2,563,541 | 2,532,146 | 31,395 | 2,590,000 |
| bots with a split thread | 8,575,800 | 8,413,795 | 2,667,188 | 2,635,986 | 31,202 | 2,919,000 |
| bots with a worker panel | 8,322,082 | 8,159,967 | 2,574,215 | 2,542,774 | 31,441 | 2,599,000 |
| threads | 9,339,655 | 9,174,867 | 2,923,122 | 2,890,638 | 32,484 | 2,934,000 |
| **threads with a terminal drawer** | 9,449,709 | 9,284,924 | **2,959,982** | **2,927,508** | **32,474** | 2,960,000 |

Lazy English keys the entry names: 0 before and after. Feature and lazy facade chunks: unchanged budgets, all within.
Terminal-drawer gzip by step (observed after each build): desktop strings, tray feed and model picker panel -17,307 B;
paper parts by name -15,305 B; the remainder is the desktop string list moving into the hook's own `import()`.

## Proofs
- Zero raw-key flash, real Chromium: `apps/web/e2e/entry-headroom-zero-flash.spec.ts` with
  `apps/web/playwright.entry-headroom.config.ts` (`vite preview` of `pnpm --filter @goat2/web build:prototype`), Playwright
  locale `en-US` and `ko-KR`, scene `1NEM-1`. Every `ModelPickerPanel`, `desktopText` and `trayMenuFeed` chunk
  response is held until the test releases it, so the first model popup opens while the panel is missing and the
  desktop bridge is checked before its chunks arrive; every animation frame and every DOM mutation is scanned for text,
  `aria-label`, `placeholder` or `title` equal to an English catalog key. On head `81a8b4782ed7`: 4/4 passed. The held
  popup is empty; Escape on it closes it and leaves the composer's buttons (the running turn's Stop) unchanged; after
  release the panel shows its search placeholder and labels in each language; the bridge got nothing before release,
  then the native strings in the page language with no raw `desktop.*` value and a tray menu; no raw key in any frame;
  no "no English text" or chunk error. RED checks (spec restored after each): a raw key shown for 50 ms fails the scan
  (11 frames caught); a bare Escape with no popup stops the turn (Stop became "Start Thread Live voice session") and
  fails the button comparison.
- Screenshots of the populated picker in English and Korean come from this spec (`model-picker-en.png`,
  `model-picker-ko.png`) and are on the PR.
- Unit tests touching the moved code (unit and unit-compiled): the files that open the picker before its chunk loaded
  failed first; they now preload it in `beforeAll`, as the app's idle preload does, and pass;
  `desktop/useDesktopStrings.i18n.test.tsx` waits for the send. No assertion was removed.
