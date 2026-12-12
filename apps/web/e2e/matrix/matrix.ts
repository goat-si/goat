// One definition of the GOAT browser E2E matrix (2026-12-09): themes x viewports x scenes, shared by the Playwright
// spec (goat-browser-matrix.spec.ts), the runner (scripts/goat-browser-e2e.ts) and the goat_screen_run cell it prints,
// so a check in Playwright and the same check in GOAT's own browser (tab.emulate / tab.network / tab.analyze) agree.
// Pure: no Playwright import.

export type MatrixTheme = "light" | "dark";

export interface MatrixViewport {
  readonly name: "desktop" | "mobile";
  readonly width: number;
  readonly height: number;
  readonly isMobile: boolean;
  readonly hasTouch: boolean;
}

export interface MatrixScene {
  readonly id: string;
  /** Appended to the base url; "" opens the base url exactly as given (a live host's own address). */
  readonly path: string;
  /** Needs the vite fake host (?fake= / #4794 demo= presets); skipped against a live host. */
  readonly fakeOnly: boolean;
  /** Text the page must contain once settled, per viewport when the layouts differ. */
  readonly expectText?: string | Readonly<Record<MatrixViewport["name"], string>>;
  readonly description: string;
}

export interface MatrixCell {
  readonly id: string;
  readonly scene: MatrixScene;
  readonly theme: MatrixTheme;
  readonly viewport: MatrixViewport;
}

export const MATRIX_THEMES: ReadonlyArray<MatrixTheme> = ["light", "dark"];

export const MATRIX_VIEWPORTS: ReadonlyArray<MatrixViewport> = [
  { name: "desktop", width: 1280, height: 800, isMobile: false, hasTouch: false },
  { name: "mobile", width: 390, height: 844, isMobile: true, hasTouch: true },
];

export const MATRIX_SCENES: ReadonlyArray<MatrixScene> = [
  { id: "demo-home", path: "/?fake=1", fakeOnly: true, description: "the demo host's home" },
  // A phone opens on the thread with the sidebar folded; its old "2 of 2 online" came from the 980px layout a phone
  // used before index.html declared a viewport (every cell now checks that it lays out at its own width).
  { id: "demo-fleet-rows", path: "/?fake=1&demo=fleet-rows", fakeOnly: true, expectText: { desktop: "Full Mac" }, description: "#4794 fleet-rows preset" },
  { id: "demo-phones", path: "/?fake=1&demo=phones", fakeOnly: true, description: "#4794 phones preset" },
  { id: "demo-lan", path: "/?fake=1&demo=lan", fakeOnly: true, description: "#4794 lan preset" },
  { id: "live-home", path: "", fakeOnly: false, description: "a live host at the base url" },
];

/**
 * The cells to run: fake-only scenes against the vite fake host, live scenes against --base-url; "any" (the
 * goat_screen_run cell, which may open either) keeps both kinds of the named scenes.
 */
export function matrixCells(options: { readonly live: boolean | "any"; readonly scenes?: ReadonlyArray<string> }): MatrixCell[] {
  const unknown = (options.scenes ?? []).filter((id) => !MATRIX_SCENES.some((scene) => scene.id === id));
  if (unknown.length > 0) throw new Error("Unknown matrix scene " + JSON.stringify(unknown[0]) + ". Scenes: " + MATRIX_SCENES.map((s) => s.id).join(", ") + ".");
  const scenes = MATRIX_SCENES.filter((scene) => (options.live === "any" || scene.fakeOnly !== options.live) && (options.scenes === undefined || options.scenes.length === 0 || options.scenes.includes(scene.id)));
  const cells: MatrixCell[] = [];
  for (const scene of scenes) {
    for (const theme of MATRIX_THEMES) {
      for (const viewport of MATRIX_VIEWPORTS) cells.push({ id: scene.id + "/" + theme + "/" + viewport.name, scene, theme, viewport });
    }
  }
  return cells;
}

/** The text a cell must show, if any. */
export function expectedText(cell: Pick<MatrixCell, "scene" | "viewport">): string | undefined {
  const expect = cell.scene.expectText;
  return typeof expect === "string" ? expect : expect?.[cell.viewport.name];
}

/** The address of a scene: path "" keeps the base url whole (a token in its query stays). */
export function sceneUrl(baseUrl: string, path: string): string {
  return path === "" ? baseUrl : new URL(path, baseUrl).toString();
}

/** A url fit for a report: no credentials, query values or fragment. */
export function reportUrl(raw: string): string {
  try {
    const url = new URL(raw);
    url.username = "";
    url.password = "";
    url.hash = "";
    const keys = [...url.searchParams.keys()];
    url.search = keys.length > 0 ? "?" + keys.map((key) => encodeURIComponent(key) + "=").join("&") : "";
    return url.toString();
  } catch {
    return "";
  }
}

export interface FailedRequest {
  readonly method: string;
  readonly url: string;
  readonly status?: number;
  readonly error?: string;
}

