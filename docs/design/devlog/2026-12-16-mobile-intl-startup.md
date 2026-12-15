# Mobile: skip the display names locale search when Hermes has no Intl.DisplayNames

## Goal

App start on a Hermes build without `Intl.DisplayNames` installs the English display names polyfill without first
running the `@formatjs` locale matcher over every supported locale. Every other runtime keeps the installed package's
checks unchanged, `intl-polyfills.ts` stays synchronous before GT's first use, and the English names stay correct.

## Baseline & Audit Evidence

Base `de5ec10b87c` (`origin/goat2`, 2026-12-16). The owner's probe ran on `bc43f650592`, which is not an ancestor of
this base; `git diff --stat bc43f650592 de5ec10b87c -- apps/mobile/src/i18n apps/mobile/package.json pnpm-lock.yaml`
is empty, so this code path is the same on both.

- Reported (owner, Release Hermes iOS probe on `bc43f650592`): `appProviders` loaded in about 250-365 ms, and
  `apps/mobile/src/i18n/intl-polyfills.ts` took 323.2 ms exclusive in one sample.
- Observed (installed `@formatjs/intl-displaynames` 6.8.13, `should-polyfill.js`): `shouldPolyfill(locale = "en")`
  calls `_shouldPolyfillWithoutLocale()` (`!Intl.DisplayNames || hasMissingICUBug() || hasScriptBug()`, lines 39-41)
  and, when that or `supportedLocalesOf` fails, returns `match([locale], supportedLocales, "en")` (lines 45-46). A
  missing constructor therefore always reaches the matcher, whose answer (`"en"`) can only be "install".
- Observed (`@formatjs/intl-localematcher` 0.6.2): `match` runs `ResolveLocale` with `"best fit"` (`index.js:7-11`),
  which calls `findBestMatch` (`abstract/BestFitMatcher.js:21`). That loops over every supported locale
  (`abstract/utils.js:149-164`) and builds and maximizes two `Intl.Locale` per locale in `findMatchingDistance`
  (`abstract/utils.js:101-102`) with no early exit on an exact match. The package lists 571 supported locales. On
  Hermes `Intl.Locale` is the `@formatjs` polyfill installed just before.
- Observed (Node 26, one cold run per line, `Intl.DisplayNames` deleted): `shouldPolyfill("en")` built 1148
  `Intl.Locale` (1142 in the loop plus 6 for the matcher's one-time paradigm data) in 80.5 ms with Node's native
  `Intl.Locale` and 104.5 ms with the `@formatjs/intl-locale` polyfill; the `typeof` guard took under 0.03 ms. Node
  compiles this code and Hermes interprets it, so these numbers show the size of the work, not the device time.
- GOAT 1 (`origin/dev` `bd37d35b333`, `apps/mobile/src/i18n/intl-polyfills.ts:3-6`) imports
  `@formatjs/intl-displaynames/polyfill` unconditionally. That entry runs the same `shouldPolyfill`, so GOAT 1 pays
  the same search on every launch and has nothing to lift here.

## Change

`apps/mobile/src/i18n/intl-polyfills.ts`: the DisplayNames branch is now
`typeof Intl.DisplayNames === "undefined" || shouldPolyfillDisplayNames("en")`. A missing constructor installs the
same two modules as before (`polyfill-force` and `locale-data/en`) without calling `shouldPolyfill`. A present one
still goes through the installed check: missing English, missing ICU region data, the script name bug and a throwing
constructor all still replace it. The `typeof` form is the one `src/hermesRuntimeSafety.test.ts` accepts for a
Hermes-missing Intl API.

## Decisions

- Guard only the missing-constructor case (owner brief). The guard answers exactly what the package would answer for
  that case; no locale list, fallback locale or data switch is added, and no vendor file is patched.
- `should-polyfill.js` still loads at import, so its module-level `require` of the matcher and of the 571-entry
  locale list still runs. Avoiding that needs a conditional `require` of the check itself, which is outside this
  minimal change; see Open Gaps.
- `I18nProvider.tsx`, GT setup, locales and catalogs are untouched; the module stays the provider's first import.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile1216_intl_boot` | mobile intl startup lane | `intl-polyfills.ts`, its test, this entry | local commit, not pushed (2026-12-16); see the lane report for the SHA |

## Verification Proofs

Tests count `shouldPolyfill` calls through `vi.mock` around the installed function, and the `Intl.Locale` objects
built while it runs through a counting native `Intl.Locale`. The native-implementation cases are the positive controls
showing the counters see the module the app runs.

- RED on `de5ec10b87c` with the new test: `vp test run --project unit src/i18n/intl-polyfills.test.ts --maxWorkers=2`
  -> 2 failed, 7 passed: `expected { calls: 1, locales: 1142 } to deeply equal { calls: 0, locales: 0 }` (DisplayNames
  missing) and `expected 1 to be 0` (all three APIs missing).
- GREEN with the guard: the same file, 9 passed, three runs in a row. Cases: native getCanonicalLocales/Locale kept;
  Locale-only polyfill; working native DisplayNames kept with 1 check and 0 locales built; native without English,
  with missing ICU region data and with the script name bug replaced after 1 check that built at least 571 locales;
  a throwing native replaced after 1 check and 0 locales; DisplayNames missing and all APIs missing installed with 0
  checks. Every replaced or installed case asserts English names: language `ko` "Korean", region `KR` "South Korea",
  region `CA` "Canada", script `Arab` "Arabic".
- `vp test run --project unit --project react src/i18n src/hermesRuntimeSafety.test.ts --maxWorkers=2` -> 7 files,
  36 tests passed.
- `tsc --noEmit -p apps/mobile` -> exit 0. `pnpm lint:oxlint` on both changed files -> exit 0.
  `pnpm check:ratchets` -> exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.

NOT RUN: a Release Hermes simulator or device launch and a timing of this head (the owner measures device effects and
owns the simulator proof and landing). NOT RUN: CI opt-in jobs (no PR or push in this lane).

## Open Gaps

1. Device effect unmeasured: the owner's Release Hermes probe should show whether `intl-polyfills.ts` exclusive time
   drops on this head and by how much.
2. If the probe still shows notable time in `should-polyfill` module evaluation (matcher modules and the locale list
   loaded at import), a follow-up can load the DisplayNames check with a conditional `require` only when a native
   constructor exists.
