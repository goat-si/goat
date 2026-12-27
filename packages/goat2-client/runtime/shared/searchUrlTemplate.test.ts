import type { BrowserSearchEngine } from "@goat2/contracts";
import { describe, expect, it } from "vitest";
import { isValidSearchUrlTemplate, resolveSearchUrlTemplate } from "./preview.ts";

describe("resolveSearchUrlTemplate", () => {
  it("uses a valid custom template and falls back to DuckDuckGo for an unusable one", () => {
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