export interface CellResult {
  readonly id: string;
  readonly scene: string;
  readonly theme: MatrixTheme;
  readonly viewport: string;
  readonly url: string;
  readonly pass: boolean;
  readonly problems: ReadonlyArray<string>;
  readonly consoleErrors: ReadonlyArray<string>;
  readonly failedRequests: ReadonlyArray<FailedRequest>;
  readonly dom: { readonly title: string; readonly elements: number; readonly textChars: number; readonly errorBoundary: boolean };
  readonly paintedLuminance: number | null;
  readonly screenshot: string | null;
  readonly durationMs: number;
}

export interface MatrixVerdict {
  readonly schema: "goat-browser-e2e/1";
  readonly mode: "fake" | "live";
  readonly baseUrl: string;
  readonly finishedAt: string;
  readonly pass: boolean;
  readonly total: number;
  readonly passed: number;
  readonly failed: number;
  /** Cells the runner expected but never got a result for (the spec crashed or timed out). */
  readonly missing: ReadonlyArray<string>;
  readonly cells: ReadonlyArray<CellResult>;
}

export function matrixVerdict(input: {
  readonly mode: "fake" | "live";
  readonly baseUrl: string;
  readonly expected: ReadonlyArray<string>;
  readonly results: ReadonlyArray<CellResult>;
  readonly finishedAt: string;
}): MatrixVerdict {
  const byId = new Map(input.results.map((result) => [result.id, result]));
  const cells = input.expected.flatMap((id) => (byId.has(id) ? [byId.get(id) as CellResult] : []));
  const missing = input.expected.filter((id) => !byId.has(id));
  const passed = cells.filter((cell) => cell.pass).length;
  return {
    schema: "goat-browser-e2e/1",
    mode: input.mode,
    baseUrl: reportUrl(input.baseUrl),
    finishedAt: input.finishedAt,
    pass: missing.length === 0 && cells.length > 0 && passed === cells.length,
    total: input.expected.length,
    passed,
    failed: cells.length - passed + missing.length,
    missing,
    cells,
  };
}

/**
 * The same matrix as one goat_screen_run cell for GOAT's own browser: per matrix cell a fresh tab, tab.emulate, reload,
 * settle, then tab.network({ failedOnly }), tab.analyze() and a screenshot. Emulation is cell-scoped (GOAT clears it
 * when the cell ends); each tab is also reset and closed as it finishes.
 */
export function goatCell(cells: ReadonlyArray<MatrixCell>, baseUrl: string): string {
  const plan = cells.map((cell) => ({
    id: cell.id,
    url: sceneUrl(baseUrl, cell.scene.path),
    theme: cell.theme,
    viewport: { width: cell.viewport.width, height: cell.viewport.height, isMobile: cell.viewport.isMobile, hasTouch: cell.viewport.hasTouch },
    ...(expectedText(cell) !== undefined ? { expectText: expectedText(cell) } : {}),
  }));
  return [
    "// GOAT browser E2E matrix (scripts/goat-browser-e2e.ts --goat-cell). Run with goat_screen_run.",
    "const plan = " + JSON.stringify(plan) + ";",
    "const results = [];",
    "for (const cell of plan) {",
    "  // A fresh tab per cell: its network record and console count belong to this cell only.",
    "  const tab = await screen.openTab({ url: cell.url });",
    "  await tab.emulate({ viewport: cell.viewport, colorScheme: cell.theme, reducedMotion: 'reduce' });",
    "  await tab.reload();",
    "  const settled = await tab.waitFor({ load: 'networkIdle' }, { timeoutMs: 15000 });",
    "  const failed = await tab.network({ failedOnly: true, limit: 20 });",
    "  const site = await tab.analyze();",
    "  const page = await tab.evaluate(\"({ errorBoundary: document.querySelector('[data-root-error-boundary]') !== null, text: document.body.innerText.slice(0, 20000), layoutWidth: window.innerWidth })\");",
    "  const shot = await tab.screenshot();",
    "  const problems = [];",
    "  if (!settled.met) problems.push('did not settle');",
    "  // A phone lays out a page without a width=device-width viewport 980px wide and zooms it out.",
    "  if (page.layoutWidth !== cell.viewport.width) problems.push('laid out ' + page.layoutWidth + 'px wide in a ' + cell.viewport.width + 'px viewport');",
    "  if (page.errorBoundary) problems.push('the root error boundary is showing');",
    "  if (cell.expectText && !page.text.includes(cell.expectText)) problems.push('missing text ' + cell.expectText);",
    "  if (site.consoleErrors > 0) problems.push(site.consoleErrors + ' console error(s)');",
    "  if (failed.entries.length > 0) problems.push(failed.entries.length + ' failed request(s)');",
    "  results.push({ id: cell.id, pass: problems.length === 0, problems, failedRequests: failed.entries.map((e) => ({ method: e.method, url: e.url, status: e.status, error: e.failed })), timing: site.timing, dom: site.dom, emulation: site.emulation, screenshot: shot.imageRef });",
    "  await tab.emulate({ reset: true });",
    "  await tab.close();",
    "}",
    "return { pass: results.every((r) => r.pass), total: results.length, failed: results.filter((r) => !r.pass).length, cells: results };",
    "",
  ].join("\n");
}
