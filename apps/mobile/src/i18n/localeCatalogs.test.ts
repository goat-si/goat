import { describe, expect, it } from "vite-plus/test";

import { SUPPORTED_LOCALES } from "./locales";
import { loadLocaleTranslations } from "./localeCatalogs";
import ja from "./translations/ja.json";
import ko from "./translations/ko.json";

describe("loadLocaleTranslations", () => {
  it("returns the committed catalog of the requested locale", async () => {
    expect(await loadLocaleTranslations("ko")).toEqual(ko);
    expect(await loadLocaleTranslations("ja")).toEqual(ja);
  });

  it("has a catalog for every supported locale except the English source", async () => {
    for (const locale of SUPPORTED_LOCALES) {
      const catalog = await loadLocaleTranslations(locale);
      expect(Object.keys(catalog).length > 0, locale).toBe(locale !== "en");
    }
  });

  it("returns an empty catalog for English and unknown locales", async () => {
    expect(await loadLocaleTranslations("en")).toEqual({});
    expect(await loadLocaleTranslations("xx-YY")).toEqual({});
  });
});
