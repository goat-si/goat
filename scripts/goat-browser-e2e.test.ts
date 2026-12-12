// scripts/goat-browser-e2e.ts and its shared matrix (apps/web/e2e/matrix/matrix.ts): cells, verdict, env scrub and the
// goat_screen_run cell it prints, which is run here against a fake screen to prove it calls only real tab methods.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { goatCell, matrixCells, matrixVerdict, reportUrl, sceneUrl, type CellResult } from "../apps/web/e2e/matrix/matrix.ts";
import { parseArgs, runnerEnv } from "./goat-browser-e2e.ts";

test("matrix cells: demo scenes on the fake host, live scenes on a base url, unknown scenes fail loudly", () => {
  const fake = matrixCells({ live: false });
  assert.equal(fake.length, 4 * 2 * 2);
  assert.ok(fake.every((cell) => cell.scene.fakeOnly));
  assert.deepEqual(fake.slice(0, 4).map((cell) => cell.id), ["demo-home/light/desktop", "demo-home/light/mobile", "demo-home/dark/desktop", "demo-home/dark/mobile"]);
  assert.deepEqual(matrixCells({ live: true }).map((cell) => cell.scene.id), ["live-home", "live-home", "live-home", "live-home"]);
  assert.deepEqual([...new Set(matrixCells({ live: "any", scenes: ["live-home", "demo-lan"] }).map((c) => c.scene.id))], ["demo-lan", "live-home"]);
  assert.throws(() => matrixCells({ live: false, scenes: ["nope"] }), /Unknown matrix scene "nope"/);
  assert.equal(sceneUrl("http://127.0.0.1:4310/?token=abc", ""), "http://127.0.0.1:4310/?token=abc", "a live base url is opened whole");
  assert.equal(sceneUrl("http://localhost:5733", "/?fake=1&demo=lan"), "http://localhost:5733/?fake=1&demo=lan");
  assert.equal(reportUrl("http://u:p@127.0.0.1:4310/x?token=abc#f"), "http://127.0.0.1:4310/x?token=");
});

const result = (id: string, pass: boolean): CellResult => ({
  id,
  scene: id.split("/")[0] as string,
  theme: "dark",
  viewport: "mobile",
  url: "http://localhost:5733/",
  pass,
  problems: pass ? [] : ["1 console error(s)"],
  consoleErrors: pass ? [] : ["boom"],
  failedRequests: [],
  dom: { title: "GOAT 2", elements: 10, textChars: 5, errorBoundary: false },
  paintedLuminance: 0.01,
  screenshot: "/tmp/x.png",
  durationMs: 10,
});

test("the verdict fails on a failed or missing cell and never echoes a token", () => {
  const expected = ["a/dark/mobile", "b/dark/mobile", "c/dark/mobile"];
  const verdict = matrixVerdict({ mode: "live", baseUrl: "http://127.0.0.1:4310/?token=s3cr3t", expected, results: [result("a/dark/mobile", true), result("b/dark/mobile", false)], finishedAt: "2026-12-09T00:00:00.000Z" });
  assert.equal(verdict.pass, false);
  assert.deepEqual([verdict.total, verdict.passed, verdict.failed], [3, 1, 2]);
  assert.deepEqual(verdict.missing, ["c/dark/mobile"]);
  assert.ok(!JSON.stringify(verdict).includes("s3cr3t"));
  const ok = matrixVerdict({ mode: "fake", baseUrl: "http://localhost/", expected: ["a/dark/mobile"], results: [result("a/dark/mobile", true)], finishedAt: "x" });
  assert.equal(ok.pass, true);
  assert.equal(matrixVerdict({ mode: "fake", baseUrl: "http://localhost/", expected: [], results: [], finishedAt: "x" }).pass, false, "nothing run is not a pass");
});

test("runner arguments and the child env (no host identity of the app it runs inside)", () => {
  const options = parseArgs(["--base-url", "http://127.0.0.1:4310/", "--scene", "live-home"], "/home/u");
  assert.deepEqual(options, { baseUrl: "http://127.0.0.1:4310/", scenes: ["live-home"], out: "/home/u/.cache/goat2/scratch/goat-browser-e2e/latest", goatCell: false, list: false });
  assert.throws(() => parseArgs(["--base-url", "file:///etc/passwd"]), /http\(s\)/);
  assert.throws(() => parseArgs(["--bogus"]), /unknown argument/);
  const env = runnerEnv({ PATH: "/bin", GOAT2_HOST_TOKEN: "t", GOAT2_DATA_DIR: "/d", GOAT_X: "1", ELECTRON_RUN_AS_NODE: "1", GOAT2_WEB_PORT: "5791" }, { GOAT2_E2E_SCENES: "" });
  assert.deepEqual(env, { PATH: "/bin", GOAT2_WEB_PORT: "5791", GOAT2_E2E_SCENES: "" });
});

