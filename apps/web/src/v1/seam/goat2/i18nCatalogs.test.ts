// P6-I: the 9 lifted GOAT 1 catalogs (src/v1/i18n/translations) stay complete and keep each message's ICU arguments.
// GOAT 1's own check (apps/web/src/i18n/catalogs.test.ts @916b5ccc1b2) reads plural branch text such as "{day}" as an
// argument name, so it fails on v1's correct catalogs (de "{count, plural, one {Tag} other {Tage}}"); this one parses
// the ICU syntax so only real arguments count.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

import { SUPPORTED_LOCALES } from "../../i18n/locales";

const read = (locale: string): Record<string, string> =>
  JSON.parse(readFileSync(fileURLToPath(new URL(`../../i18n/translations/${locale}.json`, import.meta.url)), "utf8"));

/** Argument names of an ICU message: "{name}", "{name, number}", "{name, plural|select|selectordinal, ...}" and the
 * arguments inside branch messages; branch keys and branch text are not arguments. "'" quoting follows ICU. */
export function icuArguments(message: string): string[] {
  const names = new Set<string>();
  let i = 0;
  const parseMessage = (): void => {
    while (i < message.length) {
      const c = message[i]!;
      if (c === "'" && message[i + 1] === "'") i += 2;
      else if (c === "'" && /[{}#|]/.test(message[i + 1] ?? "")) {
        const end = message.indexOf("'", i + 1);
        i = end < 0 ? message.length : end + 1;
      } else if (c === "{") {
        i++;
        parseArgument();
      } else if (c === "}") return;
      else i++;
    }
  };
  const parseArgument = (): void => {
    const name = /^\s*([^\s,}]+)\s*/.exec(message.slice(i))!;
    names.add(name[1]!);
    i += name[0].length;
    if (message[i] === "}") {
      i++;
      return;
    }
    i++; // ","
    const type = /^\s*(\w+)\s*/.exec(message.slice(i))!;
    i += type[0].length;
    if (!["plural", "select", "selectordinal"].includes(type[1]!)) {
      // simple format ("number", "date, short"): skip its style up to the closing brace
      let depth = 1;
      while (i < message.length && depth > 0) depth += message[i] === "{" ? 1 : message[i] === "}" ? -1 : 0, i++;
      return;
    }
    i++; // ","
    for (;;) {
      const key = /^\s*([^\s{}]+)\s*/.exec(message.slice(i));
      if (!key) break;
      i += key[0].length;
      if (message[i] !== "{") continue; // "offset:1"
      i++;
      parseMessage();
      i++; // branch "}"
    }
    while (i < message.length && message[i] !== "}") i++;
    i++; // argument "}"
  };
  parseMessage();
  return [...names].sort();
}

describe("lifted GOAT 1 catalogs", () => {
  it("parses arguments, not plural branch text", () => {
    expect(icuArguments("{count, plural, one {Tag} other {Tage}}")).toEqual(["count"]);
    expect(icuArguments("{count, plural, one {# day} other {{name}: # days}}")).toEqual(["count", "name"]);
    expect(icuArguments("Hi '{name}' {who} {n, number}")).toEqual(["n", "who"]);
    expect(icuArguments("{kind, select, file {File {path}} other {Folder}}")).toEqual(["kind", "path"]);
  });

  it("carries English and 8 translations", () => {
    expect([...SUPPORTED_LOCALES].sort()).toEqual(["de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]);
  });

  const english = read("en");
  for (const locale of SUPPORTED_LOCALES.filter((l) => l !== "en")) {
    it(`${locale} translates every English message with the same arguments`, () => {
      const translated = read(locale);
      expect(Object.keys(translated).sort()).toEqual(Object.keys(english).sort());
      const mismatched = Object.entries(english)
        .filter(([key, source]) => icuArguments(translated[key]!).join() !== icuArguments(source).join())
        .map(([key, source]) => `${key}: ${source} -> ${translated[key]}`);
      expect(mismatched).toEqual([]);
    });
  }
});
