import { afterEach, describe, expect, it, vi } from "vite-plus/test";

// Hermes on iOS ships Intl.Collator, DateTimeFormat and NumberFormat only. A module that calls a
// missing Intl constructor at import time throws before React mounts, so the native splash never
// hides (TestFlight 29945313). src/hermesRuntimeSafety.test.ts guards every module the bundle loads.
describe("safeGT on Hermes without Intl.PluralRules", () => {
  const original = Intl.PluralRules;

  afterEach(() => {
    Object.defineProperty(Intl, "PluralRules", { value: original, configurable: true, writable: true });
    vi.resetModules();
  });

  it("loads and picks English plural branches", async () => {
    Object.defineProperty(Intl, "PluralRules", { value: undefined, configurable: true, writable: true });
    vi.resetModules();
    const { fallbackTranslate } = await import("./safeGT");
    const template = "{count, plural, one {# machine} other {# machines}}";
    expect(fallbackTranslate(template, { count: 1 })).toBe("1 machine");
    expect(fallbackTranslate(template, { count: -1 })).toBe("-1 machine");
    expect(fallbackTranslate(template, { count: 0 })).toBe("0 machines");
    expect(fallbackTranslate(template, { count: 1.5 })).toBe("1.5 machines");
    expect(fallbackTranslate(template, { count: 21 })).toBe("21 machines");
  });

  it("matches Intl.PluralRules('en') including its 3-digit rounding", async () => {
    const rules = new original("en");
    Object.defineProperty(Intl, "PluralRules", { value: undefined, configurable: true, writable: true });
    vi.resetModules();
    const { fallbackTranslate } = await import("./safeGT");
    const template = "{n, plural, one {one} other {other}}";
    for (const n of [0, -0, 1, -1, 2, 1.5, 0.9999, 1.0001, 1.0004, 1.0005, 1.001, 0.9995, 0.99949, 1.00049, 1e21, -21]) {
      expect(fallbackTranslate(template, { n }), String(n)).toBe(rules.select(n));
    }
  });
});
