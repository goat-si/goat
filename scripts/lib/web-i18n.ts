// GOAT 2 web i18n completeness (PRD part6 complete condition 4): every language GOAT 1 ships
// (apps/web/src/gt.config.json, lifted from v1 apps/web/gt.config.json:2-3 @916b5ccc) has a GOAT 2 web catalog
// (apps/web/src/i18n/translations/<locale>/<domain>.json, merged by <locale>.ts; layout in web-i18n-layout.ts) with exactly
// English's keys, no empty value and the same {placeholders}, the runtime lists the same languages, and every key a source
// file names exists in English.
// Run by scripts/check-web-i18n.ts (pnpm check:i18n) and, through web-i18n.test.ts, by pnpm check:ratchets.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import { checkCatalogLayout } from "./web-i18n-layout.ts";

export const WEB_SRC = "apps/web/src";
export const WEB_I18N_CONFIG = WEB_SRC + "/gt.config.json";
export const WEB_I18N_RUNTIME = WEB_SRC + "/i18n/index.ts";
export const WEB_I18N_CATALOGS = WEB_SRC + "/i18n/translations";

export type WebCatalog = Readonly<Record<string, unknown>>;

export interface WebI18nReport {
  readonly locales: readonly string[];
  readonly keyCount: number;
  /** One line per problem; empty when complete. Missing keys are the "missing <locale> <key>" lines. */
  readonly problems: readonly string[];
}

const PLACEHOLDER = /\{([A-Za-z0-9_]+)\}/g;

// The machine a string describes is one word filled per language and platform (apps/web/src/i18n/machine.ts): a language
// may use its grammatical form ({machineObj} in Korean, {machinePrep} or {machineGen} in Russian, {thisMachine} in French, {machineMid}
// in Japanese and Chinese) where English says {machineNoun}, so these count as one placeholder, named machineNoun.
const MACHINE_FORMS = new Set(["machineNoun", "machineObj", "machineSubj", "machinePrep", "machineGen", "machineMid", "machineEnd", "thisMachine", "ThisMachine"]);

function placeholders(value: string): string {
  const names = [...value.matchAll(PLACEHOLDER)].map((match) => match[1] ?? "");
  const others = names.filter((name) => !MACHINE_FORMS.has(name));
  if (others.length < names.length) others.push("machineNoun");
  return others.sort().join(",");
}

/** Compares one language's catalog with English. */
export function compareCatalog(locale: string, english: WebCatalog, catalog: WebCatalog | null): string[] {
  if (catalog === null) return ["no catalog for " + locale + " (" + WEB_I18N_CATALOGS + "/" + locale + "/)"];
  const problems: string[] = [];
  for (const [key, source] of Object.entries(english)) {
    if (!Object.hasOwn(catalog, key)) {
      problems.push("missing " + locale + " " + key);
      continue;
    }
    const value = catalog[key];
    if (typeof value !== "string" || value.trim() === "") {
      problems.push("empty " + locale + " " + key);
      continue;
    }
    if (typeof source === "string" && placeholders(value) !== placeholders(source)) {
      problems.push(
        "placeholders " + locale + " " + key + ": {" + placeholders(source) + "} in en, {" + placeholders(value) + "} here",
      );
    }
  }
  for (const key of Object.keys(catalog)) {
    if (!Object.hasOwn(english, key)) problems.push("extra " + locale + " " + key + " (not in en)");
  }
  return problems;
}

/** The locales the runtime declares in SUPPORTED_WEB_LOCALES. */
export function runtimeLocales(runtimeSource: string): string[] | null {
  const match = runtimeSource.match(/SUPPORTED_WEB_LOCALES[^=]*=\s*\[([^\]]*)\]/);
  if (!match) return null;
  return [...(match[1] ?? "").matchAll(/"([^"]+)"/g)].map((entry) => entry[1] ?? "");
}

