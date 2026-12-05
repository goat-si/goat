# Lane goat2_p6_i18n_web

Owner request (2026-12-05): PRD part6 complete condition 4. Switching the language shows the rail, inbox, settings
and decision dock in that language, for GOAT 1's 9 languages (en default + de, es, fr, ja, ko, pt-BR, ru, zh; v1
`apps/web/gt.config.json:2-3` @916b5ccc, lifted to `apps/web/src/gt.config.json`), and a check script proves zero
missing keys. TS-only, light check, self-landed with `scripts/lane-merge.sh`.

## Where the web strings live

Two catalogs render side by side in one window. Both follow the one language setting (Settings > General > Language,
GOAT 1's row, `v1/seam/goat2/GeneralSettingsScreen.tsx` `LanguageRow`, v1 `SettingsPanels.tsx:838-880`).

| Catalog | Files | Used by | Languages before | After |
|---|---|---|---|---|
| GOAT 1 (lifted, gt-react) | `apps/web/src/v1/i18n/translations/*.json` (hash keys) | lifted v1 components and seam code calling `gt()` / `<T>` | 9 | 9 (unchanged, byte-identical) |
| GOAT 2 web | `apps/web/src/i18n/translations/*.json` (dotted keys), runtime `apps/web/src/i18n/index.ts` | GOAT 2 code and `v1/seam/goat2` code calling `webT` / `useWebT` | en, ko | 9 |

How a switch flows: the picker writes the client setting; GOAT 1's runtime (`v1/i18n/runtime.ts`) loads its catalog
and sets `document.documentElement.lang`; GOAT 2's runtime observes `lang`, loads its own catalog for that language
the first time (English is bundled, the other 8 are one lazy chunk each, as GOAT 1 does) and re-renders every
`useWebLocale` / `useWebT` subscriber. Until a catalog has loaded, GOAT 2 strings stay English.

Per surface (GOAT 2 keys in brackets):

| Surface | GOAT 2 catalog | GOAT 1 catalog | Other copy (cycle 2) |
|---|---|---|---|
| Rail | `App.tsx` destinations (`nav.*`), `RailAccountMenu` (`rail.account.*`), `TopBar` | `RailMorePopover` | bot sidebar `bot-home/sidebarCopy.ts` (en/ko objects) |
| Inbox | `v1/seam/goat2/inbox/InboxScreen.tsx` (`inbox.*`) | none | none |
| Settings | `SettingsNav` (`settings.nav.*`, `settings.section.*`), most GOAT 2 pages (`settings.*`) | General screen rows (`GeneralSettingsScreen`), lifted settings rows | routines and secrets copy objects (en/ko), English literals in GOAT 2 pages (below) |
| Decision dock | `v1/seam/goat2/dock/useRequestDock.tsx`, `requests.ts` (`dock.*`) | v1 `ComposerPending*` panels | Computer Use dock copy `v1/seam/goat2/cua/cuaCopy.ts` (en/ko objects) |

## Cycle 1 (this branch)

- Catalogs: de, es, fr, ja, pt-BR, ru, zh added with every one of the 2447 keys. 581 strings per language were taken
  from GOAT 1's catalog where the English text is identical; the rest were translated, then one consistency pass
  per language fixed one term per concept against GOAT 1's glossary (scratch: `~/.cache/goat2/scratch/p6_i18n_web`).
  Korean unchanged.
- Runtime: `WebLocale` is the 9 languages; `normalizeWebLocale` matches GOAT 1's `resolveLocale` (exact tag, else
  its language; Traditional Chinese tags do not match `zh`); `loadWebLocale` lazy-loads; a failed load logs and keeps
  English, and the next request retries.
- Check: `pnpm check:i18n` (`scripts/check-web-i18n.ts`, logic in `scripts/lib/web-i18n.ts`) fails on a missing
  catalog, a missing, empty or extra key, a {placeholder} mismatch, a runtime language list that differs from
  `gt.config.json`, or a key a source file passes to `webT` / `t` / `labelKey` that English lacks.
  `scripts/lib/web-i18n.test.ts` runs the same check on the repo, so `pnpm check:ratchets` (lane-merge gate, CI)
  fails on any missing key. `apps/web/src/i18n/catalogs.test.ts` checks the 9 catalogs in the web test gate too.
- Screen tests: `apps/web/src/i18n/languageSwitch.screen.test.tsx` switches `lang` like GOAT 1's runtime and checks
  the rail (App), inbox, settings nav and decision dock for each of the 8 other languages (red before: 28 of 32 failed,
  English shown; green after). `apps/web/e2e/language-9.spec.ts` picks each language in the real picker (Playwright)
  and checks the rail and Settings, with a screenshot per language.

### Adding a GOAT 2 string from now on

Add the key to `en.json` and to the 8 other catalogs in `apps/web/src/i18n/translations/` (Korean in the owner's
register; for the others reuse GOAT 1's term from `apps/web/src/v1/i18n/translations/<locale>.json`), then run
`pnpm check:i18n`. A key missing from any language fails `pnpm check:ratchets`.

## Cycle 2 (next): GOAT 2 copy outside the catalog

Strings GOAT 2 renders without the catalog stay English in de/es/fr/ja/pt-BR/ru/zh (Korean ones have their own copy):

- en/ko copy objects: `bot-home/copy.ts`, `bot-home/sidebarCopy.ts`, `settings/routines/copy.ts` + `types.ts`,
  `settings/secrets/copy.ts` + `types.ts`, `v1/seam/goat2/cua/cuaCopy.ts` (these fall back to English for the 7
  languages today, marked in code); inline `locale === "ko"` branches in `PasskeysStatusRow`,
  `ComposerQueuedMessages`, `memoryViewModel` month names, date formats that pick ko-KR or en-US.
- English literals in GOAT 2 settings pages and Providers (largest: `SlackSettingsPage`, `providers/ProviderDetail`,
  `SnapShotSettingsPage`, `ComputerUseSettingsPage`, `settings/general/*Section`, `ProjectsSettingsPage` and
  `projects/*`, `PermissionsPage`, `memory/MemoryScopedView`, `settings/bot/*`, `DeveloperSettingsScreen`,
  `settingsSearch.ts` labels). Visible in the screenshots: the General page header, its section chips and the
  Reading & accessibility rows.

Plan: move each into catalog keys (Korean from the existing ko copy, the 7 others translated as in cycle 1), so
`pnpm check:i18n` covers them, one slice per area.
