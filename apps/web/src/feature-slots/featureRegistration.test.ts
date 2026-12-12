// P15-10 zero-core-diff registration. Adding a feature is a new folder under src/slot-features/ plus the regenerated index:
// the codegen changes no shell file, and the production entry closure gains no byte (its code differs only in the index
// chunk's hashed name), because the slot host reaches the index and every feature through import(). A build where the
// shell imports the index statically is the control: there the same feature does add entry bytes.
import { cpSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";
import { build, type Plugin } from "vite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { FEATURE_INDEX_FILE, collectFeatures, renderFeatureIndex } from "../../../../scripts/lib/feature-index-codegen.ts";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../../../..");
const webRoot = join(repoRoot, "apps/web");
const SHELL_HOSTS = ["apps/web/src/app/Workspace.tsx", "apps/web/src/components/chat/TimelineAssistantRows.tsx"];

const SAMPLE_MANIFEST = [
  "// A sample feature: a timeline card that needs the host's artifacts capability and contracts version 1.",
  'import type { WebFeatureManifest } from "../../feature-sdk/slots.ts";',
  "",
  "export const manifest = {",
  '  id: "goat.sample",',
  "  manifestVersion: 1,",
  '  requires: { hostCapabilities: ["artifacts"], contractsMin: 1 },',
  "  surfaces: { desktop: true, web: true },",
  '  slots: [{ slot: "timeline.itemRenderer", when: "item=sample-card" }],',
  '  load: () => import("./feature.tsx"),',
  "  budget: { entryBytes: 0, chunkGzipMax: 2_000, idleTimers: 0 },",
  "} satisfies WebFeatureManifest;",
  "",
].join("\n");
const SAMPLE_MODULE = 'export default { slots: { "timeline.itemRenderer": () => "sample card" } };\n';

let scratch = "";

function files(root: string, dir = ""): Map<string, string> {
  const out = new Map<string, string>();
  for (const entry of readdirSync(join(root, dir))) {
    const rel = dir ? dir + "/" + entry : entry;
    if (statSync(join(root, rel)).isDirectory()) for (const [k, v] of files(root, rel)) out.set(k, v);
    else out.set(rel, readFileSync(join(root, rel), "utf8"));
  }
  return out;
}

function writeIndex(root: string): string {
  const { features, hostedSlots, problems } = collectFeatures(root);
  expect(problems).toEqual([]);
  const index = renderFeatureIndex(features, hostedSlots);
  mkdirSync(dirname(join(root, FEATURE_INDEX_FILE)), { recursive: true });
  writeFileSync(join(root, FEATURE_INDEX_FILE), index);
  return index;
}

function addSample(root: string) {
  mkdirSync(join(root, "apps/web/src/slot-features/sample"), { recursive: true });
  writeFileSync(join(root, "apps/web/src/slot-features/sample/manifest.ts"), SAMPLE_MANIFEST);
  writeFileSync(join(root, "apps/web/src/slot-features/sample/feature.tsx"), SAMPLE_MODULE);
}

interface Built {
  readonly entryCode: string;
  readonly entryRaw: number;
  readonly entryGzip: number;
  readonly entryModules: readonly string[];
  readonly lazyCode: readonly string[];
}

/** A production build of the real FeatureSlot.tsx (and, for the control, a static import of the index) as the entry. */
async function buildEntry(indexFile: string, staticIndex: boolean): Promise<Built> {
  const entry = join(scratch, staticIndex ? "entry-static.ts" : "entry.ts");
  writeFileSync(
    entry,
    'export { FeatureSlot } from "' + join(webRoot, "src/feature-slots/FeatureSlot.tsx") + '";\n' +
      (staticIndex ? 'export { FEATURE_MANIFESTS } from "' + join(webRoot, "src/feature-slots/featureIndex.gen.ts") + '";\n' : ""),
  );
  // The index under test, and each feature's entry as a small stand-in module (its own chunk, as the real one is). The
  // entry keeps its exports, so FeatureSlot (and the control's index) cannot be tree-shaken away.
  const fixture: Plugin = {
    name: "feature-registration-fixture",
    enforce: "pre",
    resolveId(source, importer) {
      if (source.endsWith("featureIndex.gen.ts")) return indexFile;
      const feature = /\/slot-features\/([^/]+)\/feature\.tsx$/.exec(source);
      if (feature && importer === indexFile) return "\0feature-stub:" + feature[1];
      return null;
    },
    load(id) {
      return id.startsWith("\0feature-stub:") ? "export default { slots: {}, feature: " + JSON.stringify(id.slice(14)) + " };\n" : null;
    },
  };
  const result = await build({ root: webRoot, configFile: false, logLevel: "silent", plugins: [fixture], build: { write: false, rollupOptions: { input: entry, preserveEntrySignatures: "exports-only" } } });
  const outputs = (Array.isArray(result) ? result : [result]).flatMap((r) => ("output" in r ? r.output : []));
  const chunks = new Map(outputs.flatMap((o) => (o.type === "chunk" ? [[o.fileName, o] as const] : [])));
  const closure: string[] = [];
  const visit = (name: string) => {
    if (closure.includes(name) || !chunks.has(name)) return;
    closure.push(name);
    for (const next of chunks.get(name)?.imports ?? []) visit(next);
  };
  for (const [name, chunk] of chunks) if (chunk.isEntry) visit(name);
  const code = closure.map((name) => chunks.get(name)?.code ?? "").join("\n/*chunk*/\n");
  return {
    entryCode: code,
    entryRaw: Buffer.byteLength(code),
    entryGzip: gzipSync(code).byteLength,
    entryModules: closure.flatMap((name) => Object.keys(chunks.get(name)?.modules ?? {})),
    lazyCode: [...chunks.values()].filter((c) => !closure.includes(c.fileName)).map((c) => c.code),
  };
}