const KEY_SHAPE = /^[A-Za-z][A-Za-z0-9]*(?:\.[A-Za-z0-9_-]+)+$/;
// Single, double or backtick quotes (a backtick literal with ${} is not a fixed key and is skipped by KEY_SHAPE).
const CALL = /(?<![.\w])(?:webT|webTForLocale|tr|t)\(\s*(["'`])([^"'`]+)\1/g;
const LABEL_KEY = /labelKey:\s*(["'`])([^"'`]+)\1/g;
const RELATIVE_IMPORT = /from\s+(["'])(\.{1,2}\/[^"']+)\1/g;

/** Whether a file (path relative to the repo) imports the GOAT 2 web runtime (apps/web/src/i18n/index.ts). */
export function importsWebRuntime(file: string, source: string): boolean {
  const runtime = NodePath.posix.join(WEB_SRC, "i18n");
  for (const match of source.matchAll(RELATIVE_IMPORT)) {
    const target = NodePath.posix.normalize(NodePath.posix.join(NodePath.posix.dirname(file), match[2] ?? ""));
    // A bare "i18n" folder import is not the runtime: src/i18n.tsx (the seam's V1I18n) sits beside the folder and wins.
    if (target === runtime + "/index" || target === runtime + "/index.ts") return true;
  }
  return false;
}

/** Keys a GOAT 2 source file (path relative to the repo) passes to the GOAT 2 runtime as string literals. */
export function referencedKeys(file: string, source: string): string[] {
  if (!importsWebRuntime(file, source)) return [];
  const keys: string[] = [];
  for (const pattern of [CALL, LABEL_KEY]) {
    for (const match of source.matchAll(pattern)) {
      const key = match[2] ?? "";
      if (KEY_SHAPE.test(key)) keys.push(key);
    }
  }
  return keys;
}

function sourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
    const full = NodePath.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name !== "node_modules") out.push(...sourceFiles(full));
    } else if (/\.tsx?$/.test(entry.name) && !/\.test\.tsx?$|\.d\.ts$/.test(entry.name)) {
      out.push(full);
    }
  }
  return out;
}

export function checkWebI18n(repoRoot: string): WebI18nReport {
  const config = JSON.parse(NodeFS.readFileSync(NodePath.join(repoRoot, WEB_I18N_CONFIG), "utf8")) as {
    defaultLocale: string;
    locales: string[];
  };
  const locales = [config.defaultLocale, ...config.locales];
  const layout = checkCatalogLayout(NodePath.join(repoRoot, WEB_I18N_CATALOGS), locales, WEB_I18N_CATALOGS);
  const english = layout.catalogs.get(config.defaultLocale) ?? null;
  if (english === null) return { locales, keyCount: 0, problems: ["no English catalog"] };
  const problems: string[] = [...layout.problems];

  for (const locale of config.locales) {
    problems.push(...compareCatalog(locale, english, layout.catalogs.get(locale) ?? null));
  }

  const declared = runtimeLocales(NodeFS.readFileSync(NodePath.join(repoRoot, WEB_I18N_RUNTIME), "utf8"));
  if (declared === null) {
    problems.push("SUPPORTED_WEB_LOCALES not found in " + WEB_I18N_RUNTIME);
  } else if (declared.join(",") !== locales.join(",")) {
    problems.push(
      WEB_I18N_RUNTIME + " SUPPORTED_WEB_LOCALES is [" + declared.join(", ") + "], GOAT 1 ships [" + locales.join(", ") + "]",
    );
  }

  const srcRoot = NodePath.join(repoRoot, WEB_SRC);
  for (const file of sourceFiles(srcRoot)) {
    const relative = NodePath.relative(repoRoot, file);
    if (relative.startsWith(WEB_SRC + "/i18n/")) continue;
    for (const key of referencedKeys(relative.split(NodePath.sep).join("/"), NodeFS.readFileSync(file, "utf8"))) {
      if (!Object.hasOwn(english, key)) problems.push("missing en " + key + " (used in " + relative + ")");
    }
  }

  return { locales, keyCount: Object.keys(english).length, problems };
}

/** GOAT 1's lifted gt-react catalogs, one JSON file per language (GOAT 1 English values in en.json). */
export const V1_CATALOGS = WEB_SRC + "/i18n/lifted-translations";

// gt("..."), gt('...'), gt(`...`) and the same for msg(); the quote that opens the text closes it.
const GT_CALL = /\b(?:gt|msg)\s*\(\s*(["'`])((?:\\.|(?!\1)[^\\])*)\1/g;
// <T> with or without props (<T id="x">); a generic <T extends ...> never closes with </T>.
const T_ELEMENT = /<T(?:\s[^>]*)?>([\s\S]*?)<\/T>/g;

/**
 * The gt-react text in one GOAT 2 seam source that GOAT 1's catalog (its English values, known) cannot translate. Text
 * with values or markup (a template literal with ${...}, <T> with {..} or child elements) cannot be matched to a catalog
 * entry here, so it counts too: GOAT 2 text with values goes through webT and its {placeholders}.
 */
export function untranslatableGtText(source: string, known: ReadonlySet<string>): string[] {
  const out: string[] = [];
  for (const match of source.matchAll(GT_CALL)) {
    const quote = match[1] ?? "";
    // Undo the JS string escapes so the text matches GOAT 1's catalog value.
    const text = (match[2] ?? "").replace(/\\(["'`\\])/g, "$1");
    if (quote === "`" && text.includes("${")) out.push(text);
    else if (/[A-Za-z]{2,}/.test(text) && !known.has(text)) out.push(text);
  }
  for (const match of source.matchAll(T_ELEMENT)) {
    const inner = (match[1] ?? "").replace(/\s+/g, " ").trim();
    if (/[{<]/.test(inner)) out.push(inner);
    else if (/[A-Za-z]{2,}/.test(inner) && !known.has(inner)) out.push(inner);
  }
  return out;
}

/**
 * English that web code hands to GOAT 1's gt-react (gt("..."), msg("..."), <T>...</T>) although GOAT 1's lifted catalog has
 * no entry for it: such text stays English in every language. This reads every file, the lifted ones too: GOAT 2 changes
 * them, and a text added there was missed while only the seam files were read. New GOAT 2 text belongs in the GOAT 2
 * catalog (webT); web-i18n.test.ts caps this list so it only shrinks.
 */
export function untranslatableGtStrings(repoRoot: string): Array<{ readonly file: string; readonly text: string }> {
  const known = new Set(
    Object.values(JSON.parse(NodeFS.readFileSync(NodePath.join(repoRoot, V1_CATALOGS, "en.json"), "utf8")) as Record<string, string>),
  );
  const out: Array<{ readonly file: string; readonly text: string }> = [];
  for (const file of sourceFiles(NodePath.join(repoRoot, WEB_SRC)).sort()) {
    const relative = NodePath.relative(repoRoot, file).split(NodePath.sep).join("/");
    for (const text of untranslatableGtText(NodeFS.readFileSync(file, "utf8"), known)) out.push({ file: relative, text });
  }
  return out;
}

/** Entries of GOAT 1's lifted English catalog that a language lacks or leaves empty: gt-react shows English for them. */
export function missingLiftedTranslations(repoRoot: string, locales: readonly string[]): string[] {
  const read = (locale: string) =>
    JSON.parse(NodeFS.readFileSync(NodePath.join(repoRoot, V1_CATALOGS, locale + ".json"), "utf8")) as Record<string, string>;
  const english = read("en");
  return locales
    .filter((locale) => locale !== "en")
    .flatMap((locale) => {
      const catalog = read(locale);
      return Object.keys(english)
        .filter((id) => (catalog[id] ?? "").trim() === "")
        .map((id) => "missing " + locale + " " + id + " (" + english[id] + ")");
    });
}

export function formatWebI18nReport(report: WebI18nReport): string {
  const missing = report.problems.filter((line) => line.startsWith("missing ")).length;
  const head =
    "web i18n: " + report.locales.length + " languages (" + report.locales.join(", ") + "), " + report.keyCount +
    " keys, " + missing + " missing keys, " + report.problems.length + " problems";
  return report.problems.length === 0 ? head : head + "\n" + report.problems.slice(0, 200).map((line) => "  " + line).join("\n");
}