test("the printed goat_screen_run cell runs the matrix with real tab methods and cleans up every tab", async () => {
  const cells = matrixCells({ live: false, scenes: ["demo-fleet-rows"] });
  const code = goatCell(cells, "http://localhost:5733/");
  const calls: string[] = [];
  let layoutWidth = 0;
  const allowed = new Set(["emulate", "reload", "waitFor", "network", "analyze", "evaluate", "screenshot", "close"]);
  const tab = new Proxy({}, {
    get: (_target, name: string) => {
      if (name === "then") return undefined; // awaiting the tab is not a call
      assert.ok(allowed.has(name), "tab." + name + " is not a method the cell may use");
      return async (arg: unknown) => {
        calls.push(name + (name === "emulate" ? JSON.stringify(arg) : ""));
        const viewport = name === "emulate" ? (arg as { viewport?: { width: number } }).viewport : undefined;
        if (viewport) layoutWidth = viewport.width;
        if (name === "waitFor") return { met: true };
        if (name === "network") return { entries: [] };
        if (name === "analyze") return { consoleErrors: 0, timing: {}, dom: {}, emulation: {} };
        if (name === "evaluate") return { errorBoundary: false, text: "Full Mac 2 of 2 online", layoutWidth };
        if (name === "screenshot") return { imageRef: "img-1" };
        return { ok: true };
      };
    },
  });
  const opened: string[] = [];
  const screen = { openTab: async ({ url }: { url: string }) => (opened.push(url), tab) };
  const AsyncFunction = Object.getPrototypeOf(async () => undefined).constructor as new (...args: string[]) => (screen: unknown) => Promise<{ pass: boolean; total: number }>;
  const outcome = await new AsyncFunction("screen", code)(screen);
  assert.deepEqual([outcome.pass, outcome.total], [true, 4]);
  assert.equal(opened.length, 4);
  assert.ok(opened.every((url) => url === "http://localhost:5733/?fake=1&demo=fleet-rows"));
  assert.equal(calls.filter((c) => c === "close").length, 4, "every tab is closed");
  assert.equal(calls.filter((c) => c === 'emulate{"reset":true}').length, 4, "every tab is reset");
  assert.ok(calls.includes('emulate{"viewport":{"width":390,"height":844,"isMobile":true,"hasTouch":true},"colorScheme":"dark","reducedMotion":"reduce"}'));
});
test("the goat_screen_run cell fails a phone cell that lays the page out wider than the phone", async () => {
  const code = goatCell(matrixCells({ live: false, scenes: ["demo-home"] }), "http://localhost:5733/");
  let viewport = { width: 0, isMobile: false };
  const tab = new Proxy({}, {
    get: (_target, name: string) => {
      if (name === "then") return undefined;
      return async (arg: unknown) => {
        const emulated = name === "emulate" ? (arg as { viewport?: { width: number; isMobile: boolean } }).viewport : undefined;
        if (emulated) viewport = emulated;
        if (name === "waitFor") return { met: true };
        if (name === "network") return { entries: [] };
        if (name === "analyze") return { consoleErrors: 0, timing: {}, dom: {}, emulation: {} };
        // A page without a width=device-width viewport: a phone lays it out 980px wide, a desktop at its width.
        if (name === "evaluate") return { errorBoundary: false, text: "home", layoutWidth: viewport.isMobile ? 980 : viewport.width };
        if (name === "screenshot") return { imageRef: "img-1" };
        return { ok: true };
      };
    },
  });
  const screen = { openTab: async () => tab };
  const AsyncFunction = Object.getPrototypeOf(async () => undefined).constructor as new (...args: string[]) => (screen: unknown) => Promise<{ cells: Array<{ id: string; pass: boolean; problems: string[] }> }>;
  const outcome = await new AsyncFunction("screen", code)(screen);
  const failed = outcome.cells.filter((cell) => !cell.pass);
  assert.ok(failed.length > 0 && failed.every((cell) => cell.id.endsWith("/mobile")), "only the phone cells fail");
  assert.ok(failed.every((cell) => cell.problems.includes("laid out 980px wide in a 390px viewport")));
});
