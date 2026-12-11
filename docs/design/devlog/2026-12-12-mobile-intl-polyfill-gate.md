# Mobile: gate the @formatjs Intl polyfills on the native runtime (Mobile-Opt-9a)

## Problem

`apps/mobile/src/i18n/intl-polyfills.ts` imported the `@formatjs/intl-getcanonicallocales`, `intl-locale` and
`intl-displaynames` `/polyfill` entries plus the English display-name data at app start. Each `/polyfill` entry
requires its full implementation before it checks the runtime, and the English data module is a large object literal,
so every launch evaluated all of them even on a Hermes build that already ships the native API.

## Change

`intl-polyfills.ts` imports only the light `should-polyfill` checks and calls a literal `require()` of the matching
`polyfill-force` entry (and, for DisplayNames, the English data) only when the check says the runtime needs it. The
order stays getCanonicalLocales, Locale, DisplayNames. Metro evaluates a `require()` when it runs, so a runtime with
passing native APIs never evaluates those modules. `I18nProvider.tsx` keeps importing the module first.

## Proof

- RED on origin/goat2: `pnpm --filter @goat/mobile exec vp test run src/i18n/intl-polyfills.test.ts` failed with
  `expected [ 'intl-displaynames', …(2) ] to not include 'intl-getcanonicallocales'` (Node ships a native
  getCanonicalLocales and Locale that pass their checks, yet both implementations were evaluated).
- GREEN: the same file, 5 passed; with `src/i18n/I18nProvider.test.tsx`, `src/hermesRuntimeSafety.test.ts`,
  `src/i18n/safeGT.hermes.test.ts` and `src/i18n/safeGT.test.ts`: 5 files, 18 tests passed.
- Review round 1 (independent): PASS, 0 P0/P1. Its P2 (no test for a usable or English-less native DisplayNames) is
  covered by two tests with a native stand-in: one kept untouched with no implementation evaluated, one replaced with
  the English names loaded. The second fails on origin/goat2 as well (`expected [] to deeply equal [ 'intl-displaynames' ]`).
- Node's DisplayNames fails the library's script-name check (`of("arab")` is not "Arabic"), so it is polyfilled in
  tests exactly as on a runtime without it; the test covers a missing DisplayNames separately.

NOT RUN: an iOS Simulator Hermes launch of this head (no visible UI change; the gate keeps the same polyfills on a
runtime that lacks the APIs, which the tests exercise).
