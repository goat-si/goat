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

## Desktop native UI (S4)

GOAT 1 at `916b5ccc1b2` kept its native application and tray menu text English
(`apps/desktop/src/window/DesktopApplicationMenu.ts:223`, `tray/trayMenu.ts:128`). The owner explicitly includes
`apps/desktop` in this lane, so GOAT 2 localizes native menu, dialog and notification copy as well. Native English
fallbacks and IDs live in `apps/desktop/src/i18n/desktopText.ts`; the renderer supplies the matching `desktop.*`
web-catalog strings to the main process on startup and language changes.
