// GT validates every locale with Intl.Locale and English Intl.DisplayNames, which older Hermes builds lack.
// The @formatjs "/polyfill" entries evaluate their whole implementation (and the English data its own payload) before
// they check the runtime, so each one here loads only after its should-polyfill check says the runtime needs it. Metro
// evaluates a literal require() when it runs, so a runtime with native Intl APIs never evaluates those modules.
// Plain imports keep the Metro and Babel config unchanged.
import { shouldPolyfill as shouldPolyfillCanonicalLocales } from "@formatjs/intl-getcanonicallocales/should-polyfill";
import { shouldPolyfill as shouldPolyfillDisplayNames } from "@formatjs/intl-displaynames/should-polyfill";
import { shouldPolyfill as shouldPolyfillLocale } from "@formatjs/intl-locale/should-polyfill";

// Order matters: Intl.Locale canonicalizes through Intl.getCanonicalLocales, and Intl.DisplayNames needs both.
if (shouldPolyfillCanonicalLocales()) require("@formatjs/intl-getcanonicallocales/polyfill-force");
if (shouldPolyfillLocale()) require("@formatjs/intl-locale/polyfill-force");
// Without a native Intl.DisplayNames, shouldPolyfill("en") still matches "en" against every locale the package supports
// (two Intl.Locale maximizations each) before it answers yes, so a missing constructor installs without that search.
// A native one keeps the package's full check: missing English, missing ICU data, the script name bug and a throw.
if (typeof Intl.DisplayNames === "undefined" || shouldPolyfillDisplayNames("en")) {
  require("@formatjs/intl-displaynames/polyfill-force");
  require("@formatjs/intl-displaynames/locale-data/en");
}
