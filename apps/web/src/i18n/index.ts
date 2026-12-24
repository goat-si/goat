// Zero-dependency, strongly-typed GOAT 2 Web i18n runtime for GOAT 1's 9 languages (v1 apps/web/gt.config.json:2-3
// @916b5ccc, lifted to src/gt.config.json). English is bundled: the core catalog with the entry (coreCatalog.ts) and each
// lazy group (groups/*.ts) with the modules that name its keys (P14-4b); every other catalog loads the first time its
// language is chosen, as GOAT 1's runtime does (src/i18n/initializeI18n.ts loadTranslations).
// Stays reactively synchronized with V1I18n (which updates document.documentElement.lang when
// Settings > General > Language changes) without going through the surfaces.ts barrel.
import { useSyncExternalStore } from "react";
import coreCatalog from "./coreCatalog.ts";
import type en from "./translations/en.ts";
import { machineVars, namesMachine } from "./machine.ts";
import { provideUiText } from "../lib/uiText.ts";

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
  de: () => import("./translations/de.ts"),
  es: () => import("./translations/es.ts"),
  fr: () => import("./translations/fr.ts"),
  ja: () => import("./translations/ja.ts"),
  ko: () => import("./translations/ko.ts"),
  "pt-BR": () => import("./translations/pt-BR.ts"),
  ru: () => import("./translations/ru.ts"),
  zh: () => import("./translations/zh.ts"),
};

const loaders: Partial<Record<LoadedLocale, () => Promise<{ readonly default: unknown }>>> = { ...LOADERS };
// English grows as lazy groups register (registerWebStrings); every other language is one whole catalog.
const english: Partial<Record<WebTranslationKey, string>> = { ...coreCatalog };
const catalogs: Partial<Record<WebLocale, Partial<WebCatalog>>> = { en: english };
const pendingLoads = new Map<WebLocale, Promise<void>>();
// A failed load (a missing chunk after an update, a transient read error) retries on its own after these delays,
// then waits for the next explicit request (a language change), so a broken chunk never loops.
const RETRY_DELAYS_MS: readonly number[] = [1_000, 5_000, 30_000];
const failedAttempts = new Map<WebLocale, number>();
// A retry waiting for its delay: renders and t() calls in between start no load of their own.
const scheduledRetries = new Map<WebLocale, ReturnType<typeof setTimeout>>();

/** Adds a lazy group's English strings (src/i18n/groups/*.ts, run when a module that names its keys imports it). */
export function registerWebStrings(strings: Readonly<Record<string, string>>): void {
  Object.assign(english, strings);
}

/** A key's English source text as written in the catalog (no placeholders filled), for code that keeps English. */
export function englishWebText(key: WebTranslationKey): string {
  return english[key] ?? missingWebString(key);
}

const missingReported = new Set<string>();
/** A key with no English text: its group module was not imported (catalogGroups.test.ts prevents this). Says so once. */
function missingWebString(key: string): string {
  if (!missingReported.has(key)) {
    missingReported.add(key);
    console.error("GOAT 2 web i18n: no English text for " + key + "; its catalog group (src/i18n/groups) was not imported");
  }
  return key;
}

let localeOverride: WebLocale | null = null;
const listeners = new Set<() => void>();
let langObserver: MutationObserver | null = null;
// Moves on every notification (a catalog loaded, the language changed): a value derived from the catalogs that is
// memoized on its arguments (React Compiler) takes it as one, so it follows both (#5632).
let catalogRevision = 0;

