import { describe, expect, it } from "vitest";
import { trimEdgeChars } from "./linearText.ts";
import { readGoatVizOpenLink, readHtmlRenderLinkRequest } from "./htmlRender.ts";

const APP_ORIGIN = "https://app.goat.test";
const MAX_LINK_BYTES = 32 * 1024;

function jsonRpcOpenLink(url: unknown, extra: Record<string, unknown> = {}) {
  return {
    jsonrpc: "2.0",
    id: 1,
    method: "ui/open-link",
    params: { url, ...extra },
  };
}

describe("htmlRender host link guards (G2-SEC-2)", () => {
  it("matches the original ASCII control/space edge trim with bounded scanning", () => {
    const original = /^[\u0000-\u0020]+|[\u0000-\u0020]+$/g;
    const trim = (value: string, meter?: { steps: number }) =>
      trimEdgeChars(value, (ch) => ch.charCodeAt(0) <= 0x20, meter);
    const atoms = ["\u0000", " ", "\r", "\n", "x", "🙂", "\u00a0", "\ufeff"];
    const vectors = ["", "normal link", "\r\n", "\r", "🙂", " ".repeat(65_000)];
    let seed = 0x11a7;
    for (let index = 0; index < 500; index += 1) {
      let value = "";
      for (let part = 0; part < 80; part += 1) {
        seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
        value += atoms[seed % atoms.length] ?? "";
      }
      vectors.push(value);
    }
    for (const value of vectors) {
      const meter = { steps: 0 };
      expect(trim(value, meter)).toBe(value.replace(original, ""));
      expect(meter.steps).toBeLessThanOrEqual(value.length + 2);
    }
  });

  it("allows legitimate external http(s) URLs and trims only ASCII edges", () => {
    expect(
      readGoatVizOpenLink({ type: "goat/open-link", href: "https://example.com" }),
    ).toEqual({
      type: "goat/open-link",
      href: "https://example.com",
      metaKey: false,
      ctrlKey: false,
    });

    expect(
      readGoatVizOpenLink({
        type: "goat/open-link",
        href: " https://example.com/@user/docs?tab=1#top ",
        metaKey: true,
      }),
    ).toEqual({
      type: "goat/open-link",
      href: "https://example.com/@user/docs?tab=1#top",
      metaKey: true,
      ctrlKey: false,
    });

    expect(
      readHtmlRenderLinkRequest(jsonRpcOpenLink("http://example.org/path?q=1")),
    ).toEqual({
      id: 1,
      url: "http://example.org/path?q=1",
      metaKey: false,
      ctrlKey: false,
    });
  });

  it("blocks relative paths, fragment bypasses, scheme obfuscation, credentials, C0/DEL, >32 KiB, and Unicode whitespace tricks", () => {
    const oversizedAscii = `https://example.com/${"a".repeat(MAX_LINK_BYTES)}`;
    const oversizedUtf8 = `https://example.com/${"가".repeat(Math.ceil(MAX_LINK_BYTES / 3) + 1)}`;
    const percentExpanded = `https://example.com/${" ".repeat(11_500)}x`;

    const blockedVectors: ReadonlyArray<readonly [string, string]> = [
      ["relative root path", "/settings"],
      ["relative shell path", "/live-visual-shell.html"],
      ["protocol-relative", "//evil.example/path"],
      ["fragment", "#section"],
      ["space-padded fragment", " #hash"],
      ["unicode NBSP fragment", "\u00a0#hash"],
      ["BOM fragment", "\ufeff#hash"],
      ["tab-prefixed javascript", "\tjavascript:alert(1)"],
      ["embedded-tab javascript", "java\tscript:alert(1)"],
      ["newline-prefixed javascript", "\njavascript:alert(1)"],
      ["single-slash https:/path", "https:/path"],
      ["single-slash https:/settings", "https:/settings"],
      ["triple-slash https:///path", "https:///path"],
      ["backslash authority", "https:\\\\evil.example/path"],
      ["single-backslash", "https:\\path"],
      ["schemeless-slash", "https:path"],
      ["user:pass credentials", "https://user:pass@example.com/secret"],
      ["user-only credentials", "https://user@example.com/secret"],
      ["pass-only credentials", "https://:pass@example.com/secret"],
      ["empty credentials delimiter", "https://:@example.com/secret"],
      ["bare @ authority delimiter", "https://@example.com/secret"],
      ["NUL C0 control char", "https://example.com/a\u0000b"],
      ["unit separator C0 char", "https://example.com/a\u001fb"],
      ["CR/LF control chars", "https://example.com/a\r\nb"],
      ["tab inside URL", "https://example.com/a\tb"],
      ["tab inside scheme", "ht\ttps://example.com/a"],
      ["DEL 0x7f control char", "https://example.com/a\u007fb"],
      ["oversized ASCII > 32 KiB", oversizedAscii],
      ["oversized UTF-8 > 32 KiB", oversizedUtf8],
      ["percent-expanded > 32 KiB", percentExpanded],
      ["leading Unicode NBSP", "\u00a0https://example.com"],
      ["leading Unicode em-space", "\u2003https://example.com"],
      ["leading Unicode ideographic space", "\u3000https://example.com"],
      ["leading BOM", "\ufeffhttps://example.com"],
      ["trailing Unicode NBSP on host", "https://example.com\u00a0"],
    ];

    for (const [label, href] of blockedVectors) {
      expect(
        readGoatVizOpenLink({ type: "goat/open-link", href }),
        `readGoatVizOpenLink must reject ${label}`,
      ).toBeUndefined();
      expect(
        readHtmlRenderLinkRequest(jsonRpcOpenLink(href)),
        `readHtmlRenderLinkRequest must reject ${label}`,
      ).toBeUndefined();
    }
  });

  it("blocks same-origin URLs when currentOrigin is configured", () => {
    const opts = { currentOrigin: APP_ORIGIN };
    const sameOriginUrls = [
      "https://app.goat.test/settings",
      "https://app.goat.test/live-visual-shell.html#hash",
      "https://APP.GOAT.TEST:443/settings",
      "https://app.goat.test",
    ];
    for (const url of sameOriginUrls) {
      expect(
        readGoatVizOpenLink({ type: "goat/open-link", href: url }, opts),
        `same-origin ${url} must be rejected`,
      ).toBeUndefined();
      expect(
        readHtmlRenderLinkRequest(jsonRpcOpenLink(url), opts),
        `same-origin ${url} must be rejected`,
      ).toBeUndefined();
    }

    // Cross-origin URL remains allowed
    expect(
      readGoatVizOpenLink({ type: "goat/open-link", href: "https://docs.example.com/guide" }, opts),
    ).toEqual({
      type: "goat/open-link",
      href: "https://docs.example.com/guide",
      metaKey: false,
      ctrlKey: false,
    });
  });
});
