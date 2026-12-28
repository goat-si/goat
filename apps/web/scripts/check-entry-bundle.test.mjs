// Each rule of check-entry-bundle.mjs on a hand-made bundle: no build, Node built-ins only.
import assert from "node:assert/strict";
import { gzipSync } from "node:zlib";
import test from "node:test";
import {
  budgetProblems,
  ENTRY_BUDGET,
  featureChunkReport,
  FIRST_FRAME_BUDGETS,
  findInitialLeaks,
  firstFrameBudgetProblems,
  firstFrameChunkNames,
  importChain,
  initialChunkNames,
  initialComposition,
  lazyEnglishNames,
  lazyKeyLiterals,
  measureChunks,
  measureInitial,
  missingStartRoutes,
  moduleGroup,
  START_MODE_ROUTES,
  workerAssetProblems,
  verifyAsciiBundle,
} from "./check-entry-bundle.mjs";

const chunk = (fileName, extra = {}) => ({ type: "chunk", fileName, code: "", modules: {}, imports: [], dynamicImports: [], facadeModuleId: null, ...extra });
const ROOT = "/repo/";
const BUNDLE = {
  "assets/index.js": chunk("assets/index.js", {
    isEntry: true,
    facadeModuleId: ROOT + "apps/web/index.html",
    imports: ["assets/runtime.js"],
    dynamicImports: ["assets/BotChat.js"],
    code: "console.log('entry');",
    modules: { [ROOT + "apps/web/src/main.tsx"]: { renderedLength: 30 }, [ROOT + "apps/web/src/surfaces.ts"]: { renderedLength: 70 } },
  }),
  "assets/runtime.js": chunk("assets/runtime.js", { code: "var r;", modules: { "\0rolldown/runtime.js": { renderedLength: 6 } } }),
  "assets/BotChat.js": chunk("assets/BotChat.js", {
    facadeModuleId: ROOT + "apps/web/src/app/BotChat.tsx",
    imports: ["assets/shared.js"],
    code: "export const BotChat = 1;",
    modules: {
      [ROOT + "apps/web/src/app/BotChat.tsx"]: { renderedLength: 500 },
      [ROOT + "node_modules/.pnpm/dompurify@3.4.17/node_modules/dompurify/dist/purify.es.mjs"]: { renderedLength: 400 },
    },
  }),
  "assets/shared.js": chunk("assets/shared.js", { code: "export const s = 2;" }),
  "assets/style.css": { type: "asset", fileName: "assets/style.css" },
};
const FORBIDDEN = [/[\\/]src[\\/]app[\\/]BotChat\.tsx$/, /[\\/]node_modules[\\/]dompurify[\\/]/];

test("the entry closure is the entry and its static imports, never a dynamic import", () => {
  assert.deepEqual(initialChunkNames(BUNDLE), ["assets/index.js", "assets/runtime.js"]);
});

test("a forbidden module in a dynamic chunk passes", () => {
  assert.deepEqual(findInitialLeaks(BUNDLE, FORBIDDEN), []);
});

test("a forbidden module in the entry chunk, or in a chunk it imports statically, fails", () => {
  const entry = BUNDLE["assets/index.js"];
  const leaked = { ...BUNDLE, "assets/index.js": { ...entry, modules: { ...entry.modules, [ROOT + "apps/web/src/app/BotChat.tsx"]: { renderedLength: 500 } } } };
  assert.deepEqual(findInitialLeaks(leaked, FORBIDDEN), ["assets/index.js: " + ROOT + "apps/web/src/app/BotChat.tsx"]);
  const viaStatic = { ...BUNDLE, "assets/index.js": { ...entry, imports: ["assets/runtime.js", "assets/BotChat.js"] } };
  assert.equal(findInitialLeaks(viaStatic, FORBIDDEN).length, 2);
});

test("measures raw and gzip bytes of the entry closure only", () => {
  const raw = Buffer.byteLength("console.log('entry');") + Buffer.byteLength("var r;");
  const gzip = gzipSync("console.log('entry');").byteLength + gzipSync("var r;").byteLength;
  assert.deepEqual(measureInitial(BUNDLE), { raw, gzip });
});

test("the first frame adds each awaited route chunk, found by its facade, with its static imports", () => {
  const names = firstFrameChunkNames(BUNDLE, ["apps/web/src/app/BotChat.tsx"]);
  assert.deepEqual(names, ["assets/index.js", "assets/runtime.js", "assets/BotChat.js", "assets/shared.js"]);
  assert.equal(measureChunks(BUNDLE, names).raw, measureInitial(BUNDLE).raw + Buffer.byteLength("export const BotChat = 1;") + Buffer.byteLength("export const s = 2;"));
  assert.equal(firstFrameChunkNames(BUNDLE, ["apps/web/src/app/BotChat.tsx", "apps/web/src/threads/ThreadMode.tsx"]), null);
});

