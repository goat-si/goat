import { describe, expect, it } from "vitest";

import {
  normalizePreviewUrl,
  PreviewUrlNormalizationError,
  resolveAddressBarInput,
  resolveSearchUrlTemplate,
  isBlockedBrowserUrl,
} from "./preview.ts";
import { normalizeBlockedBrowserHost } from "@goat2/contracts";

describe("blocked browser hosts", () => {
  it("normalizes hosts including ports and rejects URLs and malformed entries", () => {
    expect(normalizeBlockedBrowserHost(" EXAMPLE.com. ")).toBe("example.com");
    expect(normalizeBlockedBrowserHost("BÜCHER.example")).toBe("xn--bcher-kva.example");
    expect(normalizeBlockedBrowserHost("[2001:0db8::1]")).toBe("[2001:db8::1]");
    expect(normalizeBlockedBrowserHost("example.com:443")).toBe("example.com");
    expect(normalizeBlockedBrowserHost("[2001:db8::1]:8080")).toBe("[2001:db8::1]");
    for (const invalid of [
      "",
      "https://example.com",
      "example.com:abc",
      "example.com:99999",
      "example.com/a",
      "user@example.com",
    ]) {
      expect(normalizeBlockedBrowserHost(invalid)).toBeNull();
    }
  });

  it("blob: and ws: frame URLs are matched by their origin host", () => {
    const hosts = ["blocked.example"];
    expect(isBlockedBrowserUrl("blob:https://blocked.example/uuid", hosts)).toBe(true);
    expect(isBlockedBrowserUrl("ws://blocked.example/socket", hosts)).toBe(true);
    expect(isBlockedBrowserUrl("wss://sub.blocked.example/", hosts)).toBe(true);
    expect(isBlockedBrowserUrl("blob:https://allowed.example/x", hosts)).toBe(false);
    expect(isBlockedBrowserUrl("data:text/plain,blocked.example", hosts)).toBe(false);
  });

  it("matches hosts and subdomains on every port, with exact IP matching", () => {
    expect(isBlockedBrowserUrl("https://a.example.com:8443/", ["example.com"])).toBe(true);
    expect(isBlockedBrowserUrl("http://example.com./", ["example.com"])).toBe(true);
    expect(isBlockedBrowserUrl("https://notexample.com/", ["example.com"])).toBe(false);
    expect(isBlockedBrowserUrl("http://127.0.0.1:8080/", ["127.0.0.1"])).toBe(true);
    expect(isBlockedBrowserUrl("http://[2001:db8::1]:80/", ["[2001:db8::1]"])).toBe(true);
    expect(isBlockedBrowserUrl("https://example.com/", [])).toBe(false);
  });
});

