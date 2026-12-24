#!/usr/bin/env node
// Web entry bundle guard (P14-4a, tightened by P14-4b). Builds apps/web with its own vite.config.ts plus a reporter plugin
// and checks what the page fetches and parses before its first frame:
//   - the entry closure (the entry chunk and every chunk it imports statically) holds no module ENTRY_FORBIDDEN_MODULES
//     (apps/web/entryIsolation.ts) names; a leak prints the static import chain that brought it in;
//   - the entry closure stays within ENTRY_BUDGET;
//   - the first-frame JS of each start state (the entry closure plus the route chunks main.tsx awaits before its first
//     render for that state, with their static imports) stays within that state's FIRST_FRAME_BUDGETS ceiling (P14-5:
//     one ceiling per state, so a smaller state cannot grow under a larger state's ceiling);
//   - the entry closure names no key of a lazy English catalog group (apps/web/src/i18n/groups) as a string literal or
//     template head (P14-4b): the entry runs before any group registers, so such a key, also one a workspace package
//     defines, would show untranslated;
//   - each feature (apps/web/src/slot-features/<name>/, P15-10) is its own chunk outside the entry closure, within its manifest's
//     budget.chunkGzipMax (the chunk whose facade is the manifest's load() target);
//   - every emitted script, workers too, is pure ASCII (verifyAsciiBundle).
// The pure helpers take a plain bundle description, so check-entry-bundle.test.mjs proves each rule without a build.
//
//   node apps/web/scripts/check-entry-bundle.mjs                 build, check, print sizes and the largest parts
//   node apps/web/scripts/check-entry-bundle.mjs --report <file> also write the report (chunks, modules, graph) as JSON
//   node apps/web/scripts/check-entry-bundle.mjs --why <regex>   print the static import chain to the first matching module
//
// Fast CI runs this script (.github/workflows/ci.yml "Fast TypeScript checks", step "Check the web entry bundle").
import { gzipSync } from "node:zlib";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const webRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(webRoot, "../..");

export const LAZY_FACADE_BUDGETS = Object.freeze([
  { id: "board-handoff-detail", entryPath: "apps/web/src/slot-features/bot-inspector/BoardHandoffDetail.tsx", chunkGzipMax: 26_000 },
  // Live voice stays lazy behind two steps (session on the first press of Live, panel when the call starts):
  // ceilings are the heads of devlog 2026-12-17-live-web plus about 15%.
  { id: "live-voice-panel", entryPath: "apps/web/src/voice/LiveVoiceOrbHost.tsx", chunkGzipMax: 24_000 },
  { id: "live-voice-session", entryPath: "apps/web/src/voice/liveVoiceSession.ts", chunkGzipMax: 21_000 },
]);

/** Entry closure on origin/goat2 before P14-4a (vite build, final written code). */
export const ENTRY_BASELINE = Object.freeze({ commit: "9091d282f2", raw: 10_286_065, gzip: 3_134_112 });

/**
 * Ceilings from P14-5's AFTER measurement on its PR head (devlog 2026-12-13-p14-5-web-entry-bundle-diet: entry 4,832,843 /
 * 1,414,589 B) plus about 1% (P14-4b's were 8,118,000 / 2,460,000 B). Each start state has its own first-frame ceiling,
 * its head plus about 1% and never above P14-4b's single one (9,636,000 / 2,960,000 B, which "threads with a terminal
 * drawer" keeps). Lower them as later slices cut more; raise them only with a reason in the devlog.
 */
export const ENTRY_BUDGET = Object.freeze({ raw: 4_877_000, gzip: 1_428_000 });
export const FIRST_FRAME_BUDGETS = Object.freeze({
  // Raised by 3,000 B on 2026-12-24 (devlog 2026-12-24-pane-chrome-and-split-dividers, "Bundle ceiling").
  bots: Object.freeze({ raw: 8_450_000, gzip: 2_593_000 }),
  "bots with a split thread": Object.freeze({ raw: 9_455_000, gzip: 2_919_000 }),
  // Raised by 2,000 B on 2026-12-23 (devlog 2026-12-23-desktop-renderer-leak-idle-cpu-watchdog, "Bundle ceiling")
  // and by 2,000 B on 2026-12-24 (devlog 2026-12-24-pane-chrome-and-split-dividers, "Bundle ceiling").
  "bots with a worker panel": Object.freeze({ raw: 8_476_000, gzip: 2_603_000 }),
  threads: Object.freeze({ raw: 9_500_000, gzip: 2_934_000 }),
  "threads with a terminal drawer": Object.freeze({ raw: 9_636_000, gzip: 2_960_000 }),
});

