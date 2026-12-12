import test from "node:test";
import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { FEATURE_INDEX_FILE, collectFeatures, parseManifest, renderFeatureIndex } from "./feature-index-codegen.ts";

const MANIFEST = (name: string, slot = "thread.stage", extra = "") => [
  'import type { WebFeatureManifest } from "../../feature-sdk/slots.ts";',
  "",
  "export const manifest = {",
  '  id: "goat.' + name + '",',
  "  manifestVersion: 1,",
  "  requires: { hostCapabilities: [], contractsMin: 0 },",
  "  surfaces: { desktop: true, web: true },",
  '  slots: [{ slot: "' + slot + '", when: "mode=' + name + '" }],',
  '  load: () => import("./feature.tsx"),',
  "  budget: { entryBytes: 0, chunkGzipMax: 1_000, idleTimers: 0" + extra + " },",
  "} satisfies WebFeatureManifest;",
  "",
].join("\n");

const SHELL = 'export const S = <><FeatureSlot slot="thread.stage" props={p} /><FeatureSlot slot="thread.sidePanel" props={q} /></>;\n';

function tree(files: Record<string, string>, run: (root: string) => void): void {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-feature-index-"));
  try {
    const all = { "scripts/metrics/wire/budgets.json": JSON.stringify({ scenarios: [{ name: "media-png-first-load" }] }), ...files };
    for (const [file, text] of Object.entries(all)) {
      NodeFS.mkdirSync(NodePath.dirname(NodePath.join(root, file)), { recursive: true });
      NodeFS.writeFileSync(NodePath.join(root, file), text);
    }
    run(root);
  } finally {
    NodeFS.rmSync(root, { recursive: true, force: true });
  }
}

test("a manifest is literals plus one import() into its folder, read without running it", () => {
  const ok = parseManifest("m.ts", MANIFEST("alpha"));
  assert.deepEqual(ok.problems, []);
  assert.equal(ok.manifest?.entry, "./feature.tsx");
  assert.deepEqual(ok.manifest?.data["budget"], { entryBytes: 0, chunkGzipMax: 1000, idleTimers: 0 });
  const refused: Array<[string, RegExp]> = [
    [MANIFEST("a").replace("import type {", "import {"), /only "import type"/],
    [MANIFEST("a") + 'console.log("side effect");\n', /unexpected statement/],
    [MANIFEST("a").replace("manifestVersion: 1,", "manifestVersion: 1, ...base,"), /plain "key: value"/],
    [MANIFEST("a").replace("manifestVersion: 1,", "manifestVersion,"), /plain "key: value"/],
    [MANIFEST("a").replace("contractsMin: 0", "contractsMin: compute()"), /is not a literal/],
    [MANIFEST("a").replace('"goat.a"', "`goat.${name}`"), /is not a literal/],
    [MANIFEST("a").replace('import("./feature.tsx")', 'import("../other/feature.tsx")'), /load must be/],
    [MANIFEST("a").replace('import("./feature.tsx")', 'import("https://evil.example/x.js")'), /load must be/],
    [MANIFEST("a").replace("load: () =>", "load: (x: number) =>"), /load must be/],
    [MANIFEST("a").replace("load: () =>", "load: async () =>"), /load must be/],
    [MANIFEST("a").replace('() => import("./feature.tsx")', "() => fetch(url)"), /load must be/],
    [MANIFEST("a").replace('  load: () => import("./feature.tsx"),\n', ""), /load is missing/],
    [MANIFEST("a") + "export const manifest2 = {};\n", /unexpected statement/],
    ["export const other = {};\n", /no "export const manifest/],
  ];
  for (const [text, pattern] of refused) {
    const result = parseManifest("m.ts", text);
    assert.equal(result.manifest, null, text);
    assert.ok(result.problems.some((p) => pattern.test(p)), pattern + " -> " + JSON.stringify(result.problems));
  }
});

test("collects feature folders in name order and renders a deterministic index", () => {
  tree({
    "apps/web/src/app/Shell.tsx": SHELL,
    "apps/web/src/slot-features/beta/manifest.ts": MANIFEST("beta", "thread.sidePanel"),
    "apps/web/src/slot-features/beta/feature.tsx": "export default { slots: {} };\n",
    "apps/web/src/slot-features/alpha/manifest.ts": MANIFEST("alpha", "thread.stage", ', wireScenarios: ["media-png-first-load"]'),
    "apps/web/src/slot-features/alpha/feature.tsx": "export default { slots: {} };\n",
  }, (root) => {
    const result = collectFeatures(root);
    assert.deepEqual(result.problems, []);
    assert.deepEqual(result.hostedSlots, ["thread.sidePanel", "thread.stage"]);
    assert.deepEqual(result.features.map((f) => f.id), ["goat.alpha", "goat.beta"]);
    const index = renderFeatureIndex(result.features, result.hostedSlots);
    assert.equal(index, renderFeatureIndex(collectFeatures(root).features, collectFeatures(root).hostedSlots));
    assert.match(index, /load: \(\) => import\("\.\.\/slot-features\/alpha\/feature\.tsx"\),/);
    assert.match(index, /budget: \{ entryBytes: 0, chunkGzipMax: 1000, idleTimers: 0, wireScenarios: \["media-png-first-load"\] \},/);
    assert.match(index, /\/\/ thread\.sidePanel: goat\.beta/);
    assert.ok(index.indexOf("goat.alpha") < index.indexOf("goat.beta\""));
    assert.doesNotMatch(index, /from "[^"]*manifest\.ts"|import\("[^"]*manifest\.ts"\)/);
  });
});

