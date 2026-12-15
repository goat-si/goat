import * as NodeModule from "node:module";
import { supportedLocales } from "@formatjs/intl-displaynames/supported-locales.generated";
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

// Counts calls of the installed Intl.DisplayNames shouldPolyfill() that intl-polyfills.ts makes, and the Intl.Locale
// objects built while one runs.
const displayNamesCheck = vi.hoisted(() => ({ calls: 0, running: false, locales: 0 }));
vi.mock("@formatjs/intl-displaynames/should-polyfill", async (importOriginal) => {
  const installed = await importOriginal<typeof import("@formatjs/intl-displaynames/should-polyfill")>();
  return {
    ...installed,
    shouldPolyfill: (locale?: string) => {
      displayNamesCheck.calls += 1;
      displayNamesCheck.running = true;
      try {
        return installed.shouldPolyfill(locale);
      } finally {
        displayNamesCheck.running = false;
      }
    },
  };
});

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

/**
 * Swaps in a native Intl.Locale that counts the objects built during a display names check. When that check finds no
 * usable implementation, its locale matcher builds and maximizes an Intl.Locale for each supported locale.
 */
function countLocalesBuiltByCheck() {
  const NativeLocale = native("Locale") as typeof Intl.Locale;
  class CountingLocale extends NativeLocale {
    constructor(...args: ConstructorParameters<typeof Intl.Locale>) {
      super(...args);
      if (displayNamesCheck.running) displayNamesCheck.locales += 1;
    }
  }
  Object.defineProperty(Intl, "Locale", { value: CountingLocale, configurable: true, writable: true });
}

function displayNamesCheckCounts() {
  return { calls: displayNamesCheck.calls, locales: displayNamesCheck.locales };
}

async function loadPolyfills() {
  vi.resetModules();
  await import("./intl-polyfills");
}

function expectEnglishDisplayNames() {
  expect(new Intl.DisplayNames(["en"], { type: "language" }).of("ko")).toBe("Korean");
  expect(new Intl.DisplayNames(["en"], { type: "region" }).of("KR")).toBe("South Korea");
  expect(new Intl.DisplayNames(["en"], { type: "region" }).of("CA")).toBe("Canada");
  expect(new Intl.DisplayNames(["en"], { type: "script" }).of("Arab")).toBe("Arabic");
}

const WORKING_NAMES: Readonly<Record<string, string>> = { CA: "Canada", arab: "Arabic", ko: "Korean" };

interface NativeDisplayNamesOptions {
  readonly supportsEnglish?: boolean;
  readonly names?: Readonly<Record<string, string>>;
  readonly throws?: boolean;
}

/** A native Intl.DisplayNames stand-in that passes the library's checks unless an option breaks it. */
function nativeDisplayNames({ supportsEnglish = true, names = WORKING_NAMES, throws = false }: NativeDisplayNamesOptions) {
  return class DisplayNames {
    static supportedLocalesOf(locales: string | ReadonlyArray<string>) {
      return supportsEnglish ? [locales].flat() : [];
    }
    constructor() {
      if (throws) throw new RangeError("Incorrect locale information provided");
    }
    of(code: string) {
      return names[code] ?? code;
    }
  };
}

describe("intl-polyfills", () => {
  beforeEach(() => {
    forgetFormatjs();
    Object.assign(displayNamesCheck, { calls: 0, running: false, locales: 0 });
  });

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
    const NativeDisplayNames = nativeDisplayNames({});
    Object.defineProperty(Intl, "DisplayNames", { value: NativeDisplayNames, configurable: true, writable: true });
    countLocalesBuiltByCheck();
    await loadPolyfills();
    expect(displayNamesCheckCounts()).toEqual({ calls: 1, locales: 0 });
    expect(evaluatedImplementations()).toEqual([]);
    expect(Intl.DisplayNames).toBe(NativeDisplayNames);
  });

  // The installed checks still judge a native implementation: shouldPolyfill() runs once and, where it finds a fault,
  // searches every supported locale (a constructor that throws is caught before that search).
  it.each<{ readonly fault: string; readonly native: NativeDisplayNamesOptions; readonly searches: boolean }>([
    { fault: "without English", native: { supportsEnglish: false }, searches: true },
    { fault: "missing ICU region data", native: { names: { ...WORKING_NAMES, CA: "CA" } }, searches: true },
    { fault: "with the script name bug", native: { names: { ...WORKING_NAMES, arab: "Arab" } }, searches: true },
    { fault: "that throws", native: { throws: true }, searches: false },
  ])("replaces a native Intl.DisplayNames $fault and loads the English names", async ({ native, searches }) => {
    const NativeDisplayNames = nativeDisplayNames(native);
    Object.defineProperty(Intl, "DisplayNames", { value: NativeDisplayNames, configurable: true, writable: true });
    countLocalesBuiltByCheck();
    await loadPolyfills();
    expect(displayNamesCheck.calls).toBe(1);
    if (searches) expect(displayNamesCheck.locales).toBeGreaterThanOrEqual(supportedLocales.length);
    else expect(displayNamesCheck.locales).toBe(0);
    expect(evaluatedImplementations()).toEqual(["intl-displaynames"]);
    expect(Intl.DisplayNames).not.toBe(NativeDisplayNames);
    expectEnglishDisplayNames();
  });

  // Hermes ships no Intl.DisplayNames. shouldPolyfill() would answer "install" only after matching "en" against every
  // locale the package supports, so the missing constructor alone decides and that search never runs.
  it("installs Intl.DisplayNames with English names on a runtime without it, skipping the locale search", async () => {
    removeNativeIntl("DisplayNames");
    countLocalesBuiltByCheck();
    await loadPolyfills();
    expect(displayNamesCheckCounts()).toEqual({ calls: 0, locales: 0 });
    expect(evaluatedImplementations()).toEqual(["intl-displaynames"]);
    expectEnglishDisplayNames();
  });

  it("installs working polyfills with English display names on a runtime without them", async () => {
    removeNativeIntl(...INTL_KEYS);
    await loadPolyfills();
    expect(displayNamesCheck.calls).toBe(0);
    expect(evaluatedImplementations()).toEqual(["intl-displaynames", "intl-getcanonicallocales", "intl-locale"]);
    expect(Intl.getCanonicalLocales(["ko-KR", "en-US"])).toEqual(["ko-KR", "en-US"]);
    expect(new Intl.Locale("en-US").language).toBe("en");
    expectEnglishDisplayNames();
  });
});