/** Where the entry diet series (P14-4, P14-5) is heading; printed, not enforced. P14-5's goal, reached on its head. */
export const SERIES_TARGET = Object.freeze({ raw: 5_000_000, gzip: 1_500_000 });

/** The route chunks main.tsx awaits before the first render, by start state (app/workspaceRoutes.tsx). */
export const START_MODE_ROUTES = Object.freeze({
  bots: ["apps/web/src/app/BotChat.tsx"],
  "bots with a split thread": ["apps/web/src/app/BotChat.tsx", "apps/web/src/bot-home/SplitThreadPane.tsx"],
  "bots with a worker panel": ["apps/web/src/app/BotChat.tsx", "apps/web/src/bot-home/WorkerPanel.tsx"],
  threads: ["apps/web/src/threads/ThreadMode.tsx"],
  // P14-4b: a terminal drawer the persisted state has open loads with the route (terminal/deferredThreadTerminals.tsx).
  "threads with a terminal drawer": ["apps/web/src/threads/ThreadMode.tsx", "apps/web/src/components/PersistentThreadTerminals.tsx"],
});

/**
 * @typedef {{ type: string, fileName: string, isEntry?: boolean, facadeModuleId?: string | null, imports?: readonly string[],
 *   dynamicImports?: readonly string[], code?: string, modules?: Readonly<Record<string, { renderedLength?: number }>> }} ChunkLike
 */

/** Chunk file names reachable from `roots` through static imports, roots first. */
export function staticClosure(bundle, roots) {
  const out = [];
  const seen = new Set();
  const visit = (fileName) => {
    if (seen.has(fileName)) return;
    const chunk = bundle[fileName];
    if (!chunk || chunk.type !== "chunk") return;
    seen.add(fileName);
    out.push(fileName);
    for (const next of chunk.imports ?? []) visit(next);
  };
  for (const root of roots) visit(root);
  return out;
}

/** The entry chunks and every chunk they import statically. */
export function initialChunkNames(bundle) {
  return staticClosure(bundle, Object.keys(bundle).filter((fileName) => bundle[fileName].type === "chunk" && bundle[fileName].isEntry));
}

/**
 * The chunk a start route's import() loads: the chunk whose facade is the route, else the chunk that holds the route's
 * module (a module another chunk also imports statically lands in a shared chunk without a facade), else null.
 */
export function routeChunkName(bundle, route) {
  const chunks = Object.keys(bundle).filter((fileName) => bundle[fileName].type === "chunk");
  return (
    chunks.find((fileName) => normalize(bundle[fileName].facadeModuleId ?? "").endsWith(route)) ??
    chunks.find((fileName) => Object.keys(bundle[fileName].modules ?? {}).some((id) => normalize(id).endsWith(route))) ??
    null
  );
}

/** The entry closure plus the closures of the chunks `routes` load (null when one is missing). */
export function firstFrameChunkNames(bundle, routes) {
  const routeChunks = [];
  for (const route of routes) {
    const routeChunk = routeChunkName(bundle, route);
    if (!routeChunk) return null;
    routeChunks.push(routeChunk);
  }
  return staticClosure(bundle, [...initialChunkNames(bundle), ...routeChunks]);
}

/**
 * Start routes no chunk holds: gone from the build, so START_MODE_ROUTES no longer names what main.tsx awaits. (A route
 * inside the entry is the forbidden-module check's.)
 */
export function missingStartRoutes(bundle, routes) {
  return routes.filter((route) => routeChunkName(bundle, route) === null);
}

function normalize(id) {
  return id.replaceAll("\\", "/");
}

/** "chunk: module id" for every entry-closure module a forbidden pattern matches. */
export function findInitialLeaks(bundle, forbidden) {
  const leaks = [];
  for (const fileName of initialChunkNames(bundle)) {
    for (const id of Object.keys(bundle[fileName].modules ?? {})) {
      if (forbidden.some((pattern) => pattern.test(id))) leaks.push(fileName + ": " + id);
    }
  }
  return leaks;
}