describe("resolveAddressBarInput", () => {
  it.each([
    ["localhost:3000/?next=https://example.com", "http://localhost:3000/?next=https://example.com"],
    ["127.0.0.1:3000/#https://example.com", "http://127.0.0.1:3000/#https://example.com"],
    ["example.com/https://example.org", "https://example.com/https://example.org"],
  ])("opens the outer address when it contains another URL: %s", (input, expected) => {
    expect(resolveAddressBarInput(input)).toBe(expected);
  });

  it("opens what users type as addresses", () => {
    expect(resolveAddressBarInput("localhost:5173")).toBe("http://localhost:5173/");
    expect(resolveAddressBarInput("127.0.0.1:3000/path")).toBe("http://127.0.0.1:3000/path");
    expect(resolveAddressBarInput("my-box.tailnet.ts.net")).toBe("https://my-box.tailnet.ts.net/");
    expect(resolveAddressBarInput("cnn.com")).toBe("https://cnn.com/");
    expect(resolveAddressBarInput("devbox:8080")).toBe("https://devbox:8080/");
    expect(resolveAddressBarInput(" https://example.com/a b ")).toBe("https://example.com/a%20b");
    expect(resolveAddressBarInput("example.com:8080")).toBe("https://example.com:8080/");
    expect(resolveAddressBarInput("[::1]:3000")).toBe("http://[::1]:3000/");
    expect(resolveAddressBarInput("app.localhost:5173")).toBe("http://app.localhost:5173/");
    expect(resolveAddressBarInput("192.168.1.5:3000")).toBe("https://192.168.1.5:3000/");
  });

  it("searches for text that is not an address", () => {
    expect(resolveAddressBarInput("weather")).toBe("https://duckduckgo.com/?q=weather");
    expect(resolveAddressBarInput("how to center a div")).toBe(
      "https://duckduckgo.com/?q=how%20to%20center%20a%20div",
    );
    expect(resolveAddressBarInput("what is cnn.com")).toBe(
      "https://duckduckgo.com/?q=what%20is%20cnn.com",
    );
    expect(resolveAddressBarInput("what is https://example.com")).toBe(
      "https://duckduckgo.com/?q=what%20is%20https%3A%2F%2Fexample.com",
    );
    expect(resolveAddressBarInput("what is 10:30")).toBe(
      "https://duckduckgo.com/?q=what%20is%2010%3A30",
    );
    expect(resolveAddressBarInput("note: buy milk")).toBe(
      "https://duckduckgo.com/?q=note%3A%20buy%20milk",
    );
  });

  it("still rejects empty input and unsupported schemes", () => {
    expect(() => resolveAddressBarInput("  ")).toThrow(PreviewUrlNormalizationError);
    expect(() => resolveAddressBarInput("ftp://example.com")).toThrow(PreviewUrlNormalizationError);
    expect(() => resolveAddressBarInput("mailto:alice@example.com")).toThrow(
      PreviewUrlNormalizationError,
    );
    expect(() => resolveAddressBarInput("data:text/plain,hello")).toThrow(
      PreviewUrlNormalizationError,
    );
    for (const input of ["ftp:21", "tel:5551234"]) {
      expect(() => resolveAddressBarInput(input)).toThrow(PreviewUrlNormalizationError);
    }
    expect(resolveAddressBarInput("devbox:8080")).toBe("https://devbox:8080/");
  });

  it("keeps passwords, files, scripts and page content from a search engine", () => {
    for (const input of [
      "user:pa ss@example.com", "user:p@ss word@example.com/a b", "https:user:pa ss@example.com", "user:pa ss@example.com please",
      "user:pass@intranet please", "user:pa ss@[::1]", "user:pa ss@devbox:8080", "alice@corp.com:pa ss@host.com", "//user:pass@example.com", "open https://user:pass@example.com",
      "file:/etc/my file.txt", "file: /etc/passwd", "C:\\Users\\me\\tax return.pdf", "\"C:\\Users\\me\\tax return.pdf\"", "\\\\server\\share\\tax return.pdf",
      "javascript:alert('a b')", "JavaScript: alert(1)", "\u200bjavascript:alert(1)",
      "data:text/html,<b>a b</b>", "view-source:https://example.com/a b", "mailto:alice@example.com hello",
    ]) expect(() => resolveAddressBarInput(input), input).toThrow(PreviewUrlNormalizationError);
  });

  it("still searches for text that only resembles them", () => {
    for (const input of [
      "data: science", "JavaScript: The Good Parts", "file: naming conventions", "c: programming", "http: explained",
      "note: mail bob@example.com", "alice@intranet", "12:30 meeting bob@example.com", "東京:天気 @nhk",
      "site:example.com bob@example.com", "-site:example.com bob@example.com", "from:bob@example.com invoices", "ext:pdf bob@example.com", "author:bob@example.com commits",
      "node:fs types @types/node", "Route::get @csrf", "what is https://medium.com/@user",
    ]) expect(resolveAddressBarInput(input), input).toBe("https://duckduckgo.com/?q=" + encodeURIComponent(input));
  });

  it("opens web addresses with too few slashes, and drops user names and passwords", () => {
    for (const input of ["https:/user:pass@example.com/x", "https:example.com/x", "https://user:pa ss@example.com/x", "alice@example.com/x"]) {
      expect(resolveAddressBarInput(input), input).toBe("https://example.com/x");
    }
    expect(resolveAddressBarInput("http:/example.com")).toBe("http://example.com/");
    for (const input of ["https:", "https:/", "https://"]) expect(() => resolveAddressBarInput(input), input).toThrow(PreviewUrlNormalizationError);
  });

  // With a pattern that goes back and forth this takes far longer than a test may.
  it("gets through long pasted text", () => {
    for (const text of ["a:b @" + "a.".repeat(75_000) + "@ x", "a:b" + " @a".repeat(50_000) + " x", "a:b" + " @a:".repeat(50_000) + "@ x"]) {
      expect(resolveAddressBarInput(text)).toContain("duckduckgo.com");
    }
  });

  it("searches with the given template and still opens addresses directly", () => {
    const google = resolveSearchUrlTemplate({
      browserSearchEngine: "google",
      browserCustomSearchUrl: "",
    });
    expect(resolveAddressBarInput("how to center a div", google)).toBe(
      "https://www.google.com/search?q=how%20to%20center%20a%20div",
    );
    expect(resolveAddressBarInput("cnn.com", google)).toBe("https://cnn.com/");
    expect(resolveAddressBarInput("a&b", "https://search.example/?q=%s&lang=en")).toBe(
      "https://search.example/?q=a%26b&lang=en",
    );
  });
});

