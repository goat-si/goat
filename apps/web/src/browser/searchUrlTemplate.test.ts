// searchUrlTemplate.ts: GOAT 1's cases (packages/shared/src/preview.test.ts), every engine, custom template edge
// cases, and parity sweeps comparing the local copy with the GOAT 1 module, alone and through resolveAddressBarInput.
import { BrowserSearchEngine as BrowserSearchEngineSchema, type BrowserSearchEngine as ContractsEngine } from "@goat2/contracts";
import * as v1 from "@goat2/client/runtime/shared/preview";
import { describe, expect, expectTypeOf, it } from "vitest";
import { isValidSearchUrlTemplate, resolveSearchUrlTemplate, type BrowserSearchEngine } from "./searchUrlTemplate";

const ENGINES = BrowserSearchEngineSchema.literals;

describe("resolveSearchUrlTemplate", () => {
  it("uses a valid custom template and falls back to DuckDuckGo for an unusable one (GOAT 1 case)", () => {
    expect(
      resolveSearchUrlTemplate({ browserSearchEngine: "custom", browserCustomSearchUrl: " https://search.example/?q=%s " }),
    ).toBe("https://search.example/?q=%s");
    for (const browserCustomSearchUrl of [
      "https://search.example/?q=",
      "javascript:alert('%s')",
      "https://%s.example.com/",
      "https://%s@search.example/?q=%s",
    ]) {
      expect(resolveSearchUrlTemplate({ browserSearchEngine: "custom", browserCustomSearchUrl })).toBe(
        "https://duckduckgo.com/?q=%s",
      );
    }
  });

  it("returns each engine's template and ignores the custom URL for built-in engines", () => {
    const expected: Record<Exclude<BrowserSearchEngine, "custom">, string> = {
      duckduckgo: "https://duckduckgo.com/?q=%s",
      google: "https://www.google.com/search?q=%s",
      bing: "https://www.bing.com/search?q=%s",
      brave: "https://search.brave.com/search?q=%s",
      kagi: "https://kagi.com/search?q=%s",
      ecosia: "https://www.ecosia.org/search?q=%s",
    };
    for (const [engine, template] of Object.entries(expected) as Array<[Exclude<BrowserSearchEngine, "custom">, string]>) {
      expect(resolveSearchUrlTemplate({ browserSearchEngine: engine, browserCustomSearchUrl: "https://x.example/?q=%s" })).toBe(
        template,
      );
    }
  });
});

describe("isValidSearchUrlTemplate", () => {
  it("accepts http(s) templates with %s after the authority", () => {
    expect(isValidSearchUrlTemplate("https://search.example/?q=%s")).toBe(true);
    expect(isValidSearchUrlTemplate("http://localhost:8080/search/%s")).toBe(true);
    expect(isValidSearchUrlTemplate("https://search.example/?q=%s#%s")).toBe(true);
    expect(isValidSearchUrlTemplate("https://user:pw@search.example/?q=%s")).toBe(true);
  });

  it("rejects missing %s, other schemes, %s in the host, port or credentials, and unparseable input", () => {
    expect(isValidSearchUrlTemplate("")).toBe(false);
    expect(isValidSearchUrlTemplate("https://search.example/?q=")).toBe(false);
    expect(isValidSearchUrlTemplate("ftp://search.example/?q=%s")).toBe(false);
    expect(isValidSearchUrlTemplate("javascript:alert('%s')")).toBe(false);
    expect(isValidSearchUrlTemplate("https://%s.example.com/")).toBe(false);
    expect(isValidSearchUrlTemplate("https://%s@search.example/")).toBe(false);
    expect(isValidSearchUrlTemplate("https://search.example:%s/")).toBe(false);
    expect(isValidSearchUrlTemplate("search.example/?q=%s")).toBe(false);
    expect(isValidSearchUrlTemplate(" https://search.example/?q=%s")).toBe(true);
  });
});

const CUSTOM_TEMPLATES = [
  "",
  "   ",
  "%s",
  "https://search.example/?q=%s",
  " https://search.example/?q=%s ",
  "HTTPS://Search.Example/?q=%s",
  "http://localhost:8080/search/%s",
  "https://search.example/?q=%s&lang=en",
  "https://search.example/?q=%s#%s",
  "https://search.example/?q=",
  "https://search.example/?q=%S",
  "https://%s.example.com/",
  "https://%s@search.example/?q=%s",
  "https://user:%s@search.example/",
  "https://search.example:%s/",
  "https://[::1]/?q=%s",
  "https://xn--bcher-kva.example/?q=%s",
  "https://bücher.example/?q=%s",
  "javascript:alert('%s')",
  "data:text/html,%s",
  "ftp://search.example/?q=%s",
  "search.example/?q=%s",
  "//search.example/?q=%s",
  "https:/search.example/?q=%s",
  "https://search.example/%s%s%s",
];
const ADDRESS_INPUTS = ["how to center a div", "cnn.com", "a&b", "localhost:5173", "日本語 検索", "100%"];

describe("parity with the GOAT 1 module", () => {
  it("covers every engine literal of the settings schema", () => {
    expectTypeOf<BrowserSearchEngine>().toEqualTypeOf<ContractsEngine>();
    expect([...ENGINES].sort()).toEqual(["bing", "brave", "custom", "duckduckgo", "ecosia", "google", "kagi"]);
  });

  it("validates every template the same as GOAT 1", () => {
    for (const template of CUSTOM_TEMPLATES) {
      expect(isValidSearchUrlTemplate(template), template).toBe(v1.isValidSearchUrlTemplate(template));
    }
  });

  it("resolves every engine and custom template the same as GOAT 1, alone and through the address bar", () => {
    let compared = 0;
    for (const browserSearchEngine of ENGINES) {
      for (const browserCustomSearchUrl of CUSTOM_TEMPLATES) {
        const settings = { browserSearchEngine, browserCustomSearchUrl };
        const local = resolveSearchUrlTemplate(settings);
        expect(local, JSON.stringify(settings)).toBe(v1.resolveSearchUrlTemplate(settings));
        for (const input of ADDRESS_INPUTS) {
          expect(v1.resolveAddressBarInput(input, local)).toBe(
            v1.resolveAddressBarInput(input, v1.resolveSearchUrlTemplate(settings)),
          );
        }
        compared += 1;
      }
    }
    expect(compared).toBe(ENGINES.length * CUSTOM_TEMPLATES.length);
  });
});
