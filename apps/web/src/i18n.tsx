// P6-I seam: GOAT 1's i18n (apps/web/src/i18n/ at goat 916b5ccc1b2, lifted verbatim to src/i18n/) for GOAT 2.
// V1I18n is v1's I18nProvider plus v1's one-time startI18n() (v1 appInit.tsx:161): the locale follows the
// Settings > General > Language client setting (system = browser languages), and each language's catalog loads
// when first chosen. GOAT 2 mounts it once at the app root (main.tsx, through surfaces.ts) and again inside every
// V1Boundary, where it reads the same runtime snapshot, so surfaces and portals rendered apart stay in one language.
import { initializeGT } from "gt-react";
import type { ReactNode } from "react";

import { I18nProvider } from "./i18n/I18nProvider";
import { DEFAULT_LOCALE } from "./i18n/locales";
import { startI18n, whenLocaleReady } from "./i18n/runtime";

export { DEFAULT_LOCALE };

// The browser bundle has no Node `process`; under Node (Vitest) it is the real one. Typed here so this file does not
// need Node's global types (tsconfig types: vite/client only).
declare const process: { readonly versions?: { readonly node?: string } } | undefined;

let started = false;
function ensureStarted() {
  if (started) return;
  started = true;
  if (typeof process !== "undefined" && Boolean(process.versions?.node)) {
    // Under Node (Vitest, jsdom included) gt-react resolves its server entry, whose initializeGTSPA always rejects;
    // set up GT's singletons with initializeGT there so GTProvider renders English (v1 ran these tests in a browser).
    void initializeGT({ defaultLocale: DEFAULT_LOCALE, locales: [DEFAULT_LOCALE], loadTranslations: async () => ({}) });
    return;
  }
  startI18n();
}

/** Starts GOAT 1's texts in the language of the settings; resolves once that catalog is there (i18n/startLanguage.ts). */
export function startV1I18n(): Promise<void> {
  ensureStarted();
  return whenLocaleReady();
}

export function V1I18n({ children }: { children: ReactNode }) {
  ensureStarted();
  return <I18nProvider>{children}</I18nProvider>;
}