describe("resolveSearchUrlTemplate", () => {
  it("uses a valid custom template and falls back to DuckDuckGo for an unusable one", () => {
    expect(
      resolveSearchUrlTemplate({
        browserSearchEngine: "custom",
        browserCustomSearchUrl: " https://search.example/?q=%s ",
      }),
    ).toBe("https://search.example/?q=%s");
    for (const browserCustomSearchUrl of [
      "https://search.example/?q=",
      "javascript:alert('%s')",
      "https://%s.example.com/",
      "https://%s@search.example/?q=%s",
    ]) {
      expect(
        resolveSearchUrlTemplate({ browserSearchEngine: "custom", browserCustomSearchUrl }),
      ).toBe("https://duckduckgo.com/?q=%s");
    }
  });
});

describe("normalizePreviewUrl", () => {
  it("discards URL userinfo before a browser address is submitted", () => {
    const destination = "http://127.0.0.1:4317/path?q=1#part";
    const input = new URL(destination);
    input.username = "fixture-user";
    input.password = "fixture-password";
    expect(resolveAddressBarInput(input.href) === destination).toBe(true);
  });

  it("strips fixed userinfo from a custom search destination", () => {
    const template = new URL("https://search.example/");
    template.username = "fixture-user";
    template.password = "fixture-password";
    expect(resolveAddressBarInput("two words", `${template.href}?q=%s`) ===
      "https://search.example/?q=two%20words").toBe(true);
  });

  it.each([
    ["127.0.0.2:3000/path", "http://127.0.0.2:3000/path"],
    ["127.255.255.254:443/path", "http://127.255.255.254:443/path"],
    ["0x7f.0.0.2:3000", "http://127.0.0.2:3000/"],
    ["127.0.0.2.example.com:3000", "https://127.0.0.2.example.com:3000/"],
    ["https://127.0.0.2:80/path", "https://127.0.0.2:80/path"],
    ["app.localhost:5173", "http://app.localhost:5173/"],
    ["https://app.localhost:5173", "https://app.localhost:5173/"],
    ["localhost.example.com:3000", "https://localhost.example.com:3000/"],
  ])("infers the scheme for loopback-looking %s", (input, expected) => {
    expect(normalizePreviewUrl(input)).toBe(expected);
  });

  it("tells agents how to open a blank tab and which URLs are accepted", () => {
    expect(() => normalizePreviewUrl("about:blank")).toThrow(
      /goat_preview_open, omit url when creating a new tab[^.]*blank tab/i,
    );
    expect(() => normalizePreviewUrl("about:blank")).toThrow(/http\(s\)/i);
    expect(() => normalizePreviewUrl("about:blank")).toThrow(/schemeless host/i);
  });

  it("rejects unparseable input without retaining credentials or tokens", () => {
    const rawUrl = "https://user:password@example.com:bad/path?access_token=secret#fragment";
    try {
      normalizePreviewUrl(rawUrl);
      expect.unreachable("expected URL normalization to fail");
    } catch (error) {
      expect(error).toBeInstanceOf(PreviewUrlNormalizationError);
      expect(error).toMatchObject({
        inputLength: rawUrl.length,
        reason: "parse",
        protocol: "https:",
      });
      expect(error).not.toHaveProperty("rawUrl");
      expect(error).not.toHaveProperty("cause");
      expect((error as PreviewUrlNormalizationError).message).not.toMatch(
        /user|password|access_token|secret|fragment/,
      );
    }
  });

  it("reports explicit non-web schemes instead of reading them as a host", () => {
    for (const [rawUrl, protocol] of [
      ["about:blank", "about:"],
      ["mailto:alice@example.com", "mailto:"],
      ["javascript:alert(1)", "javascript:"],
    ] as const) {
      expect(() => normalizePreviewUrl(rawUrl)).toThrow(
        expect.objectContaining({ reason: "unsupported-protocol", protocol }),
      );
    }
    expect(normalizePreviewUrl("localhost:3000")).toBe("http://localhost:3000/");
    expect(normalizePreviewUrl("devbox:8080")).toBe("https://devbox:8080/");
  });
});
