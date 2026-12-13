// Cross-surface mobile i18n parity gate (runs in Fast CI via pnpm check:ratchets without duplicating
// apps/mobile/src/i18n/catalogs.test.ts):
//   1. Mobile gt.config.json ships the exact same locale set as Web (apps/web/src/gt.config.json).
//   2. apps/mobile/src/i18n/localeCatalogs.ts maps every non-default locale 1:1 to `./translations/<locale>.json`
//      (catches missing bindings or copy-paste miswiring).
//   3. Every mobile catalog JSON has zero empty/whitespace-only or non-string values and zero missing/extra keys vs en.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { maskCLikeComments } from "./os-side-effects.ts";

export const WEB_GT_CONFIG = "apps/web/src/gt.config.json";
export const MOBILE_GT_CONFIG = "apps/mobile/gt.config.json";
export const MOBILE_LOCALE_CATALOGS = "apps/mobile/src/i18n/localeCatalogs.ts";
export const MOBILE_TRANSLATIONS_DIR = "apps/mobile/src/i18n/translations";

export interface GtConfig {
  readonly defaultLocale: string;
  readonly locales: readonly string[];
}

export interface MobileI18nParityReport {
  readonly locales: readonly string[];
  readonly keyCount: number;
  readonly problems: readonly string[];
}

function allLocales(config: GtConfig): string[] {
  return [...new Set([config.defaultLocale, ...config.locales])].sort();
}

/** Verify Web and Mobile ship the exact same defaultLocale and sorted locale set. */
export function checkLocaleSetParity(webConfig: GtConfig, mobileConfig: GtConfig): string[] {
  const problems: string[] = [];
  if (webConfig.defaultLocale !== mobileConfig.defaultLocale) {
    problems.push(`defaultLocale drift: web=${webConfig.defaultLocale}, mobile=${mobileConfig.defaultLocale}`);
  }
  const webAll = allLocales(webConfig);
  const mobileAll = allLocales(mobileConfig);
  for (const loc of webAll) {
    if (!mobileAll.includes(loc)) problems.push(`mobile gt.config.json is missing web locale ${loc}`);
  }
  for (const loc of mobileAll) {
    if (!webAll.includes(loc)) problems.push(`mobile gt.config.json has extra locale ${loc} not in web`);
  }
  return problems;
}

const CATALOG_BINDING = /(?:["']([A-Za-z0-9-]+)["']|([A-Za-z][A-Za-z0-9_]*))\s*:\s*\(\s*\)\s*=>\s*require\s*\(\s*["']([^"']+)["']\s*\)/gu;

/** Verify localeCatalogs.ts binds every non-default locale 1:1 to `./translations/<locale>.json`. */
export function checkLocaleCatalogBindings(mobileConfig: GtConfig, localeCatalogsSource: string): string[] {
  const problems: string[] = [];
  const masked = maskCLikeComments(localeCatalogsSource, false, false);
  const blockMatch = /const\s+CATALOGS\b[\s\S]*?(?<![=<>!])=(?![=>])\s*\{([\s\S]*?)\};/u.exec(masked);
  if (!blockMatch) return ["CATALOGS map not found in " + MOBILE_LOCALE_CATALOGS];
  const bound = new Map<string, string>();
  for (const m of (blockMatch[1] ?? "").matchAll(CATALOG_BINDING)) {
    const key = m[1] ?? m[2] ?? "";
    const target = m[3] ?? "";
    if (bound.has(key)) problems.push(`duplicate CATALOGS entry for locale ${key}`);
    bound.set(key, target);
  }
  const expected = new Set(mobileConfig.locales.filter((loc) => loc !== mobileConfig.defaultLocale));
  for (const loc of expected) {
    const target = bound.get(loc);
    const want = `./translations/${loc}.json`;
    if (target === undefined) {
      problems.push(`missing CATALOGS binding for locale ${loc} in ${MOBILE_LOCALE_CATALOGS}`);
    } else if (target !== want) {
      problems.push(`miswired CATALOGS binding for ${loc}: expected ${want}, got ${target}`);
    }
  }
  for (const loc of bound.keys()) {
    if (!expected.has(loc)) problems.push(`extra CATALOGS binding for locale ${loc} not in mobile gt.config.json`);
  }
  return problems;
}

/** Verify one catalog JSON has zero missing/extra keys vs English and zero empty/non-string values. */
export function checkCatalogNonEmptyAndKeys(
  locale: string,
  english: Readonly<Record<string, unknown>>,
  catalog: Readonly<Record<string, unknown>> | null,
): string[] {
  if (catalog === null) return [`missing mobile translation file for ${locale}`];
  const problems: string[] = [];
  for (const key of Object.keys(english)) {
    if (!Object.hasOwn(catalog, key)) {
      problems.push(`missing mobile ${locale} key ${key}`);
      continue;
    }
    const val = catalog[key];
    if (typeof val !== "string" || val.trim() === "") {
      problems.push(`empty or non-string mobile ${locale} key ${key}`);
    }
  }
  for (const key of Object.keys(catalog)) {
    if (!Object.hasOwn(english, key)) problems.push(`extra mobile ${locale} key ${key} (not in en)`);
  }
  return problems;
}

export function checkMobileI18nParity(repoRoot: string): MobileI18nParityReport {
  const webConfig = JSON.parse(NodeFS.readFileSync(NodePath.join(repoRoot, WEB_GT_CONFIG), "utf8")) as GtConfig;
  const mobileConfig = JSON.parse(NodeFS.readFileSync(NodePath.join(repoRoot, MOBILE_GT_CONFIG), "utf8")) as GtConfig;
  const catalogsSource = NodeFS.readFileSync(NodePath.join(repoRoot, MOBILE_LOCALE_CATALOGS), "utf8");
  const problems: string[] = [
    ...checkLocaleSetParity(webConfig, mobileConfig),
    ...checkLocaleCatalogBindings(mobileConfig, catalogsSource),
  ];

  const enPath = NodePath.join(repoRoot, MOBILE_TRANSLATIONS_DIR, `${mobileConfig.defaultLocale}.json`);
  const en = JSON.parse(NodeFS.readFileSync(enPath, "utf8")) as Record<string, unknown>;
  const locales = [mobileConfig.defaultLocale, ...mobileConfig.locales];
  for (const [key, val] of Object.entries(en)) {
    if (typeof val !== "string" || val.trim() === "") {
      problems.push(`empty or non-string mobile ${mobileConfig.defaultLocale} key ${key}`);
    }
  }
  for (const loc of mobileConfig.locales) {
    const file = NodePath.join(repoRoot, MOBILE_TRANSLATIONS_DIR, `${loc}.json`);
    const catalog = NodeFS.existsSync(file) ? (JSON.parse(NodeFS.readFileSync(file, "utf8")) as Record<string, unknown>) : null;
    problems.push(...checkCatalogNonEmptyAndKeys(loc, en, catalog));
  }
  return { locales, keyCount: Object.keys(en).length, problems };
}