test("a start route that is a chunk or an entry module is found; one in neither is stale", () => {
  assert.deepEqual(missingStartRoutes(BUNDLE, ["apps/web/src/app/BotChat.tsx", "apps/web/src/main.tsx"]), []);
  assert.deepEqual(missingStartRoutes(BUNDLE, ["apps/web/src/threads/ThreadMode.tsx"]), ["apps/web/src/threads/ThreadMode.tsx"]);
});

test("a route module in a shared chunk without a facade is found in that chunk, with its static imports", () => {
  const route = "apps/web/src/components/PersistentThreadTerminals.tsx";
  const shared = { ...BUNDLE, "assets/shared.js": { ...BUNDLE["assets/shared.js"], modules: { [ROOT + route]: { renderedLength: 10 } } } };
  assert.deepEqual(missingStartRoutes(shared, [route]), []);
  assert.deepEqual(firstFrameChunkNames(shared, [route]), ["assets/index.js", "assets/runtime.js", "assets/shared.js"]);
  assert.deepEqual(missingStartRoutes(BUNDLE, [route]), [route]);
});

test("over budget names the measure that is over, raw or gzip", () => {
  assert.deepEqual(budgetProblems("entry JS", { raw: 10, gzip: 5 }, { raw: 10, gzip: 5 }), []);
  assert.deepEqual(budgetProblems("entry JS", { raw: 11, gzip: 5 }, { raw: 10, gzip: 5 }), ["entry JS is 11 B raw, over the 10 B budget"]);
  assert.deepEqual(budgetProblems("entry JS", { raw: 10, gzip: 6 }, { raw: 10, gzip: 5 }), ["entry JS is 6 B gzip, over the 5 B budget"]);
});

test("groups modules by npm package, workspace package or apps/web/src folder", () => {
  assert.equal(moduleGroup(ROOT + "node_modules/.pnpm/@pierre+diffs@1.7.0/node_modules/@pierre/diffs/dist/index.js"), "@pierre/diffs");
  assert.equal(moduleGroup(ROOT + "node_modules/.pnpm/dompurify@3.4.17/node_modules/dompurify/dist/purify.es.mjs"), "dompurify");
  assert.equal(moduleGroup(ROOT + "packages/contracts/src/rpc.ts"), "packages/contracts");
  assert.equal(moduleGroup(ROOT + "apps/web/src/app/BotChat.tsx"), "src/app/");
  assert.equal(moduleGroup("C:\\repo\\apps\\web\\src\\main.tsx"), "src/main.tsx");
  assert.deepEqual(initialComposition(BUNDLE).map((part) => part.group), ["src/surfaces.ts", "src/main.tsx", "rolldown/runtime.js"]);
});

test("names the shortest static import chain to a module", () => {
  const graph = { "index.html": ["main.tsx"], "main.tsx": ["surfaces.ts", "App.tsx"], "App.tsx": ["BotChat.tsx"], "surfaces.ts": ["App.tsx"] };
  assert.deepEqual(importChain(graph, "index.html", (id) => id === "BotChat.tsx"), ["index.html", "main.tsx", "App.tsx", "BotChat.tsx"]);
  assert.equal(importChain(graph, "index.html", (id) => id === "missing.tsx"), null);
});

test("finds the lazy English keys and the prefixes only they have, as literals and template heads", () => {
  const names = lazyEnglishNames(['import ns from "../translations/en/settings.search.json";'], {
    "settings.search": ["settings.search.title", "settings.search.row.name"],
    settings: ["settings.title"],
  });
  assert.deepEqual([...names.keys].sort(), ["settings.search.row.name", "settings.search.title"]);
  assert.equal(names.prefixes.has("settings.search.row."), true);
  assert.equal(names.prefixes.has("settings."), false);
  const code = 't("settings.search.title");t("settings.title");a="settings."+b;c=`settings.search.row.${d}`;e="settings.search.title.png"';
  assert.deepEqual(lazyKeyLiterals(code, names), ["settings.search.title", "settings.search.row."]);
});

test("each start state has its own first-frame ceiling, and a state without one fails (P14-5)", () => {
  const budgets = { bots: { raw: 100, gzip: 50 }, threads: { raw: 200, gzip: 90 } };
  assert.deepEqual(firstFrameBudgetProblems("bots", { raw: 100, gzip: 50 }, budgets), []);
  // Within the threads ceiling but over its own: a smaller state cannot grow under a larger state's ceiling.
  assert.deepEqual(firstFrameBudgetProblems("bots", { raw: 150, gzip: 40 }, budgets), ["first-frame JS (bots) is 150 B raw, over the 100 B budget"]);
  assert.deepEqual(firstFrameBudgetProblems("threads", { raw: 150, gzip: 40 }, budgets), []);
  assert.deepEqual(firstFrameBudgetProblems("bots with a worker panel", { raw: 1, gzip: 1 }, budgets), [
    "first-frame JS (bots with a worker panel) has no budget: add it to FIRST_FRAME_BUDGETS",
  ]);
});

