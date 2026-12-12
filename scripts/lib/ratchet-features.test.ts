import test from "node:test";
import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { FEATURE_PUBLIC_FILES, featureBoundaryFindings, importSites } from "./ratchet-features.ts";

function fixture(files: Record<string, string>, run: (root: string, list: string[]) => void): void {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-feature-ratchet-"));
  try {
    for (const [file, text] of Object.entries(files)) {
      NodeFS.mkdirSync(NodePath.dirname(NodePath.join(root, file)), { recursive: true });
      NodeFS.writeFileSync(NodePath.join(root, file), text);
    }
    run(root, Object.keys(files).sort());
  } finally {
    NodeFS.rmSync(root, { recursive: true, force: true });
  }
}

const read = (root: string) => (file: string) => NodeFS.readFileSync(NodePath.join(root, file), "utf8");
/** Findings about the fixture's own files (the listed public surfaces are checked in their own test). */
const own = (findings: ReturnType<typeof featureBoundaryFindings>) => findings.filter((f) => !f.detail.startsWith("listed as a public surface"));
const at = (findings: ReturnType<typeof featureBoundaryFindings>) => own(findings).map((f) => f.ratchet + " " + f.file + ":" + f.line).sort();

test("import sites read named, type-only, side-effect, dynamic and import-type forms", () => {
  const sites = importSites("x.tsx", [
    'import { a, b as c } from "./a.ts";',
    'import type { T } from "./t.ts";',
    'import { type U } from "./u.ts";',
    'import D from "./d.ts";',
    'import * as N from "./n.ts";',
    'import "./x.css";',
    'export { e } from "./e.ts";',
    'const m = import("./m.ts");',
    'type Q = typeof import("./q.ts");',
  ].join("\n"));
  assert.deepEqual(sites.map((s) => [s.spec, s.kind, s.names]), [
    ["./a.ts", "static", ["a", "b"]],
    ["./t.ts", "type", ["T"]],
    ["./u.ts", "type", ["U"]],
    ["./d.ts", "static", null],
    ["./n.ts", "static", null],
    ["./x.css", "static", null],
    ["./e.ts", "static", ["e"]],
    ["./m.ts", "dynamic", null],
    ["./q.ts", "type", null],
  ]);
});

test("core-imports-feature: the shell reaches a feature only through the generated index's import()", () => {
  fixture({
    "apps/web/src/slot-features/a/feature.tsx": "export default { slots: {} };\n",
    "apps/web/src/slot-features/a/manifest.ts": "export const manifest = {};\n",
    "apps/web/src/feature-sdk/slots.ts": "export type X = 1;\n",
    "apps/web/src/feature-slots/featureIndex.gen.ts":
      'import type { X } from "../feature-sdk/slots.ts";\nexport const M = [{ load: () => import("../slot-features/a/feature.tsx") }];\n',
    "apps/web/src/app/Shell.tsx": 'import feature from "../slot-features/a/feature.tsx";\nexport const s = feature;\n',
    "apps/web/src/app/Lazy.ts": 'export const m = () => import("../slot-features/a/feature.tsx");\n',
    "apps/web/src/app/Types.ts": 'import type { default as F } from "~/slot-features/a/feature.tsx";\nexport type G = F;\n',
    "apps/web/src/app/Shell.test.tsx": 'import feature from "../slot-features/a/feature.tsx";\nvoid feature;\n',
  }, (root, files) => {
    assert.deepEqual(at(featureBoundaryFindings(root, files, read(root))), [
      "core-imports-feature apps/web/src/app/Lazy.ts:1",
      "core-imports-feature apps/web/src/app/Shell.tsx:1",
      "core-imports-feature apps/web/src/app/Types.ts:1",
    ]);
  });
  fixture({
    "apps/web/src/slot-features/a/manifest.ts": "export const manifest = {};\n",
    "apps/web/src/feature-slots/featureIndex.gen.ts": 'import { manifest } from "../slot-features/a/manifest.ts";\nexport const M = [manifest];\n',
  }, (root, files) => {
    assert.deepEqual(at(featureBoundaryFindings(root, files, read(root))), ["core-imports-feature apps/web/src/feature-slots/featureIndex.gen.ts:1"]);
  });
});

