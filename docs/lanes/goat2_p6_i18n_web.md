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
| GOAT 2 web | `apps/web/src/i18n/translations/<locale>/<domain>.json` (dotted keys, one file per domain, merged by the generated `<locale>.ts`; split 2026-12-07), runtime `apps/web/src/i18n/index.ts` | GOAT 2 code and `v1/seam/goat2` code calling `webT` / `useWebT` | en, ko | 9 |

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

## Cycle 1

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

Add the key to its domain file in all 9 language folders of `apps/web/src/i18n/translations/`: the file named after
the key's longest dotted prefix (`settings.memory.title` goes to `<locale>/settings.memory.json`, `settings.lead.x` to
`<locale>/settings.json`, `nav.inbox` to `<locale>/nav.json`), keys sorted (Korean in the owner's register; for the
others reuse GOAT 1's term from `apps/web/src/v1/i18n/translations/<locale>.json`). Then run `pnpm check:i18n`;
`node scripts/check-web-i18n.ts --fix-layout` sorts the files, moves a misplaced key and creates the file for a new
domain (with its `<locale>.ts` import) without changing any text. A key missing from any language fails
`pnpm check:ratchets`.

## Cycle 1 landed

99e7bf20e71 (light check APPROVE c7c400dc64b). Its P2/P3 notes were fixed forward in cycle 2: the key scanner reads
single-quoted and backtick imports and keys; a failed catalog load retries after 1 s, 5 s and 30 s and then waits for
the next language change; `apps/web/src/i18n/runtime.test.ts` covers a cold first load, the retry and the give-up.

## Cycle 2: GOAT 2 copy outside the catalog

Cycle 1 left GOAT 2 text that never went through the catalog English in the 7 new languages: en/ko copy objects
(bot home and sidebar, Routines, Secrets, Computer Use dock), inline `locale === "ko"` branches and ko-KR/en-US date
choices, and English literals in Settings and Providers. Seven slices moved it into the catalog, each in its own
GOAT worktree, English byte-identical and the Korean moved or written in the owner's register, with a Korean screen
test per area:

| Slice | Area | New keys |
|---|---|---|
| S1 | bot home, bot sidebar, Routines, Secrets copy objects | 393 |
| S2 | Computer Use copy, queued messages, dock options, source control rows, settings dates | 112 |
| S3 | Settings > General sections, settings search, machine scope, Developer | 255 |
| S4 | Slack, SnapShots, Computer use, Permissions | 362 |
| S5 | Providers, Settings > Bots | 415 |
| S6 | Projects, remote Memory view, remaining Settings pages | 217 |
| S7 | Computer use status and guidance, SnapShot messages, CUA receipt fallbacks | 67 |
| lane | Settings page leads (GOAT 1 translated them with msg()) | 9 |
| S8 | GOAT 2 seam text sent to GOAT 1's gt-react that GOAT 1's catalog lacks: rail machine-pressure warning, Storage and its worktree table, keep-awake row, settings search titles, thread machine load | 66 |

Dates, weekdays, months, byte sizes and relative times now use Intl with the active language. The 7 other catalogs
were translated per batch (reusing GOAT 2's and GOAT 1's text where the English is identical), then one final pass
per language aligned the new strings with the reviewed cycle 1 terms, including one name for the Computer use feature
(the Settings section title) except where "Computer Use" is a proper name.

Two more fixes found while checking the screenshots: settings row titles from the search registry translate again
(`useTranslatedSearchableSetting` returns `m(title)` as GOAT 1 does; the seam had kept them English under an older
English-first rule), and `pnpm check:i18n` now also counts GOAT 2 seam text handed to gt-react that GOAT 1's catalog
lacks (it stays English in every language). `scripts/lib/web-i18n.test.ts` caps that count at 0, so new GOAT 2 text goes
to the GOAT 2 catalog. `providers/ModelChip.tsx` stays under the 1000-line budget by moving the selection type and the
start checks to `providers/defaultSelection.ts`.

Left English on purpose: product, provider, model and tool names, code and example values, keyboard key names, text
the host or an engine sends, and the SnapShot context block written into the message for the agent.
