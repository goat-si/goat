// A text says what the thing does, in every language: the words here were once a wrong sense of the English word (Close as
// "near", Resume as a curriculum vitae) or said the opposite of what the host does.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const HERE = import.meta.dirname;
const LOCALES = ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"] as const;
type Locale = (typeof LOCALES)[number];
type Texts = Readonly<Record<string, string>>;

const readJson = (path: string) => JSON.parse(readFileSync(join(HERE, path), "utf8")) as Texts;
const catalog = (locale: Locale): Texts =>
  Object.assign({}, ...readdirSync(join(HERE, "translations", locale)).map((name) => readJson(join("translations", locale, name)))) as Texts;
const CATALOGS = Object.fromEntries(LOCALES.map((locale) => [locale, catalog(locale)])) as Record<Locale, Texts>;

describe("texts that misled", () => {
  it("says of the daily notes that never expire that they are never deleted (episodic.rs prunes nothing for Never)", () => {
    for (const locale of LOCALES) {
      const texts = CATALOGS[locale];
      expect(texts["settings.memory.config.retentionNever"], locale).toBe(texts["settings.memory.scoped.retentionNever"]);
    }
    expect(CATALOGS.en["settings.memory.config.retentionNever"]).toBe("Never delete");
  });

  it("says in Korean that external programs send messages to a bot", () => {
    for (const key of ["settings.bot.api.description", "settings.bot.api.offSummary"]) {
      expect(CATALOGS.ko[key]).toContain("메시지를 보낼 수");
    }
  });

  it("names the buttons of the device dialog by what they do", () => {
    const wrong: Readonly<Record<string, readonly string[]>> = {
      "deviceAuth.close": ["Cerca", "近い"],
      "deviceAuth.resume": ["CV", "Резюме"],
      "deviceAuth.thread": ["螺纹 {threadId}"],
    };
    for (const [key, texts] of Object.entries(wrong)) {
      for (const locale of LOCALES) expect(texts, locale + " " + key).not.toContain(CATALOGS[locale][key]);
    }
  });
});
