// The runtime loads each language through its generated module (translations/<locale>.ts); this proves that module is
// exactly the merge of the language's domain files (translations/<locale>/*.json), with no file left out or added and
// no key shadowed by another file. Layout rules: scripts/lib/web-i18n-layout.ts (pnpm check:i18n).
import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { SUPPORTED_WEB_LOCALES, type WebTranslationKey } from "./index.ts";

type Catalog = Readonly<Record<string, string>>;
const MODULES = import.meta.glob<{ readonly default: Catalog }>("./translations/*.ts", { eager: true });
const TRANSLATIONS = path.join(__dirname, "translations");

function domainFiles(locale: string): Array<{ readonly file: string; readonly entries: Catalog }> {
  return fs
    .readdirSync(path.join(TRANSLATIONS, locale))
    .filter((file) => file.endsWith(".json"))
    .sort()
    .map((file) => ({ file, entries: JSON.parse(fs.readFileSync(path.join(TRANSLATIONS, locale, file), "utf8")) as Catalog }));
}

describe("web catalog modules", () => {
  it("has one module per supported language and nothing else", () => {
    expect(Object.keys(MODULES).sort()).toEqual(SUPPORTED_WEB_LOCALES.map((locale) => "./translations/" + locale + ".ts").sort());
  });

  for (const locale of SUPPORTED_WEB_LOCALES) {
    it(locale + ": the module is the merge of its domain files, each key in one file", () => {
      const files = domainFiles(locale);
      const merged: Record<string, string> = {};
      let total = 0;
      for (const { entries } of files) {
        total += Object.keys(entries).length;
        Object.assign(merged, entries);
      }
      expect(Object.keys(merged)).toHaveLength(total);
      expect(MODULES["./translations/" + locale + ".ts"]?.default).toEqual(merged);
    });
  }

  it("every language has English's keys", () => {
    const english = Object.keys(MODULES["./translations/en.ts"]?.default ?? {}).sort();
    expect(english.length).toBeGreaterThan(0);
    for (const locale of SUPPORTED_WEB_LOCALES) {
      expect(Object.keys(MODULES["./translations/" + locale + ".ts"]?.default ?? {}).sort(), locale).toEqual(english);
    }
  });

  it("types keys from the English files", () => {
    const known: WebTranslationKey = "nav.inbox";
    // @ts-expect-error -- a key no English domain file holds
    const unknown: WebTranslationKey = "nav.notARealKey.zzz";
    expect([known, unknown]).toHaveLength(2);
  });
});