test("feature-imports-core-internal: a feature imports only its public surfaces", () => {
  const face = FEATURE_PUBLIC_FILES.find((f) => f.endsWith("bot-home/Face.tsx"));
  assert.ok(face);
  fixture({
    "apps/web/src/slot-features/a/feature.tsx": "export default { slots: {} };\n",
    "apps/web/src/slot-features/b/local.ts": "export const l = 1;\n",
    "apps/web/src/slot-features/b/x.tsx": [
      'import { l } from "./local.ts";',
      'import { useState } from "react";',
      'import { HostProvider } from "../../host/HostProvider.tsx";',
      'import { Face } from "../../bot-home/Face.tsx";',
      'import { confirmDialog } from "../../surfaces.ts";',
      'import type { Anything } from "../../surfaces.ts";',
      'import { Workspace } from "../../app/Workspace.tsx";',
      'import other from "../a/feature.tsx";',
      'import { installProviderPort } from "../../surfaces.ts";',
      'import * as S from "../../surfaces.ts";',
      'import { Other } from "../../bot-home/Other.tsx";',
      'import { RAIL_WIDTH } from "~/shell/TopBar.tsx";',
      'import { y } from "../../../../../packages/p/src/y.ts";',
      'import { gone } from "./missing.ts";',
    ].join("\n"),
    "apps/web/src/host/HostProvider.tsx": "export const HostProvider = 1;\n",
    "apps/web/src/bot-home/Face.tsx": "export const Face = 1;\n",
    "apps/web/src/bot-home/Other.tsx": "export const Other = 1;\n",
    "apps/web/src/surfaces.ts": "export const confirmDialog = 1;\nexport const installProviderPort = 1;\nexport type Anything = 1;\n",
    "apps/web/src/app/Workspace.tsx": 'export const Workspace = 1;\n',
    "apps/web/src/shell/TopBar.tsx": "export const RAIL_WIDTH = 44;\n",
    "packages/p/src/y.ts": "export const y = 1;\n",
    "apps/web/src/feature-sdk/slots.ts": 'import type { HostProvider } from "../host/HostProvider.tsx";\nimport { Face } from "../bot-home/Face.tsx";\nexport type Z = typeof HostProvider | typeof Face;\n',
  }, (root, files) => {
    const findings = own(featureBoundaryFindings(root, files, read(root)));
    assert.deepEqual(findings.map((f) => f.file + ":" + f.line).sort(), [
      "apps/web/src/feature-sdk/slots.ts:2",
      "apps/web/src/slot-features/b/x.tsx:10",
      "apps/web/src/slot-features/b/x.tsx:11",
      "apps/web/src/slot-features/b/x.tsx:12",
      "apps/web/src/slot-features/b/x.tsx:13",
      "apps/web/src/slot-features/b/x.tsx:14",
      "apps/web/src/slot-features/b/x.tsx:7",
      "apps/web/src/slot-features/b/x.tsx:8",
      "apps/web/src/slot-features/b/x.tsx:9",
    ]);
    assert.ok(findings.every((f) => f.ratchet === "feature-imports-core-internal"));
    const detail = (line: number) => findings.find((f) => f.file.endsWith("x.tsx") && f.line === line)?.detail ?? "";
    assert.match(detail(8), /another feature/);
    assert.match(detail(9), /installProviderPort/);
    assert.match(detail(10), /whole/);
    assert.match(detail(13), /import packages by name/);
    assert.match(detail(14), /does not resolve/);
  });
});

test("a listed public surface must exist and be used outside the features", () => {
  const face = FEATURE_PUBLIC_FILES.find((f) => f.endsWith("bot-home/Face.tsx")) ?? "";
  const copy = FEATURE_PUBLIC_FILES.find((f) => f.endsWith("bot-home/copy.ts")) ?? "";
  fixture({
    "apps/web/src/slot-features/a/x.tsx": 'import { Face } from "../../bot-home/Face.tsx";\nimport { c } from "../../bot-home/copy.ts";\nexport const v = [Face, c];\n',
    "apps/web/src/bot-home/Face.tsx": "export const Face = 1;\n",
    "apps/web/src/bot-home/copy.ts": "export const c = 1;\n",
    "apps/web/src/app/Shell.tsx": 'import { c } from "../bot-home/copy.ts";\nexport const s = c;\n',
  }, (root, files) => {
    const listed = featureBoundaryFindings(root, files, read(root)).filter((f) => f.detail.startsWith("listed as a public surface"));
    assert.match(listed.find((f) => f.file === face)?.detail ?? "", /only features import it/);
    assert.equal(listed.some((f) => f.file === copy), false);
    assert.ok(listed.some((f) => /missing/.test(f.detail)));
  });
});

test("computed import(): the shell may not build a path into the features, and a feature may not build any", () => {
  fixture({
    "apps/web/src/slot-features/a/feature.tsx": "export default 1;\n",
    "apps/web/src/slot-features/a/x.ts": "export const load = (n: string) => import(`./parts/${n}.ts`);\n",
    "apps/web/src/app/Named.ts": "export const load = (n: string) => import(`../slot-features/${n}/feature.tsx`);\n",
    "apps/web/src/app/Up.ts": "export const load = (n: string) => import(`../${n}`);\n",
    "apps/web/src/app/Opaque.ts": "export const load = (path: string) => import(path);\n",
    "apps/web/src/app/Local.ts": "export const load = (n: string) => import(`./pages/${n}.ts`);\n",
    "apps/web/src/i18n/load.ts": "export const load = (l: string) => import(`./lifted-translations/${l}.json`);\n",
    "apps/web/src/app/Glob.ts": "export const all = import.meta.glob(\"../**/feature.tsx\");\n",
    "apps/web/src/app/LocalGlob.ts": "export const pages = import.meta.glob([\"./pages/*.tsx\"]);\n",
  }, (root, files) => {
    assert.deepEqual(at(featureBoundaryFindings(root, files, read(root))), [
      "core-imports-feature apps/web/src/app/Glob.ts:1",
      "core-imports-feature apps/web/src/app/Named.ts:1",
      "core-imports-feature apps/web/src/app/Opaque.ts:1",
      "core-imports-feature apps/web/src/app/Up.ts:1",
      "feature-imports-core-internal apps/web/src/slot-features/a/x.ts:1",
    ]);
  });
});
