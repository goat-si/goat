// GOAT browser E2E matrix (2026-12-09): every scene x light/dark x desktop 1280x800 / mobile 390x844, with a structured
// result per cell (console errors, failed requests, DOM summary, painted theme, screenshot). Against the vite fake host
// by default (the #4794 demo presets); GOAT2_E2E_BASE_URL points it at a live isolated scratch host instead (live
// scenes only). scripts/goat-browser-e2e.ts runs it and writes verdict.json; the same matrix runs in GOAT's own
// browser through the cell that script prints with --goat-cell.
import * as fs from "node:fs";
import * as path from "node:path";
import { expect, test } from "@playwright/test";
import { expectedText, matrixCells, reportUrl, sceneUrl, type CellResult, type FailedRequest, type MatrixTheme } from "./matrix/matrix.ts";

const live = Boolean(process.env["GOAT2_E2E_BASE_URL"]);
const scenes = (process.env["GOAT2_E2E_SCENES"] ?? "").split(",").map((s) => s.trim()).filter(Boolean);
const evidenceDir = path.resolve(process.env["GOAT2_E2E_EVIDENCE_DIR"] ?? path.join(import.meta.dirname, ".results", "goat-browser-matrix"));
const SETTLE_MS = 10_000;

/** Requests that never count as failures: the browser's own favicon probe. */
const IGNORED_FAILURE = /\/favicon\.ico(?:$|\?)/;

/** What is wrong with a settled cell; empty means it passes. */
function cellProblems(input: {
  readonly theme: MatrixTheme;
  readonly expectText?: string;
  readonly viewportWidth: number;
  readonly layoutWidth: number;
  readonly consoleErrors: ReadonlyArray<string>;
  readonly failedRequests: ReadonlyArray<FailedRequest>;
  readonly dom: CellResult["dom"];
  readonly bodyText: string;
  readonly paintedLuminance: number | null;
}): string[] {
  const problems: string[] = [];
  // A phone lays out a page without a width=device-width viewport 980px wide and zooms it out.
  if (input.layoutWidth !== input.viewportWidth) problems.push("laid out " + input.layoutWidth + "px wide in a " + input.viewportWidth + "px viewport");
  if (input.dom.errorBoundary) problems.push("the root error boundary is showing");
  if (input.dom.textChars === 0) problems.push("the page rendered no text");
  if (input.expectText !== undefined && !input.bodyText.includes(input.expectText)) problems.push("missing text " + JSON.stringify(input.expectText));
  if (input.consoleErrors.length > 0) problems.push(input.consoleErrors.length + " console error(s)");
  if (input.failedRequests.length > 0) problems.push(input.failedRequests.length + " failed request(s)");
  if (input.paintedLuminance !== null) {
    if (input.theme === "dark" && input.paintedLuminance > 0.4) problems.push("dark theme painted a light page (luminance " + input.paintedLuminance.toFixed(2) + ")");
    if (input.theme === "light" && input.paintedLuminance < 0.25) problems.push("light theme painted a dark page (luminance " + input.paintedLuminance.toFixed(2) + ")");
  }
  return problems;
}


for (const cell of matrixCells({ live, scenes })) {
  test(cell.id, async ({ browser, baseURL }) => {
    const started = Date.now();
    const context = await browser.newContext({
      viewport: { width: cell.viewport.width, height: cell.viewport.height },
      isMobile: cell.viewport.isMobile,
      hasTouch: cell.viewport.hasTouch,
      colorScheme: cell.theme,
      reducedMotion: "reduce",
      deviceScaleFactor: 1,
    });
    const page = await context.newPage();
    const consoleErrors: string[] = [];
    const failedRequests: FailedRequest[] = [];
    page.on("console", (message) => {
      if (message.type() === "error") consoleErrors.push(message.text().slice(0, 500));
    });
    page.on("pageerror", (error) => consoleErrors.push(String(error.message).slice(0, 500)));
    page.on("requestfailed", (request) => {
      if (IGNORED_FAILURE.test(request.url())) return;
      const error = request.failure()?.errorText ?? "failed";
      // A navigation away aborts in-flight requests; that is not a failure of the page.
      if (error === "net::ERR_ABORTED") return;
      failedRequests.push({ method: request.method(), url: reportUrl(request.url()), error });
    });
    page.on("response", (response) => {
      if (response.status() >= 400 && !IGNORED_FAILURE.test(response.url())) {
        failedRequests.push({ method: response.request().method(), url: reportUrl(response.url()), status: response.status() });
      }
    });

    const url = sceneUrl(baseURL as string, cell.scene.path);
    await page.goto(url);
    await page.waitForLoadState("networkidle", { timeout: SETTLE_MS }).catch(() => undefined);
    const snapshot = await page.evaluate(() => {
      const parse = (value: string) => {
        const m = /rgba?\(([^)]+)\)/.exec(value);
        if (!m) return null;
        const parts = (m[1] as string).split(/[ ,/]+/).filter(Boolean).map(Number);
        return { r: parts[0] ?? 0, g: parts[1] ?? 0, b: parts[2] ?? 0, a: parts.length > 3 ? (parts[3] ?? 1) : 1 };
      };
      const lin = (c: number) => { const v = c / 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
      // The painted background at the middle of the page: the first ancestor with an opaque-enough color.
      let el = document.elementFromPoint(Math.round(window.innerWidth / 2), Math.round(window.innerHeight / 2)) as HTMLElement | null;
      let color = null as ReturnType<typeof parse>;
      while (el) {
        const c = parse(getComputedStyle(el).backgroundColor);
        if (c && c.a >= 0.5) { color = c; break; }
        el = el.parentElement;
      }
      color ??= parse(getComputedStyle(document.body).backgroundColor);
      const text = document.body.innerText;
      return {
        title: document.title.slice(0, 256),
        elements: document.getElementsByTagName("*").length,
        text: text.slice(0, 50_000),
        textChars: text.trim().length,
        errorBoundary: document.querySelector("[data-root-error-boundary]") !== null,
        luminance: color ? 0.2126 * lin(color.r) + 0.7152 * lin(color.g) + 0.0722 * lin(color.b) : null,
        layoutWidth: window.innerWidth,
      };
    });
    const dom = { title: snapshot.title, elements: snapshot.elements, textChars: snapshot.textChars, errorBoundary: snapshot.errorBoundary };
    const problems = cellProblems({
      theme: cell.theme,
      ...(expectedText(cell) !== undefined ? { expectText: expectedText(cell) as string } : {}),
      viewportWidth: cell.viewport.width,
      layoutWidth: snapshot.layoutWidth,
      consoleErrors,
      failedRequests,
      dom,
      bodyText: snapshot.text,
      paintedLuminance: snapshot.luminance,
    });
    const file = cell.id.replaceAll("/", "__");
    fs.mkdirSync(path.join(evidenceDir, "cells"), { recursive: true });
    const screenshot = path.join(evidenceDir, file + ".png");
    await page.screenshot({ path: screenshot });
    const result: CellResult = {
      id: cell.id,
      scene: cell.scene.id,
      theme: cell.theme,
      viewport: cell.viewport.name,
      url: reportUrl(url),
      pass: problems.length === 0,
      problems,
      consoleErrors,
      failedRequests,
      dom,
      paintedLuminance: snapshot.luminance,
      screenshot,
      durationMs: Date.now() - started,
    };
    fs.writeFileSync(path.join(evidenceDir, "cells", file + ".json"), JSON.stringify(result, null, 2) + "\n");
    await context.close();
    expect(problems, cell.id).toEqual([]);
  });
}