/** The sample's stand-in chunk (the minifier may quote its name with any of the three quotes). */
const SAMPLE_CHUNK = /feature:[`"']sample[`"']/;

/** The entry's code with every hashed chunk name made equal. */
const unhashed = (code: string) => code.replace(/-[A-Za-z0-9_-]{8}\.js/g, "-HASH.js");

beforeAll(() => {
  scratch = mkdtempSync(join(tmpdir(), "goat2-feature-registration-"));
});
afterAll(() => {
  if (scratch) rmSync(scratch, { recursive: true, force: true });
});

describe("adding a feature (P15-10)", () => {
  it("registers it in its slot by regenerating the index, with no change to any shell file", () => {
    const root = join(scratch, "repo");
    cpSync(join(repoRoot, "apps/web/src/slot-features"), join(root, "apps/web/src/slot-features"), { recursive: true });
    for (const file of [...SHELL_HOSTS, "scripts/metrics/wire/budgets.json"]) {
      mkdirSync(dirname(join(root, file)), { recursive: true });
      cpSync(join(repoRoot, file), join(root, file));
    }
    const before = writeIndex(root);
    expect(before).toBe(readFileSync(join(repoRoot, FEATURE_INDEX_FILE), "utf8"));
    const snapshot = files(root);
    addSample(root);
    const after = writeIndex(root);
    const changed = [...files(root)].filter(([file, text]) => snapshot.get(file) !== text).map(([file]) => file);
    expect(changed.filter((file) => !file.startsWith("apps/web/src/slot-features/sample/"))).toEqual([FEATURE_INDEX_FILE]);
    expect(after).toMatch(/\/\/ timeline\.itemRenderer: goat\.mcp-app, goat\.sample/);
    expect(after).toContain('load: () => import("../slot-features/sample/feature.tsx"),');
    expect(after).toContain('requires: { hostCapabilities: ["artifacts"], contractsMin: 1 },');
    for (const file of SHELL_HOSTS) expect(files(root).get(file)).toBe(readFileSync(join(repoRoot, file), "utf8"));
  });

  it("adds no byte to the production entry closure; a static index import would", async () => {
    const root = join(scratch, "repo");
    const withSample = join(scratch, "index-with-sample.ts");
    writeFileSync(withSample, readFileSync(join(root, FEATURE_INDEX_FILE), "utf8"));
    const withoutSample = join(scratch, "index-without-sample.ts");
    writeFileSync(withoutSample, readFileSync(join(repoRoot, FEATURE_INDEX_FILE), "utf8"));

    const without = await buildEntry(withoutSample, false);
    const withIt = await buildEntry(withSample, false);
    expect(without.entryModules.some((id) => id.endsWith("feature-slots/FeatureSlot.tsx"))).toBe(true);
    expect(withIt.entryModules.some((id) => /[\\/]features[\\/]|featureIndex|FeatureSlotHost|feature-stub|index-with/.test(id))).toBe(false);
    expect(withIt.entryRaw).toBe(without.entryRaw);
    expect(unhashed(withIt.entryCode)).toBe(unhashed(without.entryCode));
    expect(withIt.lazyCode.some((code) => SAMPLE_CHUNK.test(code))).toBe(true);
    expect(without.lazyCode.some((code) => SAMPLE_CHUNK.test(code))).toBe(false);

    const staticWithout = await buildEntry(withoutSample, true);
    const staticWith = await buildEntry(withSample, true);
    expect(staticWith.entryRaw).toBeGreaterThan(staticWithout.entryRaw);
    console.log(
      "entry closure without/with the sample: " + without.entryRaw + "/" + withIt.entryRaw + " B raw, " + without.entryGzip + "/" + withIt.entryGzip +
        " B gzip; with a static index import: " + staticWithout.entryRaw + "/" + staticWith.entryRaw + " B raw (" + relative(repoRoot, webRoot) + ")",
    );
  }, 180_000);
});
