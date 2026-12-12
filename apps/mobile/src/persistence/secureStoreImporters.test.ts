// @effect-diagnostics nodeBuiltinImport:off - reads real source files on disk.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

/**
 * expo-secure-store has one importer in app code: persistence/namespaced-secure-store.ts, whose secureStore adds legacy
 * key adoption and the simulator fallback and whose nativeSecretStore is the raw keychain. Everything else goes through
 * it, so a keychain call never bypasses that choice. Tests may vi.mock the package.
 */
const SOURCE_ROOT = NodePath.resolve(__dirname, "..");
const WRAPPER = "persistence/namespaced-secure-store.ts";
const TEST_ONLY = /(?:\.test\.[cm]?[jt]sx?$|\.testkit\.[cm]?[jt]sx?$|TestHarness\.[jt]sx?$|^testing\/)/;
// The package or one of its subpaths, in any quote a specifier can take (\u0060 is the backtick).
const QUOTE = "[\"'\u0060]";
const SPECIFIER = `${QUOTE}expo-secure-store(?:/[^"'\u0060]*)?${QUOTE}`;
const IMPORT_FORMS = [
  new RegExp(`\\bfrom\\s*${SPECIFIER}`),
  new RegExp(`\\bimport\\s*${SPECIFIER}`),
  new RegExp(`\\bimport\\s*\\(\\s*${SPECIFIER}`),
  new RegExp(`\\brequire\\s*\\(\\s*${SPECIFIER}`),
];

function sourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
    const full = NodePath.join(dir, entry.name);
    if (entry.isDirectory()) out.push(...sourceFiles(full));
    else if (/\.[cm]?[jt]sx?$/.test(entry.name) && !entry.name.endsWith(".d.ts")) out.push(full);
  }
  return out;
}

function importsSecureStore(source: string): boolean {
  return IMPORT_FORMS.some((form) => form.test(source));
}

describe("expo-secure-store importers", () => {
  it("recognizes every import form and ignores a mention", () => {
    expect(importsSecureStore('import * as S from "expo-secure-store";')).toBe(true);
    expect(importsSecureStore("import type { SecureStoreOptions } from 'expo-secure-store';")).toBe(true);
    expect(importsSecureStore('const S = await import("expo-secure-store");')).toBe(true);
    expect(importsSecureStore('type S = typeof import("expo-secure-store");')).toBe(true);
    expect(importsSecureStore('const S = require("expo-secure-store");')).toBe(true);
    expect(importsSecureStore('export { WHEN_UNLOCKED } from "expo-secure-store";')).toBe(true);
    expect(importsSecureStore('import { getItemAsync } from "expo-secure-store/build/SecureStore";')).toBe(true);
    expect(importsSecureStore("const S = await import(\u0060expo-secure-store\u0060);")).toBe(true);
    expect(importsSecureStore('const label = { keyStore: "expo-secure-store" }; // expo-secure-store')).toBe(false);
  });

  it("is imported only by the secure-store wrapper", () => {
    const importers = sourceFiles(SOURCE_ROOT)
      .map((file) => NodePath.relative(SOURCE_ROOT, file).split(NodePath.sep).join("/"))
      .filter((file) => !TEST_ONLY.test(file))
      .filter((file) => importsSecureStore(NodeFS.readFileSync(NodePath.join(SOURCE_ROOT, file), "utf8")));
    expect(importers).toEqual([WRAPPER]);
  });
});
