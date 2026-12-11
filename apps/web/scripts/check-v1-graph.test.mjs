// Mutation tests for check-v1-graph.mjs: a small tree that passes, then one break per rule, each of which must fail with
// its own message; and the real repository must pass. Run: node --test apps/web/scripts/check-v1-graph.test.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { checkV1Graph, expectedPathsJson } from "./check-v1-graph.mjs";

const script = fileURLToPath(new URL("./check-v1-graph.mjs", import.meta.url));
const realRoot = path.resolve(path.dirname(script), "../../..");
const V1 = "apps/web/src/v1";
const BRIDGE_HEADER = "// Bridge: v1 apps/web/src/components/Thing.ts is replaced by the GOAT 2 seam (docs/PROVENANCE.md bridge table).\n";

function baseFiles() {
  const aliases = {
    "@base-ui/react/dialog": V1 + "/seam/base-ui/dialog.ts",
    "@goat/shared/a": "packages/v1/shared/src/a.ts",
    "~": V1,
  };
  const npmAliases = { "//": "seam answers", "@v1/solar": V1 + "/seam/goat2/solarEntry.ts" };
  return {
    "pnpm-lock.yaml": "packages:\n\n  '@base-ui/react@1.9.0':\n    resolution: {}\n",
    "package.json": JSON.stringify({ name: "root", devDependencies: { typescript: "5" } }),
    "apps/web/package.json": JSON.stringify({ dependencies: { "@base-ui/react": "1.9.0", react: "19", "@types/mdast": "4" } }),
    [V1 + "/aliases.json"]: aliases,
    [V1 + "/seam/npm-aliases.json"]: npmAliases,
    [V1 + "/workspace-bridges.json"]: { "//": "note", "packages/v1/shared/src/b.ts": V1 + "/seam/packages/shared/src/b.ts" },
    "apps/web/tsconfig.v1.paths.json": expectedPathsJson(aliases, npmAliases),
    "packages/v1/shared/src/a.ts": 'import { b } from "./b";\nimport "react";\nexport const a = b;\n',
    "packages/v1/shared/src/b.ts": "export const b = 1;\n",
    [V1 + "/seam/packages/shared/src/b.ts"]: "export const b = 2;\n",
    [V1 + "/seam/base-ui/dialog.ts"]: 'export * from "../../../../node_modules/@base-ui/react/dialog/index.mjs";\n',
    [V1 + "/seam/goat2/solarEntry.ts"]: 'import { a } from "@goat/shared/a";\nexport const solar = a;\n',
    [V1 + "/components/View.tsx"]: [
      'import { Dialog } from "@base-ui/react/dialog";',
      'import { a } from "@goat/shared/a";',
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

test("the repository passes", () => {
  const { problems, stats } = checkV1Graph(realRoot);
  assert.deepEqual(problems, []);
  assert.ok(stats.treeFiles > 1000 && stats.imports > 10000, JSON.stringify(stats));
});

const MUTATIONS = [
  // Rule 1: tsconfig.v1.paths.json equals the alias maps.
  ["a hand edit of tsconfig.v1.paths.json", (f) => { f["apps/web/tsconfig.v1.paths.json"] = f["apps/web/tsconfig.v1.paths.json"].replace("shared/src/a.ts", "shared/src/b.ts"); }, /tsconfig\.v1\.paths\.json does not match/u],
  ["an alias added without its TypeScript path", (f) => { f[V1 + "/aliases.json"] = { ...f[V1 + "/aliases.json"], "@goat/shared/b": "packages/v1/shared/src/b.ts" }; }, /tsconfig\.v1\.paths\.json does not match/u],
  // Rule 2: alias and bridge targets exist.
  ["an alias to a missing file", (f) => withAliases(f, (a) => { a["@goat/shared/gone"] = "packages/v1/shared/src/gone.ts"; }), /alias target missing: @goat\/shared\/gone/u],
  ["an npm alias to a missing file", (f) => { f[V1 + "/seam/npm-aliases.json"] = { ...f[V1 + "/seam/npm-aliases.json"], "@v1/gone": V1 + "/seam/goat2/gone.ts" }; f["apps/web/tsconfig.v1.paths.json"] = expectedPathsJson(f[V1 + "/aliases.json"], f[V1 + "/seam/npm-aliases.json"]); }, /alias target missing: @v1\/gone/u],
  ["a workspace bridge whose seam module is gone", (f) => { f[V1 + "/seam/packages/shared/src/b.ts"] = undefined; }, /workspace bridge seam module missing/u],
  ["a workspace bridge naming a missing package file", (f) => { f["packages/v1/shared/src/b.ts"] = undefined; }, /workspace bridge names a missing package file/u],
  ["a workspace bridge outside the in-place packages", (f) => { f[V1 + "/workspace-bridges.json"] = { ...f[V1 + "/workspace-bridges.json"], [V1 + "/components/base.css"]: V1 + "/seam/components/Thing.ts" }; }, /outside the in-place packages/u],
  // Rule 3: every import of the v1 graph resolves.
  ["a missing relative import", appendToView('import { gone } from "./Gone";'), /unresolved \.\/Gone in apps\/web\/src\/v1\/components\/View\.tsx/u],
  ["a missing side-effect import", appendToView('import "./side-effect";'), /unresolved \.\/side-effect in/u],
  ["a missing dynamic import", appendToView('const lazy = () => import("./Lazy");'), /unresolved \.\/Lazy in/u],
  ["a missing ~/ import", appendToView('import { x } from "~/nowhere/x";'), /unresolved ~\/nowhere\/x in/u],
  ["an npm package the web does not depend on", appendToView('import pad from "left-pad";'), /left-pad is not a dependency of apps\/web/u],
  ["an unaliased @goat package import", appendToView('import { c } from "@goat/client-runtime/c";'), /@goat\/client-runtime is not a dependency/u],
  ["a missing CSS @import", (f) => { f[V1 + "/components/base.css"] = undefined; }, /unresolved \.\/base\.css in apps\/web\/src\/v1\/components\/view\.css/u],
  ["a missing CSS url() asset", (f) => { f[V1 + "/components/bg.png"] = undefined; }, /unresolved \.\/bg\.png in/u],
  ["a broken import in a package file the graph reaches", (f) => { f["packages/v1/shared/src/a.ts"] += 'import "./nope";\n'; }, /unresolved \.\/nope in packages\/v1\/shared\/src\/a\.ts/u],
  // Rule 4: Base UI portal parts only through their shims.
  ["a portal part without a shim", appendToView('import { Drawer } from "@base-ui/react/drawer";'), /portal part without a shim: @base-ui\/react\/drawer/u],
  ["the Base UI root barrel", appendToView('import { Menu } from "@base-ui/react";'), /root import bypasses the portal shims/u],
  ["a portal part through node_modules outside seam/base-ui", appendToView('import { Menu } from "../../../../node_modules/@base-ui/react/menu/index.mjs";'), /through node_modules outside seam\/base-ui/u],
  ["a portal part aliased away from its shim", (f) => withAliases(f, (a) => { a["@base-ui/react/dialog"] = V1 + "/seam/goat2/solarEntry.ts"; }), /not its portal shim/u],
  ["a Base UI version the portal pin was not reviewed for", (f) => { f["pnpm-lock.yaml"] = f["pnpm-lock.yaml"].replace("1.9.0", "1.10.0"); }, /portal pin is 1\.9\.0/u],
  // Rule 5: bridge re-exports are well-formed and used.
  ["an orphan bridge re-export", (f) => { f[V1 + "/components/View.tsx"] = f[V1 + "/components/View.tsx"].replace('import { Thing } from "./Thing";\n', "").replace("Thing, ", ""); }, /orphan bridge re-export.*components\/Thing\.ts/u],
  ["a hand-edited bridge re-export", (f) => { f[V1 + "/components/Thing.ts"] += "export const extra = 1;\n"; }, /not the one-line re-export of seam\/components\/Thing\.ts/u],
  ["a bridge re-export whose seam module is gone", (f) => { f[V1 + "/seam/components/Thing.ts"] = undefined; }, /bridge re-export has no seam module/u],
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