function notifyListeners(): void {
  catalogRevision += 1;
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

/** Loads a language's catalog once; resolves when it is ready or the attempt failed (English stays until it loads). */
export function loadWebLocale(locale: WebLocale): Promise<void> {
  failedAttempts.delete(locale);
  const retry = scheduledRetries.get(locale);
  if (retry !== undefined) clearTimeout(retry);
  scheduledRetries.delete(locale);
  return ensureWebLocale(locale);
}

function ensureWebLocale(locale: WebLocale): Promise<void> {
  if (catalogs[locale]) return Promise.resolve();
  if (scheduledRetries.has(locale)) return Promise.resolve();
  if ((failedAttempts.get(locale) ?? 0) > RETRY_DELAYS_MS.length) return Promise.resolve();
  let load = pendingLoads.get(locale);
  const loader = loaders[locale as LoadedLocale];
  if (!load && loader) {
    // The readers of finished English come with the first language that needs them (englishReaders.ts).
    load = Promise.all([loader(), import("./otherLanguages.ts")]).then(
      ([module]) => {
        pendingLoads.delete(locale);
        failedAttempts.delete(locale);
        catalogs[locale] = module.default as WebCatalog;
        notifyListeners();
      },
      (error: unknown) => {
        pendingLoads.delete(locale);
        const attempt = (failedAttempts.get(locale) ?? 0) + 1;
        failedAttempts.set(locale, attempt);
        const delay = RETRY_DELAYS_MS[attempt - 1];
        if (delay === undefined) {
          console.error("GOAT 2 web i18n: the " + locale + " catalog did not load; showing English", error);
          return;
        }
        console.error(
          "GOAT 2 web i18n: the " + locale + " catalog did not load; showing English, retrying in " + delay + " ms",
          error,
        );
        scheduledRetries.set(
          locale,
          setTimeout(() => {
            scheduledRetries.delete(locale);
            if (requestedWebLocale() === locale) void ensureWebLocale(locale);
          }, delay),
        );
      },
    );
    pendingLoads.set(locale, load);
  }
  return load ?? Promise.resolve();
}

/** Test seam: replace one language's catalog import (null restores the bundled one). */
export function setWebLocaleLoaderForTest(
  locale: LoadedLocale,
  loader: (() => Promise<{ readonly default: unknown }>) | null,
): void {
  loaders[locale] = loader ?? LOADERS[locale];
}

/** Test seam: forget every loaded catalog but English, so a test sees a cold first load. */
export function resetWebCatalogsForTest(): void {
  for (const locale of SUPPORTED_WEB_LOCALES) {
    if (locale !== DEFAULT_WEB_LOCALE) delete catalogs[locale];
  }
  pendingLoads.clear();
  failedAttempts.clear();
  for (const retry of scheduledRetries.values()) clearTimeout(retry);
  scheduledRetries.clear();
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
  void ensureWebLocale(requested);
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
  if (!catalog) void ensureWebLocale(activeLocale);
  const template = catalog?.[key] ?? english[key];
  if (template === undefined) return missingWebString(key);
  // Strings that name the machine ("this {machineNoun}") get its noun for this language and platform (machine.ts).
  const withMachine = namesMachine(template) ? { ...machineVars(catalog ? activeLocale : "en"), ...vars } : vars;
  return formatWebMessage(template, withMachine);
}

provideUiText({ text: (key, vars, locale) => t(key, vars, locale as WebLocale | undefined), locale: getWebLocale, subscribe: subscribeWebLocale });
declare module "../lib/uiText.ts" {
  interface UiTextKeys { readonly key: WebTranslationKey }
}

/** Alias for files that already use a local `t` identifier (e.g. typography style helpers). */
export const webT = t;

export function useWebLocale(): WebLocale {
  return useSyncExternalStore(subscribeWebLocale, getWebLocale, () => DEFAULT_WEB_LOCALE);
}

/** A number that changes whenever a web catalog finishes loading or the language changes. */
export function useWebCatalogRevision(): number {
  return useSyncExternalStore(subscribeWebLocale, getWebCatalogRevision, getWebCatalogRevision);
}

function getWebCatalogRevision(): number {
  return catalogRevision;
}

export function useWebT(): (key: WebTranslationKey, vars?: WebTranslationVars) => string {
  const locale = useWebLocale();
  return (key, vars) => t(key, vars, locale);
}
