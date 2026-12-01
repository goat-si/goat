// @effect-diagnostics nodeBuiltinImport:off - reads committed translation catalogs.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { expect, it } from "vite-plus/test";

const ICU_BRANCH_TYPES = new Set(["plural", "select", "selectordinal"]);

/**
 * Extracts unique sorted ICU argument names from a MessageFormat string without
 * matching literal branch bodies (e.g. `one {day} other {days}`) as arguments.
 */
function extractIcuArgs(message: string): string[] {
  const names = new Set<string>();
  const length = message.length;
  let index = 0;

  const skipWhitespace = () => {
    while (index < length && /\s/u.test(message[index]!)) index += 1;
  };

  // ICU apostrophe quoting: `''` is a literal `'`; a single `'` starts a quoted run
  // only before `{`, `}`, or `#` inside plural/selectordinal branches, leaving ordinary
  // contractions like `it's` or `l'état` untouched.
  const trySkipQuoted = (inPluralBranch: boolean): boolean => {
    if (message[index] !== "'") return false;
    const next = message[index + 1];
    if (next === "'") {
      index += 2;
      return true;
    }
    if (next === "{" || next === "}" || (inPluralBranch && next === "#")) {
      index += 2;
      while (index < length) {
        if (message[index] === "'") {
          if (message[index + 1] === "'") {
            index += 2;
            continue;
          }
          index += 1;
          break;
        }
        index += 1;
      }
      return true;
    }
    return false;
  };

  const skipBalanced = () => {
    let depth = 1;
    while (index < length && depth > 0) {
      if (trySkipQuoted(false)) continue;
      const ch = message[index]!;
      index += 1;
      if (ch === "{") depth += 1;
      else if (ch === "}") depth -= 1;
    }
  };

  const readToken = (): string => {
    skipWhitespace();
    const start = index;
    while (index < length && !/[\s,{}]/u.test(message[index]!)) index += 1;
    return message.slice(start, index);
  };

  const parseArgument = () => {
    const name = readToken();
    if (/^(?:[a-zA-Z_]\w*|\d+)$/u.test(name)) names.add(name);
    skipWhitespace();
    if (index >= length) return;
    if (message[index] === "}") {
      index += 1;
      return;
    }
    if (message[index] !== ",") {
      skipBalanced();
      return;
    }
    index += 1;
    const type = readToken();
    skipWhitespace();
    if (index >= length) return;
    if (message[index] === "}") {
      index += 1;
      return;
    }
    if (message[index] !== "," || !ICU_BRANCH_TYPES.has(type)) {
      skipBalanced();
      return;
    }
    index += 1;
    const isPlural = type === "plural" || type === "selectordinal";
    while (index < length) {
      skipWhitespace();
      if (index >= length) break;
      if (message[index] === "}") {
        index += 1;
        break;
      }
      while (index < length && message[index] !== "{" && message[index] !== "}") {
        index += 1;
      }
      if (index >= length) break;
      if (message[index] === "}") {
        index += 1;
        break;
      }
      index += 1;
      parseMessage(true, isPlural);
    }
  };

  const parseMessage = (stopAtClosingBrace: boolean, inPluralBranch: boolean) => {
    while (index < length) {
      if (trySkipQuoted(inPluralBranch)) continue;
      const ch = message[index]!;
      if (ch === "}") {
        index += 1;
        if (stopAtClosingBrace) return;
        continue;
      }
      if (ch === "{") {
        index += 1;
        parseArgument();
        continue;
      }
      index += 1;
    }
  };

  parseMessage(false, false);
  return [...names].sort();
}

it("extracts ICU argument names without matching plural or select branch bodies", () => {
  expect(extractIcuArgs("{count, plural, one {day} other {days}}")).toEqual(["count"]);
  expect(extractIcuArgs("{count, plural, one {Tag} other {Tage}}")).toEqual(["count"]);
  expect(
    extractIcuArgs(
      "{count, plural, offset:1 =0 {none} one {{user} and # other} other {{user} and # others}}",
    ),
  ).toEqual(["count", "user"]);
  expect(
    extractIcuArgs(
      "{role, select, admin {Admin ({count, plural, one {# item} other {# items}})} other {Member}}",
    ),
  ).toEqual(["count", "role"]);
  expect(extractIcuArgs("It's {name}'s '{literal}' and ''{real}'' ({total, number})")).toEqual([
    "name",
    "real",
    "total",
  ]);
});

it("keeps catalog keys and ICU argument names aligned across locales", () => {
  const directory = NodePath.join(__dirname, "translations");
  const read = (locale: string): Record<string, string> =>
    JSON.parse(NodeFS.readFileSync(NodePath.join(directory, `${locale}.json`), "utf8"));
  const english = read("en");
  for (const locale of ["de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]) {
    const translated = read(locale);
    expect(Object.keys(translated).sort(), locale).toEqual(Object.keys(english).sort());
    for (const [key, source] of Object.entries(english)) {
      expect(extractIcuArgs(translated[key] ?? ""), `${locale}: ${key}`).toEqual(
        extractIcuArgs(source),
      );
    }
  }
});

it("does not repeat catalog keys in the raw JSON", () => {
  const directory = NodePath.join(__dirname, "translations");
  for (const locale of ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]) {
    const contents = NodeFS.readFileSync(NodePath.join(directory, `${locale}.json`), "utf8");
    const keys = [...contents.matchAll(/^\s*"([a-f0-9]{16})":/gmu)].map((match) => match[1]);
    expect(new Set(keys).size, locale).toBe(keys.length);
  }
});
