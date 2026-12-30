import { afterEach, expect, it } from "vitest";
import { loadWebLocale, SUPPORTED_WEB_LOCALES, setWebLocaleForTest, webT } from "../i18n/index.ts";
import { staleReadingAge } from "./staleReading.ts";

const NOW = Date.parse("2026-01-01T02:00:00Z");
const badge = () => webT("usage.remaining.noCurrentReadingAge", { age: staleReadingAge("2026-01-01T00:00:00Z", NOW) ?? "" });

afterEach(() => setWebLocaleForTest(null));

it("says how old the last reading is with one word for ago in every language", async () => {
  await Promise.all(SUPPORTED_WEB_LOCALES.map(loadWebLocale));
  const texts: Record<string, string> = {};
  for (const locale of SUPPORTED_WEB_LOCALES) {
    setWebLocaleForTest(locale);
    texts[locale] = badge().split(" · ")[1] ?? "";
  }
  expect(texts).toEqual({
    en: "last read 2h ago",
    de: "zuletzt vor 2 Std.",
    es: "última hace 2 h",
    fr: "dernière il y a 2 h",
    ja: "2時間前に取得",
    ko: "2시간 전에 읽음",
    "pt-BR": "última há 2 h",
    ru: "последние 2 ч назад",
    zh: "上次读取于 2 小时 前",
  });
});

it("has no age for a reading without a time or under a minute old", () => {
  expect(staleReadingAge(null, NOW)).toBeNull();
  expect(staleReadingAge("2026-01-01T01:59:30Z", NOW)).toBeNull();
});
