// Share the v1 runtime (appInit.tsx:161 @916b5ccc1b2) across the root and V1Boundary providers
// so separately rendered surfaces and portals use the same language.
import { initializeGT } from "gt-react";
import type { ReactNode } from "react";

import { I18nProvider } from "./i18n/I18nProvider";
import { DEFAULT_LOCALE } from "./i18n/locales";
import { startI18n } from "./i18n/runtime";

export { DEFAULT_LOCALE };

// The browser bundle has no Node `process`; under Node (Vitest) it is the real one. Typed here so this file does not
// need Node's global types (tsconfig types: vite/client only).
declare const process: { readonly versions?: { readonly node?: string } } | undefined;

let started = false;
/** Reads the person's language and loads its words, once per page. The boot screen needs it before any V1I18n is there. */
export function startWebLanguage(): void {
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

export function V1I18n({ children }: { children: ReactNode }) {
  startWebLanguage();
  return <I18nProvider>{children}</I18nProvider>;
}
