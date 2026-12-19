import { describe, expect, it } from "vitest";

import { removeExternalChartScripts } from "./vizChartRuntimeLinear.ts";

const EXTERNAL_CHART_SCRIPT_RE =
  /<script\b[^>]*\bsrc\s*=\s*(?:"[^"]*(?:cdn\.jsdelivr\.net\/npm\/chart\.js|cdnjs\.cloudflare\.com\/ajax\/libs\/Chart\.js|unpkg\.com\/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)[^"]*"|'[^']*(?:cdn\.jsdelivr\.net\/npm\/chart\.js|cdnjs\.cloudflare\.com\/ajax\/libs\/Chart\.js|unpkg\.com\/chart\.js|chart(?:\.umd)?(?:\.min)?\.js)[^']*')[^>]*>\s*<\/script>/gi;

function vectors(): string[] {
  const atoms = [
    "<script",
    "</script>",
    "src",
    "=",
    "\"",
    "'",
    ">",
    " ",
    "\r\n",
    "chart.js",
    "chart.umd.min.js",
    "cdn.jsdelivr.net/npm/chart.js",
    "cdnjs.cloudflare.com/ajax/libs/Chart.js",
    "unpkg.com/chart.js",
    "x",
    "🙂",
  ];
  const out = [
    "",
    "normal html",
    '<script src="https://cdn.jsdelivr.net/npm/chart.js"></script>',
    "<SCRIPT data-x='>' src = 'https://unpkg.com/chart.js'>\r\n</SCRIPT>",
    '<script src="https://example.test/app.js"></script>',
    '<script src="https://e.test/chart.umd.min.js"></script><p>keep</p>',
    '<script src="https://e.test/chart.js>quoted"></script>',
  ];
  let seed = 0xc4a7;
  for (let index = 0; index < 500; index += 1) {
    let value = "";
    for (let part = 0; part < 75; part += 1) {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      value += atoms[seed % atoms.length] ?? "";
    }
    out.push(value);
  }
  return out;
}

describe("linear external Chart.js script removal", () => {
  it("matches the original global replacement exactly", () => {
    for (const value of vectors()) {
      const meter = { steps: 0 };
      expect(removeExternalChartScripts(value, meter), JSON.stringify(value)).toBe(
        value.replace(EXTERNAL_CHART_SCRIPT_RE, ""),
      );
      expect(meter.steps).toBeLessThanOrEqual(12 * value.length + 12);
    }
  });

  it("bounds repeated unclosed script and src shapes", () => {
    for (const hostile of [
      "<script ".repeat(7_222),
      `<script src="${"x".repeat(65_000)}`,
      `<script src="chart.js${"x".repeat(65_000)}`,
    ]) {
      const meter = { steps: 0 };
      removeExternalChartScripts(hostile, meter);
      expect(meter.steps).toBeLessThanOrEqual(12 * hostile.length + 12);
    }
  });
});
