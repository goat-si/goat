// Mutation tests for check-v1-graph.mjs: a small tree that passes, then one break per rule, each of which must fail with
// its own message; and the real repository must pass. Run: node --test apps/web/scripts/check-v1-graph.test.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { BASE_UI_PORTAL_PARTS, checkV1Graph, expectedPathsJson } from "./check-v1-graph.mjs";

const script = fileURLToPath(new URL("./check-v1-graph.mjs", import.meta.url));
const realRoot = path.resolve(path.dirname(script), "../../..");
const V1 = "apps/web/src/v1";
const BRIDGE_HEADER = "// Bridge: v1 apps/web/src/components/Thing.ts is replaced by the GOAT 2 seam (docs/PROVENANCE.md bridge table).\n";

function baseFiles() {
  const aliases = {
    "@base-ui/react/dialog": V1 + "/seam/base-ui/dialog.ts",
    "@goat2/shared/a": "packages/shared/src/a.ts",
    "~": V1,
  };
  const npmAliases = { "//": "seam answers", "@v1/solar": V1 + "/seam/goat2/solarEntry.ts" };
  return {
    "pnpm-lock.yaml": "packages:\n\n  '@base-ui/react@1.9.0':\n    resolution: {}\n",
    "package.json": JSON.stringify({ name: "root", devDependencies: { typescript: "5" } }),
    "apps/web/package.json": JSON.stringify({ dependencies: { "@base-ui/react": "1.9.0", react: "19", "@types/mdast": "4" } }),
    [V1 + "/aliases.json"]: aliases,
    [V1 + "/seam/npm-aliases.json"]: npmAliases,
    "apps/web/tsconfig.v1.paths.json": expectedPathsJson(aliases, npmAliases),
    // A package file the web loads: resolved from its own package too (Stage 3 PR-5 retired the package bridges).
    "packages/shared/src/a.ts": 'import { b } from "./b";\nimport "zod";\nexport const a = b;\n',
    "packages/shared/src/b.ts": "export const b = 1;\n",
    "packages/shared/package.json": JSON.stringify({ name: "@goat2/shared", exports: { "./a": "./src/a.ts" }, dependencies: { zod: "3" } }),
    // A package file the web never loads: resolved from its own package (dependency, self-reference, relative).
    "packages/shared/src/unreached.ts": 'import { z } from "zod";\nimport { a } from "@goat2/shared/a";\nimport { b } from "./b";\nexport const u = [z, a, b];\n',
    // Its tests run under the package's own runner.
    "packages/shared/src/unreached.test.ts": 'import pad from "left-pad";\n',
    // Package test support: web tests may import it, shipped code may not (Rule 7 skips it for that reason).
    "packages/shared/src/testing/helper.ts": "export const h = 1;\n",
    [V1 + "/components/View.test.ts"]: 'import { h } from "../../../../../packages/shared/src/testing/helper";\nexport const t = h;\n',
    "apps/web/vite-plugin-v1.ts": 'const V1_NARROW_ENTRIES = new Map<string, string>([\n  ["@v1/solar", "solarEntry.ts"],\n]);\n',
    [V1 + "/seam/goat2/surfaces.ts"]: "export {};\n",
    [V1 + "/seam/base-ui/dialog.ts"]: 'export * from "../../../../node_modules/@base-ui/react/dialog/index.mjs";\n',
    [V1 + "/seam/goat2/solarEntry.ts"]: 'import { a } from "@goat2/shared/a";\nexport const solar = a;\n',
    [V1 + "/components/View.tsx"]: [
      'import { Dialog } from "@base-ui/react/dialog";',
      'import { a } from "@goat2/shared/a";',
      'import "./view.css";',
      'import { Thing } from "./Thing";',
      'import type { Root } from "mdast";',
      'import { solar } from "~/seam/goat2/solarEntry";',
      "export const v = [Dialog, a, Thing, solar];",
      "",
    ].join("\n"),
    [V1 + "/components/view.css"]: '@import "./base.css";\n.x { background: url("./bg.png"); }\n',
    [V1 + "/components/base.css"]: ".y {}\n",
    [V1 + "/components/bg.png"]: "png",
    [V1 + "/components/Thing.ts"]: BRIDGE_HEADER + 'export * from "../seam/components/Thing.ts";\n',
    [V1 + "/seam/components/Thing.ts"]: "export const Thing = 1;\n",
    // GOAT 2 code outside the v1 graph is not this check's business.
    "apps/web/src/App.tsx": 'import "./not-here";\n',
  };
}