test("every start state the guard measures has a first-frame ceiling", () => {
  assert.deepEqual(Object.keys(FIRST_FRAME_BUDGETS).sort(), Object.keys(START_MODE_ROUTES).sort());
  for (const budget of Object.values(FIRST_FRAME_BUDGETS)) assert.ok(budget.raw > ENTRY_BUDGET.raw && budget.gzip > ENTRY_BUDGET.gzip);
});

test("a feature is its own chunk outside the entry, within its manifest's chunkGzipMax", () => {
  const bundle = {
    ...BUNDLE,
    "assets/feature-a.js": chunk("assets/feature-a.js", { facadeModuleId: ROOT + "apps/web/src/slot-features/a/feature.tsx", code: "export default 1;" }),
  };
  const gzip = gzipSync(Buffer.from("export default 1;")).byteLength;
  const ok = featureChunkReport(bundle, [{ id: "goat.a", entryPath: "apps/web/src/slot-features/a/feature.tsx", chunkGzipMax: gzip }]);
  assert.deepEqual(ok, { rows: [{ id: "goat.a", fileName: "assets/feature-a.js", gzip, budget: gzip }], problems: [] });
  assert.deepEqual(featureChunkReport(bundle, [{ id: "goat.a", entryPath: "apps/web/src/slot-features/a/feature.tsx", chunkGzipMax: gzip - 1 }]).problems, [
    "goat.a chunk is " + gzip + " B gzip, over its manifest's chunkGzipMax " + (gzip - 1) + " B",
  ]);
  assert.deepEqual(featureChunkReport(bundle, [{ id: "goat.b", entryPath: "apps/web/src/slot-features/b/feature.tsx", chunkGzipMax: 10 }]).problems, [
    "goat.b: apps/web/src/slot-features/b/feature.tsx has no chunk of its own",
  ]);
  const inEntry = { ...bundle, "assets/index.js": { ...bundle["assets/index.js"], imports: ["assets/runtime.js", "assets/feature-a.js"] } };
  assert.deepEqual(featureChunkReport(inEntry, [{ id: "goat.a", entryPath: "apps/web/src/slot-features/a/feature.tsx", chunkGzipMax: 100 }]).problems, [
    "goat.a: apps/web/src/slot-features/a/feature.tsx is in the entry closure",
  ]);
});


test("board handoff facade enforces its own chunk budget and entry isolation", () => {
  const entryPath = "apps/web/src/slot-features/bot-inspector/BoardHandoffDetail.tsx";
  const feature = { id: "board-handoff-detail", entryPath, chunkGzipMax: 100 };
  const bundle = { "entry.js": { type: "chunk", isEntry: true, imports: [] }, "detail.js": { type: "chunk", facadeModuleId: entryPath, code: "small" } };
  assert.equal(featureChunkReport(bundle, [feature]).problems.length, 0);
  assert.equal(featureChunkReport(bundle, [{ ...feature, chunkGzipMax: 1 }]).problems.length, 1);
  bundle["entry.js"].imports = ["detail.js"];
  assert.match(featureChunkReport(bundle, [feature]).problems[0], /entry closure/);
});

test("workers use the main grammar catalog and ship no document engine, which the viewer packs hold", () => {
  const files = ["assets/typescript-a1.js", "assets/ghostty-vt-b2.wasm"];
  const engine = "unexpected document engine: it belongs to a viewer pack";
  assert.deepEqual(workerAssetProblems(files), []);
  for (const name of ["docx_edit_bg", "docx_parse_bg", "xlsx_wasm_bg", "xlsx_wasm_lean_bg", "pptx_wasm_bg", "ooxml_opc_bg", "rhwp_bg"]) {
    assert.deepEqual(workerAssetProblems([...files, "assets/" + name + "-c3.wasm"]), [engine], name);
  }
  assert.deepEqual(workerAssetProblems([]), ["expected one shared TypeScript grammar"]);
});

test("a script with a character outside ASCII is named with its place", () => {
  const korean = "const a = 1;\nconst b = \"\ud55c\";";
  const script = (code) => ({ type: "chunk", code });
  assert.deepEqual(verifyAsciiBundle({ "assets/a.js": script("const a = \"\\ud55c\";") }), []);
  assert.deepEqual(verifyAsciiBundle({ "assets/a.js": script(korean), "assets/style.css": { type: "asset", source: "\u2026" } }), [
    "assets/a.js holds U+D55C at 2:12: emitted scripts must be ASCII (output.charset of build and worker in vite.config.ts)",
  ]);
  const worker = { type: "asset", source: new TextEncoder().encode("\u2026") };
  assert.equal(verifyAsciiBundle({ "assets/worker.js": worker }).length, 1);
  assert.deepEqual(verifyAsciiBundle({ "assets/pdf.worker.min-B5Yc7dP4.mjs": worker }), []);
});
