import { expect, test } from "vitest";
import en from "../i18n/translations/en/cloudAgents.json";

const catalogs = import.meta.glob<Readonly<Record<string, string>>>("../i18n/translations/*/cloudAgents.json", { eager: true, import: "default" });
const placeholders = (text: string) => (text.match(/\{\w+\}/g) ?? []).sort();
const locales = Object.entries(catalogs).filter(([file]) => !file.includes("/en/"));

test("every language has its own words: a sentence is never the English one", () => {
  expect(locales).toHaveLength(8);
  for (const [file, strings] of locales) {
    const copied = Object.entries(en).filter(([key, text]) => text.split(" ").length > 2 && strings[key] === text).map(([key]) => key);
    expect(copied, file).toEqual([]);
  }
});

test("every language keeps the placeholders", () => {
  for (const [file, strings] of locales) {
    for (const [key, text] of Object.entries(en)) expect(placeholders(strings[key] ?? ""), file + " " + key).toEqual(placeholders(text));
  }
});
