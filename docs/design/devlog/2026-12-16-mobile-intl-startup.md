# Skip the locale search when the display names API is absent

A diagnostic copy of the paired iOS Release build `bc43f650592` showed a 359 ms best-fit locale
search while loading the app. An independent module-level probe measured 323 ms inside the same
initialization path. These are instrumented samples. They are not directly comparable to a normal
app launch.

FormatJS display names 6.8.13 returns a matched locale when the constructor is missing. For this
call the app always installs the English data. The check still maximized both sides for all 571
supported locales before deciding to install. GOAT 1 `bd37d35b333` used the unconditional polyfill
entry in `apps/mobile/src/i18n/intl-polyfills.ts:3–6`.

Commit `36ce1e70bd4` handles the missing constructor directly. The installation stays synchronous
before GT. A native implementation still undergoes the package's ICU, script-name and English checks.
The startup module still imports the checker. This change removes its unnecessary execution.

At `de5ec10b87c`, two tests failed and the absent-constructor case recorded one check and 1,142
locale constructions. It now records zero of each. All nine tests passed, including missing,
broken and working native APIs. English names for Korean, South Korea, Canada and Arabic were
verified. The wider language and Hermes safety run passed 36 checks.

NOT RUN: physical-device locale or battery profiling.
