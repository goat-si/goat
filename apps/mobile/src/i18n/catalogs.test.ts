// @effect-diagnostics nodeBuiltinImport:off - reads the committed catalogs and screen sources.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { hashSource } from "generaltranslation/id";
import { describe, expect, it } from "vite-plus/test";

// `gt generate` cannot rebuild these catalogs here (screens take useGT through I18nProvider), so
// this contract is what keeps them in step with the strings the app renders.
const mobileRoot = NodePath.resolve(__dirname, "../..");
const translationsDir = NodePath.join(mobileRoot, "src/i18n/translations");
const gtConfig: { readonly locales: ReadonlyArray<string> } = JSON.parse(
  NodeFS.readFileSync(NodePath.join(mobileRoot, "gt.config.json"), "utf8"),
);

function readCatalog(locale: string): Record<string, string> {
  return JSON.parse(NodeFS.readFileSync(NodePath.join(translationsDir, `${locale}.json`), "utf8"));
}

function gtCalls() {
  const literals: Array<{
    readonly file: string;
    readonly source: string;
    readonly context: string | undefined;
  }> = [];
  const nonLiterals: string[] = [];
  const files = NodeFS.readdirSync(NodePath.join(mobileRoot, "src"), { recursive: true })
    .map(String)
    .filter((file) => /\.tsx?$/.test(file) && !/\.(test\.tsx?|d\.ts)$/.test(file));
  for (const file of files) {
    const text = NodeFS.readFileSync(NodePath.join(mobileRoot, "src", file), "utf8");
    for (const call of text.matchAll(/(?<![.\w])gt\(\s*/g)) {
      const rest = text.slice((call.index ?? 0) + call[0].length);
      const literal = /^"((?:[^"\\\n]|\\.)*)"/.exec(rest);
      if (!literal) {
        nonLiterals.push(`${file}: ${rest.slice(0, 40)}`);
        continue;
      }
      // GT hashes a string together with its $context, as gt("Copy", { $context: "verb" }).
      const context = /^\s*,\s*\{\s*\$context:\s*"([^"]*)"/.exec(rest.slice(literal[0].length));
      literals.push({ file, source: JSON.parse(literal[0]), context: context?.[1] });
    }
  }
  return { literals, nonLiterals };
}

describe("mobile translation catalogs", () => {
  it("has an English entry keyed by GT's hash for every gt() string the app renders", () => {
    const english = readCatalog("en");
    const { literals, nonLiterals } = gtCalls();

    expect(nonLiterals).toEqual([]);
    expect(literals.length).toBeGreaterThan(0);
    const mismatches = literals.flatMap(({ file, source, context }) => {
      const key = hashSource({
        source,
        ...(context === undefined ? {} : { context }),
        dataFormat: "ICU",
      });
      return english[key] === source ? [] : [`${file}: "${source}" needs ${key}`];
    });
    expect(mismatches).toEqual([]);
  });

  it("gives every shipped locale exactly the English key set", () => {
    const englishKeys = Object.keys(readCatalog("en")).sort();
    for (const locale of gtConfig.locales) {
      expect({ locale, keys: Object.keys(readCatalog(locale)).sort() }).toEqual({
        locale,
        keys: englishKeys,
      });
    }
  });

  it("preserves placeholders across every shipped locale", () => {
    const english = readCatalog("en");
    const placeholders = (text: string) =>
      [...(text.match(/\{[a-zA-Z0-9_]+\}/g) ?? [])].sort();
    for (const locale of gtConfig.locales) {
      const catalog = readCatalog(locale);
      const mismatches = Object.entries(english).flatMap(([key, source]) => {
        const expected = placeholders(source);
        const actual = placeholders(catalog[key] ?? "");
        return JSON.stringify(expected) === JSON.stringify(actual)
          ? []
          : [`${locale}:${key} expected ${expected.join(",")} got ${actual.join(",")}`];
      });
      expect(mismatches).toEqual([]);
    }
  });

  it("keeps Korean terminology consistent (provider = 프로바이더, fork = 분기)", () => {
    const ko = readCatalog("ko");
    const offenders = Object.entries(ko)
      .filter(([, value]) => /제공업체|공급자|포크/.test(value))
      .map(([key, value]) => `${key}: ${value}`);
    expect(offenders).toEqual([]);
  });
});