/** Raw and gzip bytes of the named chunks' code (gzip at zlib's default level). */
export function measureChunks(bundle, fileNames) {
  let raw = 0;
  let gzip = 0;
  for (const fileName of fileNames) {
    const code = Buffer.from(bundle[fileName].code ?? "", "utf8");
    raw += code.byteLength;
    gzip += gzipSync(code).byteLength;
  }
  return { raw, gzip };
}

/** Raw and gzip bytes of the entry closure. */
export function measureInitial(bundle) {
  return measureChunks(bundle, initialChunkNames(bundle));
}

/**
 * The English keys the lazy catalog groups register and the dotted prefixes only those keys have. `groupSources` are the
 * group modules' texts (each imports its ../translations/en/<domain>.json files); `domains` maps every English domain to
 * its keys.
 */
export function lazyEnglishNames(groupSources, domains) {
  const lazyDomains = new Set(groupSources.flatMap((text) => [...text.matchAll(/translations\/en\/([^"']+)\.json/g)].map((m) => m[1])));
  const keys = new Set();
  const prefixes = new Set();
  const corePrefixes = new Set();
  for (const [domain, domainKeys] of Object.entries(domains)) {
    const lazy = lazyDomains.has(domain);
    for (const key of domainKeys) {
      if (lazy) keys.add(key);
      const parts = key.split(".");
      for (let end = 1; end < parts.length; end++) (lazy ? prefixes : corePrefixes).add(parts.slice(0, end).join(".") + ".");
    }
  }
  for (const prefix of corePrefixes) prefixes.delete(prefix);
  return { keys, prefixes };
}

/**
 * The lazy keys and lazy-only prefixes `code` names as a string literal or a template head, each once. It cannot see a
 * key built on a prefix core keys share (`settings.${x}`) or glued from parts without a dotted literal, and a lazy-only
 * prefix used as a plain string counts as a key: `src/i18n/catalogGroups.test.ts` checks the source graph for those.
 */
export function lazyKeyLiterals(code, names) {
  const found = new Set();
  for (const match of code.matchAll(/["'\x60]([A-Za-z][A-Za-z0-9]*(?:\.[A-Za-z0-9_-]+)*\.?)(?=["'\x60]|\$\{)/g)) {
    if (names.keys.has(match[1]) || names.prefixes.has(match[1])) found.add(match[1]);
  }
  return [...found];
}

function readLazyEnglishNames() {
  const groups = path.join(webRoot, "src/i18n/groups");
  const english = path.join(webRoot, "src/i18n/translations/en");
  const groupSources = readdirSync(groups).filter((name) => /\.ts$/.test(name) && !name.includes(".test.")).map((name) => readFileSync(path.join(groups, name), "utf8"));
  const domains = Object.fromEntries(
    readdirSync(english).filter((name) => name.endsWith(".json")).map((name) => [name.slice(0, -5), Object.keys(JSON.parse(readFileSync(path.join(english, name), "utf8")))]),
  );
  return lazyEnglishNames(groupSources, domains);
}

/** A start state's first-frame budget problems; a state without its own ceiling is one too (P14-5). */
export function firstFrameBudgetProblems(mode, size, budgets) {
  const budget = budgets[mode];
  if (!budget) return ["first-frame JS (" + mode + ") has no budget: add it to FIRST_FRAME_BUDGETS"];
  return budgetProblems("first-frame JS (" + mode + ")", size, budget);
}

/** Budget problems as sentences; empty when within budget. */
export function budgetProblems(what, size, budget) {
  const problems = [];
  if (size.raw > budget.raw) problems.push(what + " is " + size.raw + " B raw, over the " + budget.raw + " B budget");
  if (size.gzip > budget.gzip) problems.push(what + " is " + size.gzip + " B gzip, over the " + budget.gzip + " B budget");
  return problems;
}

/**
 * Each feature's own chunk (facade = its load() target) and its gzip size against budget.chunkGzipMax; a feature whose
 * entry is in the entry closure or has no chunk of its own is a problem.
 * @param {Record<string, ChunkLike>} bundle
 * @param {readonly { id: string, entryPath: string, chunkGzipMax: number }[]} features
 */
export function featureChunkReport(bundle, features) {
  const initial = new Set(initialChunkNames(bundle));
  const rows = [];
  const problems = [];
  for (const feature of features) {
    const fileName = Object.keys(bundle).find((name) => bundle[name].type === "chunk" && normalize(bundle[name].facadeModuleId ?? "").endsWith(feature.entryPath));
    if (!fileName || initial.has(fileName)) {
      problems.push(feature.id + ": " + feature.entryPath + (fileName ? " is in the entry closure" : " has no chunk of its own"));
      continue;
    }
    const gzip = measureChunks(bundle, [fileName]).gzip;
    rows.push({ id: feature.id, fileName, gzip, budget: feature.chunkGzipMax });
    if (gzip > feature.chunkGzipMax) problems.push(feature.id + " chunk is " + gzip + " B gzip, over its manifest's chunkGzipMax " + feature.chunkGzipMax + " B");
  }
  return { rows, problems };
}

/** Group key for a module id: the npm package, the workspace package, or the apps/web/src folder. */
export function moduleGroup(id) {
  const clean = normalize(id.replace(/^\0/, "").split("?")[0]);
  const nm = clean.lastIndexOf("node_modules/");
  if (nm !== -1) {
    const parts = clean.slice(nm + "node_modules/".length).split("/");
    return parts[0].startsWith("@") ? parts[0] + "/" + parts[1] : parts[0];
  }
  const pkg = /(?:^|\/)packages\/([^/]+)\//.exec(clean);
  if (pkg) return "packages/" + pkg[1];
  const web = /(?:^|\/)apps\/web\/src\/(.+)$/.exec(clean);
  if (web) return "src/" + (web[1].includes("/") ? web[1].slice(0, web[1].indexOf("/")) + "/" : web[1]);
  return clean;
}

/** Rendered (pre-minify) bytes of the entry closure's modules by group, largest first. */
export function initialComposition(bundle) {
  const groups = new Map();
  for (const fileName of initialChunkNames(bundle)) {
    for (const [id, info] of Object.entries(bundle[fileName].modules ?? {})) {
      const group = moduleGroup(id);
      groups.set(group, (groups.get(group) ?? 0) + (info?.renderedLength ?? 0));
    }
  }
  return [...groups].map(([group, size]) => ({ group, size })).sort((a, b) => b.size - a.size);
}

/** Shortest static import chain from `from` to the first module `isTarget` accepts, or null. */
export function importChain(graph, from, isTarget) {
  const parent = new Map([[from, null]]);
  const queue = [from];
  for (let at = 0; at < queue.length; at++) {
    const id = queue[at];
    if (isTarget(id)) {
      const chain = [];
      for (let step = id; step !== null; step = parent.get(step)) chain.unshift(step);
      return chain;
    }
    for (const next of graph[id] ?? []) {
      if (!parent.has(next)) {
        parent.set(next, id);
        queue.push(next);
      }
    }
  }
  return null;
}

function relative(id) {
  const clean = id.replace(/^\0/, "");
  return clean.startsWith(repoRoot + path.sep) ? normalize(clean.slice(repoRoot.length + 1)) : normalize(clean);
}

// The worker graph is emitted as assets, outside the entry chunk traversal. Both
// graphs used to ship a complete grammar catalog. Check one representative grammar.
export function workerAssetProblems(files) {
  const problems = [];
  const count = (pattern) => files.filter((name) => pattern.test(name)).length;
  if (count(/\/typescript-[\w-]+\.js$/) !== 1) problems.push("expected one shared TypeScript grammar");
  if (count(/\/xlsx_wasm_bg-[\w-]+\.wasm$/) !== 1) problems.push("expected the full spreadsheet engine");
  if (count(/\/xlsx_wasm_lean_bg-[\w-]+\.wasm$/)) problems.push("unexpected lean spreadsheet engine");
  return problems;
}

/**
 * The first character outside ASCII of each emitted script. One such character makes V8 keep the whole script as two-byte
 * text, twice the memory. The build asks for ASCII output, and a plugin that writes code later can undo it.
 */
/** Copied from their package as they are (pdfWorker?url), so the build's charset does not reach them. */
const VERBATIM_SCRIPTS = /(?:^|\/)pdf\.worker\.min-[^/]+\.mjs$/;

export function verifyAsciiBundle(output) {
  const problems = [];
  for (const [fileName, item] of Object.entries(output)) {
    if (!/\.m?js$/.test(fileName) || VERBATIM_SCRIPTS.test(fileName)) continue;
    const source = item.type === "chunk" ? item.code : item.source;
    const code = typeof source === "string" ? source : new TextDecoder().decode(source);
    const at = code.search(/[^\x00-\x7f]/);
    if (at === -1) continue;
    const point = (code.codePointAt(at) ?? 0).toString(16).toUpperCase().padStart(4, "0");
    const line = code.slice(0, at).split("\n").length;
    const column = at - code.lastIndexOf("\n", at - 1);
    problems.push(fileName + " holds U+" + point + " at " + line + ":" + column + ": emitted scripts must be ASCII (output.charset of build and worker in vite.config.ts)");
  }
  return problems;
}

async function buildAndCheck(argv) {
  const option = (name) => (argv.includes(name) ? argv[argv.indexOf(name) + 1] : null);
  const reportAt = option("--report");
  const why = option("--why");
  const { ENTRY_FORBIDDEN_MODULES } = await import(pathToFileURL(path.join(webRoot, "entryIsolation.ts")).href);
  const { build } = await import("vite");
  /** @type {Record<string, ChunkLike> | null} */
  let bundle = null;
  /** Static imports of every module in the build, by absolute id. */
  const graph = {};
  const entries = [];
  let written = false;
  let files = [];
  let notAscii = [];
  const reporter = {
    name: "goat2-entry-bundle-report",
    apply: "build",
    // Before vite-plugin-entry-isolation.ts, so a build it refuses still reports what leaked.
    enforce: "pre",
    generateBundle(_options, output) {
      bundle = {};
      // Every module, also the re-export facades tree-shaking left out of every chunk, so chains stay whole.
      for (const id of this.getModuleIds()) graph[id] = [...(this.getModuleInfo(id)?.importedIds ?? [])];
      for (const [fileName, chunk] of Object.entries(output)) {
        if (chunk.type !== "chunk") continue;
        const modules = {};
        for (const [id, info] of Object.entries(chunk.modules)) modules[id] = { renderedLength: info.renderedLength };
        if (chunk.isEntry && chunk.facadeModuleId) entries.push(chunk.facadeModuleId);
        bundle[fileName] = { type: "chunk", fileName, isEntry: chunk.isEntry, facadeModuleId: chunk.facadeModuleId, imports: [...chunk.imports], dynamicImports: [...chunk.dynamicImports], code: chunk.code, modules };
      }
    },
    // Later generateBundle hooks (Vite's preload helper) still rewrite code: measure what is written.
    writeBundle(_options, output) {
      written = true;
      files = Object.keys(output);
      notAscii = verifyAsciiBundle(output);
      for (const [fileName, chunk] of Object.entries(output)) {
        if (chunk.type === "chunk" && bundle?.[fileName]) bundle[fileName].code = chunk.code;
      }
    },
  };
  let buildError = null;
  try {
    await build({ root: webRoot, configFile: path.join(webRoot, "vite.config.ts"), logLevel: "warn", plugins: [reporter] });
  } catch (error) {
    buildError = error;
  }
  if (!bundle) throw buildError ?? new Error("vite build produced no bundle");
  const fmt = (n) => n.toLocaleString("en-US");
  const line = (size) => fmt(size.raw) + " B raw, " + fmt(size.gzip) + " B gzip";
  const initial = initialChunkNames(bundle);
  const size = measureInitial(bundle);
  const leaks = findInitialLeaks(bundle, ENTRY_FORBIDDEN_MODULES);
  const problems = [...leaks.map((leak) => "forbidden module in the entry closure: " + relative(leak.slice(leak.indexOf(": ") + 2)))];
  console.log("entry closure: " + initial.join(", "));
  console.log("entry JS: " + line(size) + (written ? "" : " (pre-final code: the build stopped before writing)"));
  console.log("  baseline " + ENTRY_BASELINE.commit + ": " + line(ENTRY_BASELINE) + "; series target " + line(SERIES_TARGET));
  if (written) problems.push(...workerAssetProblems(files), ...notAscii);
  problems.push(...budgetProblems("entry JS", size, ENTRY_BUDGET));
  const lazyInEntry = lazyKeyLiterals(initial.map((fileName) => bundle[fileName].code ?? "").join("\n"), readLazyEnglishNames());
  console.log("lazy English keys the entry names: " + lazyInEntry.length);
  for (const literal of lazyInEntry.slice(0, 20)) {
    problems.push("the entry names lazy English " + literal + ": move its domain into the core catalog (src/i18n/coreCatalog.ts) or its code out of the entry");
  }
  if (lazyInEntry.length > 20) problems.push("... and " + (lazyInEntry.length - 20) + " more lazy English keys in the entry");
  const firstFrame = {};
  for (const [mode, routes] of Object.entries(START_MODE_ROUTES)) {
    const names = firstFrameChunkNames(bundle, routes);
    for (const route of missingStartRoutes(bundle, routes)) problems.push("no chunk or entry module for " + route + " (" + mode + "): update START_MODE_ROUTES");
    const frame = names ? measureChunks(bundle, names) : size;
    firstFrame[mode] = { chunks: names ?? initial, ...frame };
    console.log("first-frame JS, " + mode + ": " + line(frame) + (names ? " (entry + " + (names.length - initial.length) + " route chunks)" : " (routes in the entry)"));
    problems.push(...firstFrameBudgetProblems(mode, frame, FIRST_FRAME_BUDGETS));
  }
  console.log("largest parts of the entry (rendered bytes):");
  const composition = initialComposition(bundle);
  for (const { group, size: bytes } of composition.slice(0, 20)) console.log("  " + fmt(bytes).padStart(11) + "  " + relative(group));
  const { collectFeatures } = await import(pathToFileURL(path.join(repoRoot, "scripts/lib/feature-index-codegen.ts")).href);
  const collected = collectFeatures(repoRoot);
  problems.push(...collected.problems.map((problem) => "feature manifest: " + problem));
  const featureChunks = featureChunkReport(
    bundle,
    collected.features.map((f) => ({ id: f.id, entryPath: f.entryPath, chunkGzipMax: Number(f.data.budget?.chunkGzipMax ?? 0) })),
  );
  console.log("feature chunks (gzip, manifest budget):");
  for (const row of featureChunks.rows) console.log("  " + fmt(row.gzip).padStart(9) + " / " + fmt(row.budget).padStart(9) + "  " + row.id + " (" + row.fileName + ")");
  problems.push(...featureChunks.problems);
  const lazyFacades = featureChunkReport(bundle, LAZY_FACADE_BUDGETS);
  console.log("lazy facade chunks (gzip, budget):");
  for (const row of lazyFacades.rows) console.log("  " + fmt(row.gzip).padStart(9) + " / " + fmt(row.budget).padStart(9) + "  " + row.id + " (" + row.fileName + ")");
  problems.push(...lazyFacades.problems);
  const chainTo = (test) => {
    for (const entry of entries) {
      const chain = importChain(graph, entry, test);
      if (chain) return chain.map(relative).join("\n      -> ");
    }
    return "(no static chain from an entry)";
  };
  if (why) {
    const pattern = new RegExp(why);
    console.log("\nstatic import chain to /" + why + "/:\n      " + chainTo((id) => pattern.test(relative(id))));
  }
  for (const leak of leaks) {
    const id = leak.slice(leak.indexOf(": ") + 2);
    console.error("\n" + relative(id) + " reaches the entry through:\n      " + chainTo((candidate) => candidate === id));
  }
  if (reportAt) {
    const chunks = Object.values(bundle).map((chunk) => ({
      fileName: chunk.fileName, isEntry: chunk.isEntry, facade: chunk.facadeModuleId ? relative(chunk.facadeModuleId) : null,
      raw: Buffer.byteLength(chunk.code ?? ""), imports: chunk.imports, dynamicImports: chunk.dynamicImports,
      modules: Object.fromEntries(Object.entries(chunk.modules ?? {}).map(([id, info]) => [relative(id), info])),
    }));
    const relGraph = Object.fromEntries(Object.entries(graph).map(([id, next]) => [relative(id), next.map(relative)]));
    writeFileSync(reportAt, JSON.stringify({ written, initial, size, firstFrame, featureChunks: featureChunks.rows, leaks: leaks.map(relative), composition, entries: entries.map(relative), graph: relGraph, chunks }, null, 1));
  }
  if (problems.length > 0) {
    console.error("\nentry bundle check failed:\n" + problems.map((problem) => "  - " + problem).join("\n"));
    process.exitCode = 1;
  } else if (buildError) {
    throw buildError;
  } else {
    console.log("\nentry bundle check passed");
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  buildAndCheck(process.argv.slice(2)).catch((error) => {
    console.error(error);
    process.exitCode = 1;
  });
}