function writeTree(files) {
  const root = mkdtempSync(path.join(tmpdir(), "check-v1-graph-"));
  for (const [file, body] of Object.entries(files)) {
    if (body === undefined) continue;
    mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    writeFileSync(path.join(root, file), typeof body === "string" ? body : JSON.stringify(body, null, 2) + "\n");
  }
  return root;
}

function problemsFor(mutate) {
  const files = baseFiles();
  mutate?.(files);
  const root = writeTree(files);
  try {
    return checkV1Graph(root).problems;
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

/** The same tree with node_modules installed: subpaths are checked against each package's exports. */
function installed(files) {
  const web = "apps/web/node_modules/";
  files[web + "react/package.json"] = JSON.stringify({ name: "react", exports: { ".": "./index.js", "./jsx-runtime": "./jsx-runtime.js" } });
  files[web + "react/index.js"] = "export {};\n";
  files[web + "react/jsx-runtime.js"] = "export {};\n";
  // Conditional and pattern exports: a runtime import must reach an existing file under the build's conditions.
  files[web + "example/package.json"] = JSON.stringify({
    name: "example",
    exports: { "./typed": { types: "./typed.d.ts" }, "./styled": { style: "./styled.css", import: "./styled.js" }, "./*": { types: "./dist/*.d.ts", import: "./dist/*.js" } },
  });
  files[web + "example/dist/thing.js"] = "export {};\n";
  files[web + "example/styled.js"] = "export {};\n";
  files[web + "example/typed.d.ts"] = "export type T = 1;\n";
  const manifest = JSON.parse(files["apps/web/package.json"]);
  files["apps/web/package.json"] = JSON.stringify({ ...manifest, dependencies: { ...manifest.dependencies, example: "1" } });
  files[web + "@types/mdast/package.json"] = JSON.stringify({ name: "@types/mdast" });
  files[web + "@base-ui/react/package.json"] = JSON.stringify({ name: "@base-ui/react" });
  files[web + "@base-ui/react/dialog/index.mjs"] = "export {};\n";
  for (const part of BASE_UI_PORTAL_PARTS) files[web + "@base-ui/react/" + part + "/index.parts.d.mts"] = "export { Portal } from './x';\n";
  files[web + "@base-ui/react/field/index.parts.d.mts"] = "export { Root } from './x';\n";
  files["node_modules/zod/package.json"] = JSON.stringify({ name: "zod", exports: { ".": { types: "./index.d.ts", import: "./index.js" } } });
  files["node_modules/zod/index.js"] = "export {};\n";
  return files;
}

const withAliases = (files, change) => {
  const aliases = { ...files[V1 + "/aliases.json"] };
  change(aliases);
  files[V1 + "/aliases.json"] = aliases;
  files["apps/web/tsconfig.v1.paths.json"] = expectedPathsJson(aliases, files[V1 + "/seam/npm-aliases.json"]);
};
const appendToView = (line) => (files) => {
  files[V1 + "/components/View.tsx"] = line + "\n" + files[V1 + "/components/View.tsx"];
};

test("the clean fixture tree passes", () => {
  assert.deepEqual(problemsFor(), []);
});

test("the clean fixture tree passes with node_modules installed", () => {
  assert.deepEqual(problemsFor((f) => {
    installed(f);
    for (const line of ['import { jsx } from "react/jsx-runtime";', 'import { thing } from "example/thing";', 'import type { T } from "example/typed";', 'import { s } from "example/styled";']) appendToView(line)(f);
  }), []);
});

test("the repository passes", () => {
  const { problems, stats } = checkV1Graph(realRoot);
  assert.deepEqual(problems, []);
  assert.ok(stats.treeFiles > 1000 && stats.imports > 10000, JSON.stringify(stats));
});

const MUTATIONS = [
  // Rule 1: tsconfig.v1.paths.json equals the alias maps.
  ["a hand edit of tsconfig.v1.paths.json", (f) => { f["apps/web/tsconfig.v1.paths.json"] = f["apps/web/tsconfig.v1.paths.json"].replace("shared/src/a.ts", "shared/src/b.ts"); }, /tsconfig\.v1\.paths\.json does not match/u],
  ["an alias added without its TypeScript path", (f) => { f[V1 + "/aliases.json"] = { ...f[V1 + "/aliases.json"], "@goat2/shared/b": "packages/shared/src/b.ts" }; }, /tsconfig\.v1\.paths\.json does not match/u],
  // Rule 2: alias targets exist; the package bridges stay retired.
  ["an alias to a missing file", (f) => withAliases(f, (a) => { a["@goat2/shared/gone"] = "packages/shared/src/gone.ts"; }), /alias target missing: @goat2\/shared\/gone/u],
  ["an npm alias to a missing file", (f) => { f[V1 + "/seam/npm-aliases.json"] = { ...f[V1 + "/seam/npm-aliases.json"], "@v1/gone": V1 + "/seam/goat2/gone.ts" }; f["apps/web/tsconfig.v1.paths.json"] = expectedPathsJson(f[V1 + "/aliases.json"], f[V1 + "/seam/npm-aliases.json"]); }, /alias target missing: @v1\/gone/u],
  ["a workspace-bridges.json brought back", (f) => { f[V1 + "/workspace-bridges.json"] = { "//": "note", "packages/shared/src/b.ts": V1 + "/seam/components/Thing.ts" }; }, /workspace-bridges\.json is retired/u],
  // Rule 3: every import of the v1 graph resolves.
  ["a missing relative import", appendToView('import { gone } from "./Gone";'), /unresolved \.\/Gone in apps\/web\/src\/v1\/components\/View\.tsx/u],
  ["a missing side-effect import", appendToView('import "./side-effect";'), /unresolved \.\/side-effect in/u],
  ["a missing dynamic import", appendToView('const lazy = () => import("./Lazy");'), /unresolved \.\/Lazy in/u],
  ["a missing ~/ import", appendToView('import { x } from "~/nowhere/x";'), /unresolved ~\/nowhere\/x in/u],
  ["an npm package the web does not depend on", appendToView('import pad from "left-pad";'), /left-pad is not a dependency of apps\/web/u],
  ["an unaliased @goat package import", appendToView('import { c } from "@goat2/client-runtime/c";'), /@goat2\/client-runtime is not a dependency/u],
  ["a missing CSS @import", (f) => { f[V1 + "/components/base.css"] = undefined; }, /unresolved \.\/base\.css in apps\/web\/src\/v1\/components\/view\.css/u],
  ["a missing CSS url() asset", (f) => { f[V1 + "/components/bg.png"] = undefined; }, /unresolved \.\/bg\.png in/u],
  ["a broken import in a package file the graph reaches", (f) => { f["packages/shared/src/a.ts"] += 'import "./nope";\n'; }, /unresolved \.\/nope in packages\/shared\/src\/a\.ts/u],
  ["an undeclared dependency in a package file the graph reaches", (f) => { f["packages/shared/src/a.ts"] += 'import "react";\n'; }, /react is not a dependency of packages\/shared/u],
  ["a broken relative import in a package file the web never loads", (f) => { f["packages/shared/src/unreached.ts"] += 'import "./missing";\n'; }, /unresolved \.\/missing in packages\/shared\/src\/unreached\.ts/u],
  ["an undeclared dependency in a package file the web never loads", (f) => { f["packages/shared/src/unreached.ts"] += 'import pad from "left-pad";\n'; }, /left-pad is not a dependency of packages\/shared/u],
  ["a self-reference to a subpath its package does not export", (f) => { f["packages/shared/src/unreached.ts"] += 'import { x } from "@goat2/shared/nope";\n'; }, /@goat2\/shared does not export \.\/nope/u],
  // Installed node_modules: the subpath itself must resolve.
  ["an npm subpath the package does not export", (f) => { installed(f); appendToView('import x from "react/does-not-exist";')(f); }, /react does not export \.\/does-not-exist/u],
  ["a pattern export whose file does not exist", (f) => { installed(f); appendToView('import { m } from "example/missing";')(f); }, /example exports \.\/missing as \.\/dist\/missing\.js, which does not exist/u],
  ["a runtime import of an export with only a types condition", (f) => { installed(f); appendToView('import { t } from "example/typed";')(f); }, /example exports \.\/typed under none of/u],
  ["an exact export whose file does not exist", (f) => { installed(f); f["apps/web/node_modules/react/jsx-runtime.js"] = undefined; appendToView('import { jsx } from "react/jsx-runtime";')(f); }, /react exports \.\/jsx-runtime as \.\/jsx-runtime\.js, which does not exist/u],
  ["a package-root dependency export whose file does not exist", (f) => { installed(f); f["node_modules/zod/index.js"] = undefined; }, /zod exports \. as \.\/index\.js, which does not exist/u],
  ["a self-reference export whose file does not exist", (f) => { f["packages/shared/package.json"] = JSON.stringify({ name: "@goat2/shared", exports: { "./a": "./src/a.ts", "./gone": "./src/gone.ts" }, dependencies: { zod: "3" } }); f["packages/shared/src/unreached.ts"] += 'import { g } from "@goat2/shared/gone";\n'; }, /@goat2\/shared exports \.\/gone as \.\/src\/gone\.ts, which does not exist/u],
  ["a runtime import of a package only its @types answer", (f) => { installed(f); appendToView('import { visit } from "mdast";')(f); }, /mdast is not installed/u],
  ["a node_modules path that does not exist", (f) => { installed(f); f["apps/web/node_modules/@base-ui/react/dialog/index.mjs"] = undefined; }, /unresolved \.\.\/\.\.\/\.\.\/\.\.\/node_modules\/@base-ui\/react\/dialog\/index\.mjs/u],
  ["an installed Base UI whose portal parts drifted from the pin", (f) => { installed(f); f["apps/web/node_modules/@base-ui/react/drawer/index.parts.d.mts"] = undefined; }, /differ from BASE_UI_PORTAL_PARTS/u],
  // Rule 4: Base UI portal parts only through their shims.
  ["a portal part without a shim", appendToView('import { Drawer } from "@base-ui/react/drawer";'), /portal part without a shim: @base-ui\/react\/drawer/u],
  ["the Base UI root barrel", appendToView('import { Menu } from "@base-ui/react";'), /root import bypasses the portal shims/u],
  ["a portal part through node_modules outside seam/base-ui", appendToView('import { Menu } from "../../../../node_modules/@base-ui/react/menu/index.mjs";'), /through node_modules outside seam\/base-ui/u],
  ["a portal part aliased away from its shim", (f) => withAliases(f, (a) => { a["@base-ui/react/dialog"] = V1 + "/seam/goat2/solarEntry.ts"; }), /not its portal shim/u],
  ["a Base UI version the portal pin was not reviewed for", (f) => { f["pnpm-lock.yaml"] = f["pnpm-lock.yaml"].replace("1.9.0", "1.10.0"); }, /portal pin is 1\.9\.0/u],
  // Rule 6: the @v1/* entries vite-plugin-v1.ts answers itself.
  ["a missing @v1/surfaces entry", (f) => { f[V1 + "/seam/goat2/surfaces.ts"] = undefined; }, /@v1\/surfaces entry missing/u],
  ["a narrow entry npm-aliases.json maps elsewhere", (f) => { f[V1 + "/seam/npm-aliases.json"] = { ...f[V1 + "/seam/npm-aliases.json"], "@v1/solar": V1 + "/seam/goat2/surfaces.ts" }; f["apps/web/tsconfig.v1.paths.json"] = expectedPathsJson(f[V1 + "/aliases.json"], f[V1 + "/seam/npm-aliases.json"]); }, /narrow entry @v1\/solar is .* but apps\/web\/src\/v1\/seam\/goat2\/surfaces\.ts in seam\/npm-aliases\.json/u],
  ["a narrow entry whose file is gone", (f) => { f["apps/web/vite-plugin-v1.ts"] = f["apps/web/vite-plugin-v1.ts"].replace("]);", '  ["@v1/gone", "gone.ts"],\n]);'); }, /narrow entry @v1\/gone missing/u],
  ["a vite-plugin-v1.ts this check cannot read", (f) => { f["apps/web/vite-plugin-v1.ts"] = "export {};\n"; }, /no V1_NARROW_ENTRIES map/u],
  // Rule 5: bridge re-exports are well-formed and used.
  ["an orphan bridge re-export", (f) => { f[V1 + "/components/View.tsx"] = f[V1 + "/components/View.tsx"].replace('import { Thing } from "./Thing";\n', "").replace("Thing, ", ""); }, /orphan bridge re-export.*components\/Thing\.ts/u],
  ["a hand-edited bridge re-export", (f) => { f[V1 + "/components/Thing.ts"] += "export const extra = 1;\n"; }, /not the one-line re-export of seam\/components\/Thing\.ts/u],
  ["a bridge re-export whose seam module is gone", (f) => { f[V1 + "/seam/components/Thing.ts"] = undefined; }, /bridge re-export has no seam module/u],
  // Rule 7: a package file's aliased import lands where Node lands it (tsc applies the map to package files, Vite does not).
  [
    "a package file importing a module the alias map answers from the seam",
    (f) => {
      f["packages/shared/package.json"] = JSON.stringify({ name: "@goat2/shared", exports: { "./a": "./src/a.ts", "./c": "./src/c.ts" }, dependencies: { zod: "3" } });
      f["packages/shared/src/c.ts"] = "export const c = 1;\n";
      f[V1 + "/seam/packages/shared/src/c.ts"] = "export const c = 2;\n";
      f[V1 + "/seam/npm-aliases.json"] = { ...f[V1 + "/seam/npm-aliases.json"], "@goat2/shared/c": V1 + "/seam/packages/shared/src/c.ts" };
      f["apps/web/tsconfig.v1.paths.json"] = expectedPathsJson(f[V1 + "/aliases.json"], f[V1 + "/seam/npm-aliases.json"]);
      f["packages/shared/src/a.ts"] += 'import { c } from "@goat2/shared/c";\n';
    },
    /hidden bridge: packages\/shared\/src\/a\.ts imports @goat2\/shared\/c, which the v1 alias map answers with apps\/web\/src\/v1\/seam\/packages\/shared\/src\/c\.ts while Vite loads packages\/shared\/src\/c\.ts/u,
  ],
  ["a package file importing an npm module the alias map answers from the seam", (f) => { f[V1 + "/seam/npm-aliases.json"] = { ...f[V1 + "/seam/npm-aliases.json"], zod: V1 + "/seam/goat2/solarEntry.ts" }; f["apps/web/tsconfig.v1.paths.json"] = expectedPathsJson(f[V1 + "/aliases.json"], f[V1 + "/seam/npm-aliases.json"]); }, /hidden bridge: packages\/shared\/src\/a\.ts imports zod/u],
  // Rule 7's test-support exemption holds only while test support stays out of shipped code.
  ["a package source importing its test support", (f) => { f["packages/shared/src/a.ts"] += 'import { h } from "./testing/helper";\n'; }, /package source packages\/shared\/src\/a\.ts imports test support \.\/testing\/helper/u],
  ["a package source importing test support through the package's exports", (f) => { f["packages/shared/package.json"] = JSON.stringify({ name: "@goat2/shared", exports: { "./a": "./src/a.ts", "./testing/helper": "./src/testing/helper.ts" }, dependencies: { zod: "3" } }); f["packages/shared/src/a.ts"] += 'import { h } from "@goat2/shared/testing/helper";\n'; }, /package source packages\/shared\/src\/a\.ts imports test support @goat2\/shared\/testing\/helper/u],
  ["a web source importing package test support", appendToView('import { h } from "../../../../../packages/shared/src/testing/helper";'), /web file apps\/web\/src\/v1\/components\/View\.tsx imports package test support packages\/shared\/src\/testing\/helper\.ts/u],
];

for (const [name, mutate, expected] of MUTATIONS) {
  test("fails on " + name, () => {
    const problems = problemsFor(mutate);
    assert.ok(problems.some((p) => expected.test(p)), "expected " + expected + " in:\n" + problems.join("\n"));
  });
}

test("the command exits 0 on a clean tree and 1 with one line per problem", () => {
  for (const [mutate, status] of [[undefined, 0], [appendToView('import "./gone";'), 1]]) {
    const files = baseFiles();
    mutate?.(files);
    const root = writeTree(files);
    try {
      const run = spawnSync(process.execPath, [script, "--root", root], { encoding: "utf8", env: { PATH: process.env.PATH ?? "" } });
      assert.equal(run.status, status, run.stdout + run.stderr);
      assert.match(run.stdout, new RegExp("check-v1-graph: .* " + status + " problems\\n$", "u"));
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  }
});

test("tsconfig.v1.paths.json in the repository is what the alias maps produce", () => {
  const read = (file) => JSON.parse(readFileSync(path.join(realRoot, file), "utf8"));
  assert.equal(
    readFileSync(path.join(realRoot, "apps/web/tsconfig.v1.paths.json"), "utf8"),
    expectedPathsJson(read(V1 + "/aliases.json"), read(V1 + "/seam/npm-aliases.json")),
  );
});
