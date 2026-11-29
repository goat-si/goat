// Seam for v1 apps/web/src/i18n/runtime.ts (goat 916b5ccc1b2). GOAT 2's v1 bridge has a fixed English locale.
import { DEFAULT_LOCALE } from "./locales";

const snapshot = { locale: DEFAULT_LOCALE };

export function getI18nSnapshot() {
  return snapshot;
}

// There are no locale changes to deliver in GOAT 2.
export function subscribeI18n(_listener: () => void): () => void {
  return () => {};
}
