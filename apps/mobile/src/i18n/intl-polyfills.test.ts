import * as NodeModule from "node:module";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

// Hermes builds differ in which Intl APIs they ship natively (getCanonicalLocales, Locale, DisplayNames). The @formatjs
// implementations are large CommonJS modules, so the splash path must not evaluate one when the native API passes its
// should-polyfill check. Node ships native getCanonicalLocales and Locale that pass; its DisplayNames fails the script
// name check (of("arab") is not "Arabic"), so it is polyfilled here exactly as on a runtime without it.
const nodeRequire = NodeModule.createRequire(import.meta.url);
const FORMATJS = /@formatjs[\\/]/;
const IMPLEMENTATION = /@formatjs[\\/](intl-getcanonicallocales|intl-locale|intl-displaynames)[\\/]index\.js$/;
const INTL_KEYS = ["getCanonicalLocales", "Locale", "DisplayNames"] as const;
const nativeIntl = new Map(INTL_KEYS.map((key) => [key, Object.getOwnPropertyDescriptor(Intl, key)]));
const native = (key: (typeof INTL_KEYS)[number]) => nativeIntl.get(key)?.value as unknown;

function evaluatedImplementations(): ReadonlyArray<string> {
  const packages = new Set<string>();
  for (const file of Object.keys(nodeRequire.cache)) {
    const match = IMPLEMENTATION.exec(file);
    if (match) packages.add(match[1]!);
  }
  return [...packages].sort();
}

function forgetFormatjs() {
  for (const file of Object.keys(nodeRequire.cache)) {
    if (FORMATJS.test(file)) delete nodeRequire.cache[file];
  }
}

function removeNativeIntl(...keys: ReadonlyArray<(typeof INTL_KEYS)[number]>) {
  for (const key of keys) Reflect.deleteProperty(Intl, key);
}

async function loadPolyfills() {
  vi.resetModules();
  await import("./intl-polyfills");
}

/** A native Intl.DisplayNames stand-in that passes the library's checks unless it drops English. */
function nativeDisplayNames(options: { readonly supportsEnglish: boolean }) {
  const names: Readonly<Record<string, string>> = { CA: "Canada", arab: "Arabic", ko: "Korean" };
  return class DisplayNames {
    static supportedLocalesOf(locales: string | ReadonlyArray<string>) {
      return options.supportsEnglish ? [locales].flat() : [];
    }
    of(code: string) {
      return names[code] ?? code;
    }
  };
}

describe("intl-polyfills", () => {
  beforeEach(forgetFormatjs);

  afterEach(() => {
    for (const [key, descriptor] of nativeIntl) {
      if (descriptor) Object.defineProperty(Intl, key, descriptor);
      else Reflect.deleteProperty(Intl, key);
    }
    forgetFormatjs();
  });

  it("keeps native Intl.getCanonicalLocales and Intl.Locale without evaluating their polyfills", async () => {
    await loadPolyfills();
    expect(evaluatedImplementations()).not.toContain("intl-getcanonicallocales");
    expect(evaluatedImplementations()).not.toContain("intl-locale");
    expect(Intl.getCanonicalLocales).toBe(native("getCanonicalLocales"));
    expect(Intl.Locale).toBe(native("Locale"));
  });

  it("installs only the polyfill for the API the runtime lacks", async () => {
    removeNativeIntl("Locale");
    await loadPolyfills();
    expect(Intl.Locale).not.toBe(native("Locale"));
    expect(new Intl.Locale("ko-Kore-KR").maximize().language).toBe("ko");
    expect(Intl.getCanonicalLocales).toBe(native("getCanonicalLocales"));
  });

  it("keeps a native Intl.DisplayNames that passes the checks without evaluating its polyfill", async () => {
    const NativeDisplayNames = nativeDisplayNames({ supportsEnglish: true });
    Object.defineProperty(Intl, "DisplayNames", { value: NativeDisplayNames, configurable: true, writable: true });
    await loadPolyfills();
    expect(evaluatedImplementations()).toEqual([]);
    expect(Intl.DisplayNames).toBe(NativeDisplayNames);
  });

  it("replaces a native Intl.DisplayNames without English and loads the English names", async () => {
    const NativeDisplayNames = nativeDisplayNames({ supportsEnglish: false });
    Object.defineProperty(Intl, "DisplayNames", { value: NativeDisplayNames, configurable: true, writable: true });
    await loadPolyfills();
    expect(evaluatedImplementations()).toEqual(["intl-displaynames"]);
    expect(Intl.DisplayNames).not.toBe(NativeDisplayNames);
    expect(new Intl.DisplayNames(["en"], { type: "region" }).of("KR")).toBe("South Korea");
  });

  it("installs working polyfills with English display names on a runtime without them", async () => {
    removeNativeIntl(...INTL_KEYS);
    await loadPolyfills();
    expect(evaluatedImplementations()).toEqual(["intl-displaynames", "intl-getcanonicallocales", "intl-locale"]);
    expect(Intl.getCanonicalLocales(["ko-KR", "en-US"])).toEqual(["ko-KR", "en-US"]);
    expect(new Intl.Locale("en-US").language).toBe("en");
    expect(new Intl.DisplayNames(["en"], { type: "language" }).of("ko")).toBe("Korean");
  });
});