test("refuses what would not render or would break a budget", () => {
  tree({
    "apps/web/src/app/Shell.tsx": SHELL + 'export const T = <FeatureSlot slot={dynamic} props={p} />;\n',
    "apps/web/src/slot-features/chip/manifest.ts": MANIFEST("chip", "composer.chip"),
    "apps/web/src/slot-features/chip/feature.tsx": "export default { slots: {} };\n",
    "apps/web/src/slot-features/named/manifest.ts": MANIFEST("other"),
    "apps/web/src/slot-features/named/feature.tsx": "export default { slots: {} };\n",
    "apps/web/src/slot-features/noentry/manifest.ts": MANIFEST("noentry"),
    "apps/web/src/slot-features/wire/manifest.ts": MANIFEST("wire", "thread.stage", ', wireScenarios: ["no-such-scenario"]'),
    "apps/web/src/slot-features/wire/feature.tsx": "export default { slots: {} };\n",
    "apps/web/src/slot-features/timer/manifest.ts": MANIFEST("timer"),
    "apps/web/src/slot-features/timer/feature.tsx": "setInterval(() => undefined, 1000);\nexport default { slots: {} };\n",
    "apps/web/src/slot-features/empty/README.md": "no manifest\n",
    "apps/web/src/slot-features/stray.ts": "export {};\n",
  }, (root) => {
    const problems = collectFeatures(root).problems.join("\n");
    for (const pattern of [
      /Shell\.tsx: <FeatureSlot> needs a literal slot id/,
      /chip\/manifest\.ts: slots\[0\]\.slot composer\.chip has no host in the app shell yet/,
      /named\/manifest\.ts: id goat\.other must be goat\.named/,
      /noentry\/manifest\.ts: load imports \.\/feature\.tsx, which does not exist/,
      /wire scenario no-such-scenario is not in/,
      /timer\/feature\.tsx:1: setInterval keeps a timer/,
      /slot-features\/empty: no manifest\.ts/,
      /slot-features\/stray\.ts: only feature folders/,
    ]) assert.match(problems, pattern);
    assert.deepEqual(collectFeatures(root).features, []);
  });
});

test("--check fails on drift and passes once written", () => {
  tree({
    "apps/web/src/app/Shell.tsx": SHELL,
    "apps/web/src/slot-features/alpha/manifest.ts": MANIFEST("alpha"),
    "apps/web/src/slot-features/alpha/feature.tsx": "export default { slots: {} };\n",
  }, (root) => {
    const result = collectFeatures(root);
    const target = NodePath.join(root, FEATURE_INDEX_FILE);
    NodeFS.mkdirSync(NodePath.dirname(target), { recursive: true });
    NodeFS.writeFileSync(target, renderFeatureIndex([], result.hostedSlots));
    assert.notEqual(NodeFS.readFileSync(target, "utf8"), renderFeatureIndex(result.features, result.hostedSlots));
    NodeFS.writeFileSync(target, renderFeatureIndex(result.features, result.hostedSlots));
    assert.equal(NodeFS.readFileSync(target, "utf8"), renderFeatureIndex(collectFeatures(root).features, collectFeatures(root).hostedSlots));
  });
});

test("the committed index matches the repo's manifests", () => {
  const repoRoot = NodePath.resolve(import.meta.dirname, "../..");
  const result = collectFeatures(repoRoot);
  assert.deepEqual(result.problems, []);
  assert.equal(NodeFS.readFileSync(NodePath.join(repoRoot, FEATURE_INDEX_FILE), "utf8"), renderFeatureIndex(result.features, result.hostedSlots));
});
