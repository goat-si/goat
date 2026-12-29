import { describe, expect, it } from "vitest";
import { isValidSearchUrlTemplate, resolveSearchUrlTemplate } from "./preview.ts";

const valid = "https://search.example/?q=%s";
const missing = "https://search.example/?q=";
const script = "javascript:alert('%s')";
const host = "https://%s.example.com/";

describe("resolveSearchUrlTemplate", () => {
  it("uses a valid custom template and falls back to DuckDuckGo for an unusable one", () => {
    const custom = (browserCustomSearchUrl: string) =>
      resolveSearchUrlTemplate({ browserSearchEngine: "custom", browserCustomSearchUrl });
    expect(custom(" " + valid + " ")).toBe(valid);
    for (const url of [missing, script, host, "https://%s@search.example/?q=%s"]) {
      expect(custom(url)).toBe("https://duckduckgo.com/?q=%s");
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
    for (const url of [
      "", missing, "ftp://search.example/?q=%s", script, host,
      "https://%s@search.example/", "https://search.example:%s/", "search.example/?q=%s",
    ]) {
      expect(isValidSearchUrlTemplate(url)).toBe(false);
    }
    expect(isValidSearchUrlTemplate(" " + valid)).toBe(true);
  });
});
