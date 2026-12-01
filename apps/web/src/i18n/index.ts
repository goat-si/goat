// Zero-dependency, strongly-typed GOAT 2 Web i18n runtime.
// Stays reactively synchronized with V1I18n (which updates document.documentElement.lang when
// Settings > General > Language changes) without crossing the @v1/surfaces boundary.
import { useSyncExternalStore } from "react";
import en from "./translations/en.json";
import ko from "./translations/ko.json";

export type WebLocale = "en" | "ko";
export const DEFAULT_WEB_LOCALE: WebLocale = "en";
export const SUPPORTED_WEB_LOCALES: readonly WebLocale[] = ["en", "ko"];

export type WebTranslationKey = keyof typeof en;
export type WebTranslationVars = Readonly<Record<string, string | number>>;

const CATALOGS: Readonly<Record<WebLocale, Readonly<Record<WebTranslationKey, string>>>> = {
  en,
  ko,
};

let localeOverride: WebLocale | null = null;
const listeners = new Set<() => void>();
let langObserver: MutationObserver | null = null;

function notifyListeners(): void {
  for (const listener of listeners) {
    listener();
  }
}

export function normalizeWebLocale(raw: string | null | undefined): WebLocale {
  const normalized = raw?.trim().toLowerCase() ?? "";
  if (normalized === "ko" || normalized.startsWith("ko-") || normalized.startsWith("ko_")) {
    return "ko";
  }
  return DEFAULT_WEB_LOCALE;
}

export function getWebLocale(): WebLocale {
  if (localeOverride !== null) {
    return localeOverride;
  }
  if (typeof document !== "undefined" && document.documentElement) {
    return normalizeWebLocale(document.documentElement.lang);
  }
  return DEFAULT_WEB_LOCALE;
}

/** Override active locale explicitly (primarily for deterministic unit tests). Pass null to follow document.documentElement.lang. */
export function setWebLocaleForTest(locale: WebLocale | null): void {
  if (localeOverride === locale) return;
  localeOverride = locale;
  notifyListeners();
}

export function subscribeWebLocale(listener: () => void): () => void {
  listeners.add(listener);
  if (
    listeners.size === 1 &&
    langObserver === null &&
    typeof MutationObserver !== "undefined" &&
    typeof document !== "undefined" &&
    document.documentElement
  ) {
    langObserver = new MutationObserver(() => {
      if (localeOverride === null) {
        notifyListeners();
      }
    });
    langObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["lang"],
    });
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0 && langObserver !== null) {
      langObserver.disconnect();
      langObserver = null;
    }
  };
}

export function formatWebMessage(template: string, vars?: WebTranslationVars): string {
  if (!vars) return template;
  return template.replace(/\{([A-Za-z0-9_]+)\}/g, (match, name: string) => {
    const value = vars[name];
    return value === undefined ? match : String(value);
  });
}

export function t(
  key: WebTranslationKey,
  vars?: WebTranslationVars,
  locale?: WebLocale,
): string {
  const activeLocale = locale ?? getWebLocale();
  const template = CATALOGS[activeLocale][key] ?? en[key];
  return formatWebMessage(template, vars);
}

/** Alias for files that already use a local `t` identifier (e.g. typography style helpers). */
export const webT = t;

export function useWebLocale(): WebLocale {
  return useSyncExternalStore(subscribeWebLocale, getWebLocale, () => DEFAULT_WEB_LOCALE);
}

export function useWebT(): (key: WebTranslationKey, vars?: WebTranslationVars) => string {
  const locale = useWebLocale();
  return (key, vars) => t(key, vars, locale);
}
