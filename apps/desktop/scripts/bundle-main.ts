// Bundles the Electron main process and its preloads into apps/desktop/dist with rolldown (the one vite 8.4.0 pins).
//
// dist/main.js is the boot chunk: main.ts and every module it imports statically. Modules main.ts reaches only
// through import() land in their own chunks next to it (dist/<name>-<hash>.js), so every chunk's import.meta.url
// directory is dist itself, as main.js's is. electron, node: builtins and @goat2/secret-redaction stay external:
// the last resolves at run time from dist/node_modules (scripts/emit-secret-redaction.ts, preview/secretRedactionDist.test.ts).
// The four preloads build as single CommonJS files at the paths main.ts and permissions/showPermissionGuide.ts load.
//
// node scripts/bundle-main.ts [--report]   writes dist (and prints the boot chunk's size with --report).
import { readFileSync } from "node:fs";
import { readdir, rm, writeFile } from "node:fs/promises";
import { BOOT_CHUNKS_FILE } from "../src/runtime/compileCache.ts";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { build, type OutputChunk, type RolldownOutput } from "rolldown";

export const DESKTOP_ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const SRC = join(DESKTOP_ROOT, "src");
const DIST = join(DESKTOP_ROOT, "dist");

const EXTERNAL = [/^electron$/u, /^node:/u, /^@goat2\/secret-redaction(?:\/|$)/u];
const PRELOADS = [
  { input: "preload.cts", file: "preload.cjs" },
  { input: "mac-permission-preload.cts", file: "mac-permission-preload.cjs" },
  { input: "preview/guestPreload.cts", file: "preview/guestPreload.cjs" },
  { input: "preview/popupPreload.cts", file: "preview/popupPreload.cjs" },
  { input: "appPages/appPagePreload.cts", file: "appPages/appPagePreload.cjs" },
] as const;

const shared = {
  platform: "node" as const,
  external: EXTERNAL,
  // Electron 45 runs Node 24; nothing needs lowering.
  transform: { target: "node24" },
  logLevel: "warn" as const,
};
const sharedOutput = {
  // Pure ASCII keeps every chunk in V8's 1-byte SeqOneByteString representation instead of promoting the whole chunk
  // source to 2-byte UTF-16 on the first non-ASCII glyph. Minify with keepNames so desktop.log stack traces still name
  // every function while keeping boot and lazy chunks compact.
  minify: { compress: true, mangle: { keepNames: true } },
  charset: "ascii" as const,
  keepNames: true,
  comments: { legal: true, annotation: true, jsdoc: false },
};

const PAGE_SCRIPT_READ = /readFileSync\(new URL\("([^"]+\/page-scripts\/(?:parts\/)?\w+\.js)", import\.meta\.url\), "utf8"\)/gu;

/** Puts the text of a page script (packages/browser-core/src/page-scripts) in place of its read: dist ships no copy of them. */
const inlinePageScripts = {
  name: "inline-page-scripts",
  transform(code: string, id: string) {
    if (!code.includes("/page-scripts/")) return null;
    const inlined = code.replace(PAGE_SCRIPT_READ, (_read, path: string) => JSON.stringify(readFileSync(join(dirname(id), path), "utf8")));
    if (/new URL\([^)]*\/page-scripts\//u.test(inlined)) throw new Error(id + " reads a page script in a form the build cannot inline");
    return { code: inlined, map: null };
  },
};

/** The main-process build: entry dist/main.js plus one chunk per lazily imported subsystem. */
export async function bundleMain(write: boolean): Promise<RolldownOutput> {
  const output = await build({
    ...shared,
    input: { main: join(SRC, "main.ts") },
    plugins: [inlinePageScripts],
    write,
    output: {
      ...sharedOutput,
      dir: DIST,
      format: "esm",
      entryFileNames: "[name].js",
      chunkFileNames: "[name]-[hash].js",
    },
  });
  if (write) {
    // Record every static boot chunk loaded before main.ts calls enableCompileCache() so warm/prepare skips them.
    const bootFiles = [...bootChunk(output).files].sort();
    await writeFile(join(DIST, BOOT_CHUNKS_FILE), JSON.stringify(bootFiles, null, 2) + "\n", "utf8");
  }
  return output;
}

/** The four sandboxed preloads, each one CommonJS file; returns [dist-relative file, code]. */
export async function bundlePreloads(write: boolean): Promise<Array<readonly [string, string]>> {
  const built: Array<readonly [string, string]> = [];
  for (const preload of PRELOADS) {
    const output = await build({
      ...shared,
      input: join(SRC, preload.input),
      write,
      // strict: the tsc build emitted "use strict" for the .cts preloads; keep their semantics.
      output: { ...sharedOutput, file: join(DIST, preload.file), format: "cjs", codeSplitting: false, strict: true },
    });
    const chunks = output.output.filter((item) => item.type === "chunk");
    if (chunks.length !== 1 || chunks[0] === undefined) throw new Error(preload.input + " did not bundle to one file");
    built.push([preload.file, chunks[0].code]);
  }
  return built;
}

export interface BootChunk {
  /** The entry and every chunk it imports statically: all of it loads before main.ts's first line runs. */
  readonly files: readonly string[];
  readonly bytes: number;
  /** Source modules in the boot chunks, relative to apps/desktop/src. */
  readonly modules: ReadonlySet<string>;
}

/** What Electron evaluates at startup: the entry chunk and its static chunk imports (import() chunks excluded). */
export function bootChunk(output: RolldownOutput): BootChunk {
  const chunks = new Map<string, OutputChunk>();
  for (const item of output.output) if (item.type === "chunk") chunks.set(item.fileName, item);
  const entry = [...chunks.values()].find((chunk) => chunk.isEntry && chunk.name === "main");
  if (entry === undefined) throw new Error("bundle has no main entry chunk");
  const files: string[] = [];
  const modules = new Set<string>();
  let bytes = 0;
  const pending = [entry.fileName];
  for (let fileName = pending.pop(); fileName !== undefined; fileName = pending.pop()) {
    if (files.includes(fileName)) continue;
    const chunk = chunks.get(fileName);
    if (chunk === undefined) continue; // an external import
    files.push(fileName);
    bytes += Buffer.byteLength(chunk.code, "utf8");
    for (const id of chunk.moduleIds) modules.add(relative(SRC, id).split("\\").join("/"));
    pending.push(...chunk.imports);
  }
  return { files, bytes, modules };
}

async function main(): Promise<void> {
  // Drop the files of an older build; dist/node_modules belongs to scripts/emit-secret-redaction.ts.
  for (const entry of await readdir(DIST).catch(() => [] as string[])) {
    if (entry !== "node_modules") await rm(join(DIST, entry), { recursive: true, force: true });
  }
  const output = await bundleMain(true);
  await bundlePreloads(true);
  if (process.argv.includes("--report")) {
    const boot = bootChunk(output);
    const lazy = output.output.filter((item) => item.type === "chunk" && !boot.files.includes(item.fileName));
    console.log(
      "boot: " + boot.files.join(", ") + " " + (boot.bytes / 1024).toFixed(1) + " KiB, " + boot.modules.size + " modules; " +
        lazy.length + " lazy chunks",
    );
  }
}

if (process.argv[1] !== undefined && fileURLToPath(import.meta.url) === process.argv[1]) await main();
