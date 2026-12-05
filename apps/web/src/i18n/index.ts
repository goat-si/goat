// Zero-dependency, strongly-typed GOAT 2 Web i18n runtime for GOAT 1's 9 languages (v1 apps/web/gt.config.json:2-3
// @916b5ccc, lifted to src/gt.config.json). English is bundled; every other catalog loads the first time its language
// is chosen, as GOAT 1's runtime does (src/v1/i18n/initializeI18n.ts loadTranslations).
// Stays reactively synchronized with V1I18n (which updates document.documentElement.lang when
// Settings > General > Language changes) without crossing the @v1/surfaces boundary.
import { useSyncExternalStore } from "react";
import en from "./translations/en.json";

export type WebLocale = "en" | "de" | "es" | "fr" | "ja" | "ko" | "pt-BR" | "ru" | "zh";
export const DEFAULT_WEB_LOCALE: WebLocale = "en";
/** Same order as GOAT 1's gt.config.json: the default, then its locales. */
export const SUPPORTED_WEB_LOCALES: readonly WebLocale[] = ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"];

export type WebTranslationKey = keyof typeof en;
export type WebTranslationVars = Readonly<Record<string, string | number>>;
type WebCatalog = Readonly<Record<WebTranslationKey, string>>;
type LoadedLocale = Exclude<WebLocale, "en">;

// One static import() per language, so the bundler emits one chunk each.
const LOADERS: Readonly<Record<LoadedLocale, () => Promise<{ readonly default: unknown }>>> = {
  de: () => import("./translations/de.json"),
  es: () => import("./translations/es.json"),
  fr: () => import("./translations/fr.json"),
  ja: () => import("./translations/ja.json"),
  ko: () => import("./translations/ko.json"),
  "pt-BR": () => import("./translations/pt-BR.json"),
  ru: () => import("./translations/ru.json"),
  zh: () => import("./translations/zh.json"),
};

const catalogs: Partial<Record<WebLocale, WebCatalog>> = { en };
const pendingLoads = new Map<WebLocale, Promise<void>>();

let localeOverride: WebLocale | null = null;
const listeners = new Set<() => void>();
let langObserver: MutationObserver | null = null;

function notifyListeners(): void {
  for (const listener of listeners) {
    listener();
  }
}

// Our zh is Simplified, so Traditional tags only match an exact locale (v1 client-runtime/locales.ts).
const TRADITIONAL_CHINESE = /^zh[-_](hant|tw|hk|mo)\b/;

/** A language tag to the supported locale GOAT 1 would pick for it (exact tag, else its language), else English. */
export function normalizeWebLocale(raw: string | null | undefined): WebLocale {
  const normalized = raw?.trim().toLowerCase().replaceAll("_", "-") ?? "";
  if (!normalized) return DEFAULT_WEB_LOCALE;
  const exact = SUPPORTED_WEB_LOCALES.find((locale) => locale.toLowerCase() === normalized);
  if (exact) return exact;
  if (TRADITIONAL_CHINESE.test(normalized)) return DEFAULT_WEB_LOCALE;
  const language = normalized.split("-")[0];
  return SUPPORTED_WEB_LOCALES.find((locale) => locale.toLowerCase() === language) ?? DEFAULT_WEB_LOCALE;
}

/** Loads a language's catalog once; resolves when it is ready. A failed load leaves English and retries next time. */
export function loadWebLocale(locale: WebLocale): Promise<void> {
  if (catalogs[locale]) return Promise.resolve();
  let load = pendingLoads.get(locale);
  if (!load) {
    load = LOADERS[locale as LoadedLocale]().then(
      (module) => {
        pendingLoads.delete(locale);
        catalogs[locale] = module.default as WebCatalog;
        notifyListeners();
      },
      (error: unknown) => {
        pendingLoads.delete(locale);
        console.error("GOAT 2 web i18n: the " + locale + " catalog did not load; showing English", error);
      },
    );
    pendingLoads.set(locale, load);
  }
  return load;
}

function requestedWebLocale(): WebLocale {
  if (localeOverride !== null) return localeOverride;
  if (typeof document !== "undefined" && document.documentElement) {
    return normalizeWebLocale(document.documentElement.lang);
  }
  return DEFAULT_WEB_LOCALE;
}

/** The language GOAT 2's strings show now: the requested one once its catalog has loaded, English until then. */
export function getWebLocale(): WebLocale {
  const requested = requestedWebLocale();
  if (catalogs[requested]) return requested;
  void loadWebLocale(requested);
  return DEFAULT_WEB_LOCALE;
}

/** Override active locale explicitly (primarily for deterministic unit tests). Pass null to follow document.documentElement.lang. */
export function setWebLocaleForTest(locale: WebLocale | null): void {
  if (localeOverride === locale) return;
  localeOverride = locale;
  if (locale !== null) void loadWebLocale(locale);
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
        void loadWebLocale(requestedWebLocale());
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
  const catalog = catalogs[activeLocale];
  if (!catalog) void loadWebLocale(activeLocale);
  const template = catalog?.[key] ?? en[key];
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
