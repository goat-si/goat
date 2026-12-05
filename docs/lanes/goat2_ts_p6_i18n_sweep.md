# Lane goat2_ts_p6_i18n_sweep

Owner request (2026-12-05), PRD part6 complete condition 4, item #4: every visible string in apps/web, apps/desktop and
packages/* UI comes from the 9-language catalogs. Earlier work: 99e7bf20e71 and 29ef56aaf18 (lane goat2_p6_i18n_web,
see docs/lanes/goat2_p6_i18n_web.md). This lane finds the English still written straight into the UI, moves it into
the GOAT 2 web catalog (`apps/web/src/i18n/translations/*.json`, all 9 languages) and adds a gate so new hard-coded
text fails a test. Korean first. Out of scope: bot surfaces (`apps/web/src/bot-home`, Part 7) and the mobile app.

## The gate

`scripts/lib/web-i18n-hardcoded.ts` parses every GOAT 2 UI source (`apps/web/src` minus lifted GOAT 1 files,
`bot-home`, the catalogs and tests; the GOAT 2 seam `apps/web/src/v1/seam`; `packages/*/src/*.tsx`) with the
TypeScript parser and lists text a person sees that no catalog supplies:

- JSX text outside GOAT 1's `<T>`;
- string literals in visible attributes (`aria-label`, `title`, `placeholder`, `alt`, `label`, `description`, ...);
- string literals rendered as JSX children (`{busy ? "Saving" : "Save"}`, template text);
- `title`/`description` literals in `toastManager.add`/`update`.

A literal passed to a call is never counted (`webT("key")`, `gt("Text")`, `cn("...")`).
`scripts/lib/web-i18n-hardcoded-baseline.json` lists what was hard-coded when the gate started (853 texts) and only
shrinks: `scripts/lib/web-i18n-hardcoded.test.ts` (run by `pnpm check:ratchets`) fails on any text the baseline
lacks (new hard-coded English) and on any baseline entry that is no longer there (run
`node scripts/check-web-i18n.ts --shrink-hardcoded-baseline`, which drops entries and never adds one).
`pnpm check:i18n` prints the count. Text kept English on purpose is listed in `HARDCODED_UI_KEEP` with a reason.

## Choices (GOAT 1 at 916b5ccc1b2 where it decides)

- GOAT 2 text goes to the GOAT 2 catalog through `webT`/`useWebT`, also in seam code; where GOAT 1's catalog has the
  same English, its translations are reused word for word.
- Left English, as GOAT 1 does: product, provider and model names, example values in inputs (URLs, commands, ids),
  keyboard key names.
- Text that only bot surfaces render (`App.tsx` bot chat composer and diff panel, `threads/ThreadMode.tsx` WorkFold used by
  `bot-home/WorkerPanel.tsx`, `paper/parts.tsx` bot parts and the New bot dialog) stays in the baseline for the Part 7
  lane; the gate keeps it from growing.
- Kept English on purpose (`HARDCODED_UI_KEEP`): the GOAT wordmark, example values in inputs (URLs, commands, ids,
  Slack token prefixes), Git protocol names, keyboard key names, the seam's v1 fixture scene and the bot-face design
  gallery (design scene 2D0-1), and `packages/provider-icons` ProviderChip labels (no surface imports it).
- Desktop (apps/desktop): GOAT 1 left its native menus English (v1 `apps/desktop/src/window/DesktopApplicationMenu.ts:223`,
  `tray/trayMenu.ts:128` @916b5ccc1b2). The owner's request for this lane names apps/desktop, so slice S4 localizes the
  menus, tray, dialogs and notifications from the same catalog (`desktop.*` keys sent by the renderer).

## Slices

| Slice | Area | Landed |
|---|---|---|
| gate + S3 | hard-coded text scanner, baseline, keep list; usage, settings leftovers, fleet, planned | 3d16207fcb1 |
| S1b | composer, chat timeline items, code-cell approval, details, terminals, fork/copy/rollback toasts | f689e9235cc |
| S1a | thread view, sidebar, rail More, agents and lineage, timeline banners, new-thread controls | 4e93ec4e9d2 |
| S2 | right panel: pull requests, git actions, changes, browser preview, files, search, side chat | b5e2371c8b8 |
| S4 | desktop menus, tray, context menus, dialogs, notifications, updater messages; desktop gate | d2b8f95fbc5 |
| S5 | fix-forward: gate follows const strings; chart card, quota warnings, mention categories, host errors, relative times | cc134f841a7 |
| S6 | S5's Korean/Japanese/Chinese term fixes the S5 merge dropped; Korean one-word-per-concept test | this branch |

The baseline holds 27 texts, all on bot surfaces (Part 7). Light checks and the S4 independent review are cited in each
squash message.

Left for later (not in this lane): GOAT 1's lifted timeline labels its pasted-text attachment 'Pasted text' in English
(lifted `TimelineUserMessageRow.logic.ts:40`, a byte-frozen file; GOAT 1 does the same); OS, host and third-party error
text is shown as sent; non-Korean wording from the early rounds of S2/S3 was partly machine translated and then
corrected by hand, so a native review of de/es/fr/ja/pt-BR/ru/zh would still help.

## Desktop native UI (S4)

GOAT 1 at `916b5ccc1b2` kept its native application and tray menu text English
(`apps/desktop/src/window/DesktopApplicationMenu.ts:223`, `tray/trayMenu.ts:128`). The owner explicitly includes
`apps/desktop` in this lane, so GOAT 2 localizes native menu, dialog and notification copy as well. Native English
fallbacks and IDs live in `apps/desktop/src/i18n/desktopText.ts`; the renderer supplies the matching `desktop.*`
web-catalog strings to the main process on startup and language changes.
