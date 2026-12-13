import test from "node:test";
import assert from "node:assert/strict";
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import { layersPython } from "./layers-python.ts";

// Node built-ins only: Repo Hygiene runs this file without a pnpm install (no typescript).

// scripts/check-frontend-layers.py on small fixture repositories: every rule fails on a tree that breaks it.
const CHECKER = fileURLToPath(new URL("../check-frontend-layers.py", import.meta.url));
const ALLOWLIST = "scripts/frontend-layer-allowlist.json";

const CONFIG = {
  layers: {
    L0: { may_import: [] },
    L1: { may_import: ["L0"] },
    "L2-leaf": { may_import: ["L0"] },
    "L2-kit": { may_import: ["L0", "L1", "L2-leaf"] },
    L3: { may_import: ["L0", "L1", "L2-leaf", "L2-kit"] },
    L4: { may_import: ["L0", "L1", "L2-leaf", "L2-kit", "L3"] },
  },
  packages: {
    "@goat2/contracts": { layer: "L0" },
    "@goat2/client": { layer: "L1" },
    "@goat2/icons": { layer: "L2-leaf" },
  },
  apps: {
    web: { dir: "apps/web", scan: ["src/"], aliases: { "~/": "src/" }, kit: ["src/lib/"] },
    mobile: { dir: "apps/mobile", scan: ["src/"], kit: ["src/lib/"], features: "src/features/" },
  },
};

const pkg = (name: string) => JSON.stringify({ name });

/** A lattice with no violation: every import goes down a layer, features import each other through barrels only. */
const CLEAN: Record<string, string> = {
  "packages/contracts/package.json": pkg("@goat2/contracts"),
  "packages/contracts/src/index.ts": "export type Id = string;\n",
  "packages/client/package.json": pkg("@goat2/client"),
  "packages/client/src/index.ts": 'import type { Id } from "@goat2/contracts";\nexport const id = (x: Id) => x;\n',
  "packages/icons/package.json": pkg("@goat2/icons"),
  "packages/icons/src/index.ts": 'import type { Id } from "@goat2/contracts";\nexport const icon = (x: Id) => x;\n',
  "apps/web/package.json": pkg("@goat2/web"),
  "apps/web/src/lib/format.ts": 'import { id } from "@goat2/client";\nexport const format = id;\n',
  "apps/web/src/App.tsx": 'import { format } from "~/lib/format";\nimport { icon } from "@goat2/icons";\nexport const App = () => format(icon("a"));\n',
  "apps/mobile/package.json": pkg("@goat/mobile"),
  "apps/mobile/src/lib/theme.ts": "export const theme = 1;\n",
  "apps/mobile/src/features/home/index.ts": 'export { Home } from "./Home";\n',
  "apps/mobile/src/features/home/Home.tsx": 'import { theme } from "../../lib/theme";\nimport { Chat } from "../chat";\nexport const Home = () => [theme, Chat];\n',
  "apps/mobile/src/features/chat/index.ts": 'export { Chat } from "./Chat.tsx";\n',
  "apps/mobile/src/features/chat/Chat.tsx": 'import { id } from "@goat2/client";\nexport const Chat = id;\n',
  "apps/mobile/src/App.tsx": 'import { Home } from "./features/home";\nimport { theme } from "./lib/theme.js";\nexport const App = () => [Home, theme];\n',
};

const roots: string[] = [];
test.after(() => {
  for (const root of roots) NodeFS.rmSync(root, { recursive: true, force: true });
});

function git(root: string, ...args: string[]): string {
  return NodeChildProcess.execFileSync(
    "git",
    ["-c", "user.name=fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", ...args],
    { cwd: root, encoding: "utf8" },
  );
}

function write(root: string, files: Record<string, string | null>): void {
  for (const [file, text] of Object.entries(files)) {
    const path = NodePath.join(root, file);
    if (text === null) {
      NodeFS.rmSync(path, { force: true });
      continue;
    }
    NodeFS.mkdirSync(NodePath.dirname(path), { recursive: true });
    NodeFS.writeFileSync(path, text);
  }
}

/** A committed fixture repository: the clean lattice, the config and the given changes. */
function fixture(changes: Record<string, string | null> = {}, config: object = CONFIG): string {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-frontend-layers-"));
  roots.push(root);
  git(root, "init", "-q", "-b", "main");
  write(root, { ...CLEAN, "scripts/frontend-layers.json": JSON.stringify(config), ...changes });
  git(root, "add", "-A");
  git(root, "commit", "-q", "-m", "base");
  return root;
}

/** out is stdout then stderr, for messages; --json is parsed from stdout alone, as pnpm check:ratchets reads it. */
function check(root: string, ...args: string[]): { status: number | null; out: string; stdout: string } {
  const run = NodeChildProcess.spawnSync(layersPython(), [CHECKER, "--root", root, ...args], { encoding: "utf8" });
  return { status: run.status, out: run.stdout + run.stderr, stdout: run.stdout };
}

function allowlist(root: string, edges: Record<string, number>): void {
  write(root, { [ALLOWLIST]: JSON.stringify({ edges }) });
}

function listed(root: string): Record<string, number> {
  return (JSON.parse(NodeFS.readFileSync(NodePath.join(root, ALLOWLIST), "utf8")) as { edges: Record<string, number> }).edges;
}

test("a lattice whose imports only go down and through barrels passes", () => {
  const { status, out } = check(fixture());
  assert.equal(status, 0, out);
  assert.match(out, /check-frontend-layers: ok, 11 files/u);
});

test("an L2-leaf package importing L1 (@goat2/client) is a new layer violation", () => {
  const root = fixture({ "packages/icons/src/index.ts": 'import { id } from "@goat2/client";\nexport const icon = id;\n' });
  const { status, out } = check(root);
  assert.equal(status, 1, out);
  assert.match(out, /NEW {3}layer packages\/icons\/src\/index\.ts -> @goat2\/client\n.*@goat2\/icons \(L2-leaf\) imports @goat2\/client \(L1\): L2-leaf may import L0/u);
});

test("a kit file importing the app shell, and a lower package importing an app, are layer violations", () => {
  const root = fixture({
    "apps/web/src/lib/format.ts": 'import { App } from "../App";\nexport const format = App;\n',
    "packages/client/src/index.ts": 'import { theme } from "../../../apps/mobile/src/lib/theme";\nexport const id = theme;\n',
  });
  const { status, out } = check(root);
  assert.equal(status, 1, out);
  assert.match(out, /NEW {3}layer apps\/web\/src\/lib\/format\.ts -> web:shell/u);
  assert.match(out, /NEW {3}layer packages\/client\/src\/index\.ts -> mobile:kit/u);
});

test("features are imported through their index.ts barrel only; a kit file reaching a feature counts once, as layer", () => {
  const root = fixture({
    "apps/mobile/src/App.tsx": 'import { Home } from "./features/home/Home";\nimport { Chat } from "./features/chat/index";\nexport const App = [Home, Chat];\n',
    "apps/mobile/src/lib/theme.ts": 'import { Chat } from "../features/chat/Chat";\nexport const theme = Chat;\n',
  });
  const { status, out } = check(root);
  assert.equal(status, 1, out);
  assert.match(out, /NEW {3}barrel apps\/mobile\/src\/App\.tsx -> mobile:features\/home\n.*past the mobile:features\/home barrel/u);
  assert.match(out, /NEW {3}layer apps\/mobile\/src\/lib\/theme\.ts -> mobile:features\/chat/u);
  assert.doesNotMatch(out, /barrel apps\/mobile\/src\/App\.tsx -> mobile:features\/chat/u);
  assert.doesNotMatch(out, /barrel apps\/mobile\/src\/lib\/theme\.ts/u);
});

test("two features importing each other form an import cycle (Tarjan SCC larger than one)", () => {
  const root = fixture({
    "apps/mobile/src/features/chat/Chat.tsx": 'import { Home } from "../home";\nexport const Chat = Home;\n',
  });
  const { status, out } = check(root);
  assert.equal(status, 1, out);
  assert.match(out, /NEW {3}cycle mobile:features\/chat -> mobile:features\/home\n.*closes an import cycle of 2 units/u);
  assert.match(out, /NEW {3}cycle mobile:features\/home -> mobile:features\/chat/u);
  assert.doesNotMatch(out, /NEW {3}barrel/u);
});

test("an app importing another app is a cross-app violation", () => {
  const root = fixture({ "apps/web/src/App.tsx": 'import { App as Phone } from "../../mobile/src/App";\nexport const App = Phone;\n' });
  const { status, out } = check(root);
  assert.equal(status, 1, out);
  assert.match(out, /NEW {3}cross-app apps\/web\/src\/App\.tsx -> mobile:shell/u);
});

test("the import reader skips comments and counts type-only, typeof import(), require, re-exports and side effects", () => {
  const leaf = (name: string, text: string) => ({ [`packages/icons/src/${name}.ts`]: text });
  const root = fixture({
    ...leaf("lineComment", '// import { id } from "@goat2/client";\nexport const a = 1;\n'),
    ...leaf("docComment", '/**\n * import { id } from "@goat2/client";\n * await import("@goat2/client");\n */\nexport const a = 1;\n'),
    ...leaf("trailingComment", 'export const a = 1; // see import("@goat2/client")\n'),
    ...leaf("typeOnly", 'import type {\n  Id,\n} from "@goat2/client";\nexport type A = Id;\n'),
    ...leaf("typeofImport", 'export type C = typeof import("@goat2/client");\n'),
    ...leaf("reExport", 'export * from "@goat2/client";\n'),
    ...leaf("requireCall", 'const c = require("@goat2/client/deep");\nexport { c };\n'),
    ...leaf("sideEffect", 'import "@goat2/client";\n'),
    ...leaf("dynamic", 'export const load = () => import(\n  "@goat2/client"\n);\n'),
    ...leaf("twoOnALine", 'import { Id } from "@goat2/contracts"; import { id } from "@goat2/client";\nexport const a = [id] as Id[];\n'),
    ...leaf("chunkComment", 'export const load = () => import(/* webpackChunkName: "c" */ "@goat2/client");\n'),
    ...leaf("blockComment", '/*\nimport { id } from "@goat2/client";\n*/\nexport const a = 1;\n'),
    ...leaf("template", 'export const code = \u0060\nimport { id } from "@goat2/client";\nawait import("@goat2/client");\n\u0060;\n'),
    ...leaf("stringWithSlashes", 'const url = "https://example.invalid/x"; import { id } from "@goat2/client";\nexport const a = [url, id];\n'),
    ...leaf("backtickSpecifier", 'export const load = () => import(\u0060@goat2/client\u0060);\n'),
    ...leaf("commentAfterFrom", 'export * from /* c */ "@goat2/client";\n'),
    ...leaf("lineCommentAfterFrom", 'export * from // c\n"@goat2/client";\n'),
    ...leaf("afterBlockComment", '/**/import { id } from "@goat2/client";\nexport const a = id;\n'),
    ...leaf("afterBrace", 'if (globalThis) {}import { id } from "@goat2/client";\nexport const a = id;\n'),
    ...leaf("braceComment", 'import {\n  id, // }\n} from "@goat2/client";\nexport const a = id;\n'),
    ...leaf("augmentation", 'import type { Id } from "@goat2/contracts";\ndeclare module "@goat2/client" {\n  interface X { a: Id }\n}\nexport {};\n'),
    ...leaf("namespaceReexport", 'export * as Client from "@goat2/client";\n'),
    ...leaf("substitution", 'export const s = async () => \u0060$' + '{await import("@goat2/client")}\u0060;\n'),
  });
  const { status, out } = check(root);
  assert.equal(status, 1, out);
  const flagged = [...out.matchAll(/NEW {3}layer packages\/icons\/src\/(\w+)\.ts/gu)].map((m) => m[1]).sort();
  // Template literal text is read, not masked (a regex cannot follow nested substitutions): a code sample there counts.
  assert.deepEqual(flagged, [
    "afterBlockComment", "afterBrace", "augmentation", "backtickSpecifier", "braceComment", "chunkComment", "commentAfterFrom",
    "dynamic", "lineCommentAfterFrom", "namespaceReexport", "reExport", "requireCall", "sideEffect", "stringWithSlashes",
    "substitution", "template", "twoOnALine", "typeOnly", "typeofImport",
  ]);
});

test("tests, generated files and declarations are not importers", () => {
  const bad = 'import { id } from "@goat2/client";\nexport const x = id;\n';
  const root = fixture({
    "packages/icons/src/index.test.ts": bad,
    "packages/icons/src/__tests__/a.ts": bad,
    "packages/icons/src/generated/a.ts": bad,
    "packages/icons/src/a.d.ts": 'import type { id } from "@goat2/client";\nexport type X = typeof id;\n',
  });
  const { status, out } = check(root);
  assert.equal(status, 0, out);
});

test("same-layer package imports need same_layer_deps; a package without a layer fails; the layer relation must be a DAG", () => {
  const config = structuredClone(CONFIG) as typeof CONFIG & { packages: Record<string, { layer: string; same_layer_deps?: string[] }> };
  config.packages["@goat2/runtime"] = { layer: "L0" };
  const root = fixture({
    "packages/runtime/package.json": pkg("@goat2/runtime"),
    "packages/runtime/src/index.ts": 'export * from "@goat2/contracts";\n',
    "packages/stray/package.json": pkg("@goat2/stray"),
    "packages/stray/src/index.ts": "export const a = 1;\n",
  }, config);
  const first = check(root);
  assert.equal(first.status, 1, first.out);
  assert.match(first.out, /NEW {3}same-layer packages\/runtime\/src\/index\.ts -> @goat2\/contracts/u);
  assert.match(first.out, /@goat2\/stray: workspace package without a layer/u);

  config.packages["@goat2/runtime"] = { layer: "L0", same_layer_deps: ["@goat2/contracts"] };
  (config.packages as Record<string, { layer: string }>)["@goat2/stray"] = { layer: "L0" };
  write(root, { "scripts/frontend-layers.json": JSON.stringify(config) });
  const second = check(root);
  assert.equal(second.status, 0, second.out);

  const cyclic = structuredClone(CONFIG);
  cyclic.layers.L0 = { may_import: ["L1"] };
  write(root, { "scripts/frontend-layers.json": JSON.stringify(cyclic) });
  const third = check(root);
  assert.equal(third.status, 2, third.out);
  assert.match(third.out, /layer L0 may_import L1, which is not declared before it/u);
});

test("the allowlist freezes violations, fails stale entries, prunes without adding and never re-initializes", () => {
  const leafToClient = 'import { id } from "@goat2/client";\nexport const icon = id;\n';
  const root = fixture({ "packages/icons/src/index.ts": leafToClient });
  const init = check(root, "--init");
  assert.equal(init.status, 0, init.out);
  assert.deepEqual(listed(root), { "layer packages/icons/src/index.ts -> @goat2/client": 1 });
  assert.doesNotMatch(NodeFS.readFileSync(NodePath.join(root, ALLOWLIST), "utf8"), /\r/u, "the allowlist is written with LF on every OS");
  assert.equal(check(root, "--init").status, 2, "--init refuses once the allowlist exists");

  // A frozen violation passes; a new one beside it still fails.
  assert.equal(check(root).status, 0);
  write(root, { "packages/icons/src/more.ts": leafToClient });
  const added = check(root);
  assert.equal(added.status, 1, added.out);
  assert.match(added.out, /NEW {3}layer packages\/icons\/src\/more\.ts -> @goat2\/client/u);
  write(root, { "packages/icons/src/more.ts": null });

  // Fixed: the entry is stale until it leaves the list; --prune removes it and adds nothing.
  write(root, { "packages/icons/src/index.ts": CLEAN["packages/icons/src/index.ts"] ?? "" });
  const stale = check(root);
  assert.equal(stale.status, 1, stale.out);
  assert.match(stale.out, /STALE layer packages\/icons\/src\/index\.ts -> @goat2\/client/u);
  write(root, { "packages/icons/src/more.ts": leafToClient });
  const pruned = check(root, "--prune");
  assert.deepEqual(listed(root), {});
  assert.equal(pruned.status, 1, "--prune never lists the new violation");
  assert.match(pruned.out, /NEW {3}layer packages\/icons\/src\/more\.ts/u);
});

test("--changed fails when the allowlist gained an entry against the base, so two PRs cannot trade violations", () => {
  const root = fixture({ "packages/icons/src/index.ts": 'import { id } from "@goat2/client";\nexport const icon = id;\n' });
  assert.equal(check(root, "--init").status, 0);
  git(root, "add", "-A");
  git(root, "commit", "-q", "-m", "freeze");
  const base = git(root, "rev-parse", "HEAD").trim();

  // Fix the frozen violation, add another, and list the new one instead: the count stays, the entry is new.
  write(root, {
    "packages/icons/src/index.ts": CLEAN["packages/icons/src/index.ts"] ?? "",
    "packages/icons/src/other.ts": 'import { id } from "@goat2/client";\nexport const other = id;\n',
  });
  allowlist(root, { "layer packages/icons/src/other.ts -> @goat2/client": 1 });
  const full = check(root);
  assert.equal(full.status, 0, "a full scan alone sees a consistent list");
  const changed = check(root, "--changed", base);
  assert.equal(changed.status, 1, changed.out);
  assert.match(changed.out, /ADDED layer packages\/icons\/src\/other\.ts -> @goat2\/client \(1 import sites, base allows 0\)/u);

  // Only removals against the base pass.
  write(root, { "packages/icons/src/other.ts": null });
  allowlist(root, {});
  const fixed = check(root, "--changed", base);
  assert.equal(fixed.status, 0, fixed.out);
});

test("--changed bootstraps when the base has no allowlist and reports only the changed files' violations", () => {
  const root = fixture({ "apps/web/src/lib/format.ts": 'import { App } from "../App";\nexport const format = App;\n' });
  const base = git(root, "rev-parse", "HEAD").trim();
  assert.equal(check(root, "--init").status, 0);
  const boot = check(root, "--changed", base);
  assert.equal(boot.status, 0, boot.out);

  write(root, { "packages/icons/src/index.ts": 'import { id } from "@goat2/client";\nexport const icon = id;\n' });
  git(root, "add", "-A");
  git(root, "commit", "-q", "-m", "unrelated");
  write(root, { "apps/mobile/src/App.tsx": 'import { Home } from "./features/home/Home";\nexport const App = Home;\n' });
  const changed = check(root, "--changed", "HEAD");
  assert.equal(changed.status, 1, changed.out);
  assert.match(changed.out, /NEW {3}barrel apps\/mobile\/src\/App\.tsx -> mobile:features\/home/u);
  assert.doesNotMatch(changed.out, /NEW {3}layer packages\/icons/u);
  assert.match(changed.out, /and 1 more outside the changed files/u);
});

test("--json reports the counts pnpm check:ratchets reads", () => {
  const root = fixture({ "packages/icons/src/index.ts": 'import { id } from "@goat2/client";\nexport const icon = id;\n' });
  allowlist(root, { "layer apps/web/src/gone.ts -> web:shell": 2 });
  const { status, out, stdout } = check(root, "--json");
  assert.equal(status, 1, out);
  const report = JSON.parse(stdout) as { files: number; allowlist: Array<{ entry: string; sites: number }>; missing: string[]; new: Array<{ entry: string }>; stale: string[] };
  assert.equal(report.files, 11);
  assert.deepEqual(report.allowlist, [{ entry: "layer apps/web/src/gone.ts -> web:shell", sites: 2 }]);
  assert.deepEqual(report.new.map((item) => item.entry), ["layer packages/icons/src/index.ts -> @goat2/client"]);
  assert.deepEqual(report.stale, ["layer apps/web/src/gone.ts -> web:shell"]);
  assert.deepEqual(report.missing, []);
});

test("--json weighs each allowlisted entry by its import sites, so a listed file cannot add more of the same imports", () => {
  const root = fixture({
    "packages/icons/src/index.ts": 'import { id } from "@goat2/client";\nimport type { Id } from "@goat2/client";\nexport const icon = (x: Id) => id(x);\n',
    "apps/mobile/src/features/chat/Chat.tsx": 'import { Home } from "../home";\nimport { Home as Again } from "../home/index.ts";\nexport const Chat = [Home, Again];\n',
  });
  assert.equal(check(root, "--init").status, 0);
  const report = JSON.parse(check(root, "--json").stdout) as { allowlist: Array<{ entry: string; sites: number }> };
  assert.deepEqual(report.allowlist, [
    { entry: "cycle mobile:features/chat -> mobile:features/home", sites: 2 },
    { entry: "cycle mobile:features/home -> mobile:features/chat", sites: 1 },
    { entry: "layer packages/icons/src/index.ts -> @goat2/client", sites: 2 },
  ]);
});

test("an import of a package outside the lattice (ignore_packages) is a layer violation; an empty kit prefix is a config error", () => {
  const config = { ...structuredClone(CONFIG), ignore_packages: ["@goat2/worker"] };
  const root = fixture({
    "packages/worker/package.json": pkg("@goat2/worker"),
    "packages/worker/src/index.ts": 'import "../../../apps/web/src/App";\nexport const work = 1;\n',
    "apps/web/src/App.tsx": 'import { work } from "@goat2/worker";\nexport const App = work;\n',
  }, config);
  const { status, out } = check(root);
  assert.equal(status, 1, out);
  assert.match(out, /NEW {3}layer apps\/web\/src\/App\.tsx -> @goat2\/worker\n.*outside the frontend lattice/u);
  assert.doesNotMatch(out, /packages\/worker\/src/u, "an ignored package is never an importer");

  const empty = structuredClone(CONFIG);
  empty.apps.web.kit = ["src/lib/", "src/hooks/"];
  write(root, { "scripts/frontend-layers.json": JSON.stringify(empty) });
  const bad = check(root);
  assert.equal(bad.status, 2, bad.out);
  assert.match(bad.out, /app web: src\/hooks\/ matches no file under apps\/web/u);
});

test("--changed fails when the layer config loosens against the base; a new package entry is allowed", () => {
  const root = fixture();
  const base = git(root, "rev-parse", "HEAD").trim();
  const loose = structuredClone(CONFIG) as typeof CONFIG & { ignore_packages?: string[]; packages: Record<string, { layer: string; same_layer_deps?: string[] }> };
  loose.layers["L2-leaf"] = { may_import: ["L0", "L1"] };
  loose.packages["@goat2/icons"] = { layer: "L2-kit" };
  loose.packages["@goat2/client"] = { layer: "L1", same_layer_deps: [] };
  loose.ignore_packages = ["@goat2/contracts"];
  loose.apps.web.kit = ["src/lib/", "src/App"];
  loose.apps.web.aliases = { "~/": "src/", "@/": "src/" };
  loose.apps.mobile.scan = [];
  loose.packages["@goat2/brand-new"] = { layer: "L0" };
  write(root, { "scripts/frontend-layers.json": JSON.stringify(loose) });
  const { status, out } = check(root, "--changed", base);
  assert.equal(status, 1, out);
  const loosened = [...out.matchAll(/^LOOSE (.*)$/gmu)].map((m) => m[1]);
  assert.deepEqual(loosened, [
    "layer L2-leaf may now import L1",
    "package @goat2/icons moved from L2-leaf to L2-kit",
    "ignore_packages gained @goat2/contracts",
    "app web kit gained src/App",
    "app web changed its aliases",
    "app mobile no longer scans src/",
  ]);
  const tighter = structuredClone(CONFIG) as typeof CONFIG & { packages: Record<string, { layer: string }> };
  tighter.packages["@goat2/brand-new"] = { layer: "L0" };
  tighter.layers["L2-kit"] = { may_import: ["L0", "L1"] };
  write(root, { "scripts/frontend-layers.json": JSON.stringify(tighter) });
  const ok = check(root, "--changed", base);
  assert.equal(ok.status, 0, ok.out);
});

test("--changed fails when a frozen exemption list grew, and lets a renamed file keep its entry", () => {
  const lifted = (files: string[]) => JSON.stringify({ files: { "packages/client/": files } });
  const lazy = (entries: Array<{ file: string; specifier: string; count: number }>) => JSON.stringify({ entries: entries.map((e) => ({ ...e, reason: "fixture" })) });
  const root = fixture({
    "packages/client/src/old.ts": "export const old = 1;\n",
    "scripts/lifted-v1-package-files.json": lifted(["src/index.ts", "src/old.ts"]),
    "scripts/mobile-lazy-import-allowlist.json": lazy([{ file: "apps/mobile/src/App.tsx", specifier: "expo-haptics", count: 1 }]),
    "apps/web/src/lib/format.ts": 'import { App } from "../App";\nexport const format = App;\n',
  });
  assert.equal(check(root, "--init").status, 0);
  git(root, "add", "-A");
  git(root, "commit", "-q", "-m", "freeze");
  const base = git(root, "rev-parse", "HEAD").trim();

  write(root, {
    "scripts/lifted-v1-package-files.json": lifted(["src/index.ts", "src/old.ts", "src/new.ts"]),
    "scripts/mobile-lazy-import-allowlist.json": lazy([
      { file: "apps/mobile/src/App.tsx", specifier: "expo-haptics", count: 2 },
      { file: "apps/mobile/src/lib/theme.ts", specifier: "expo-sharing", count: 1 },
    ]),
  });
  const grown = check(root, "--changed", base);
  assert.equal(grown.status, 1, grown.out);
  assert.deepEqual([...grown.out.matchAll(/^GROWN (.*)$/gmu)].map((m) => m[1]), [
    "scripts/lifted-v1-package-files.json: packages/client/src/new.ts",
    "scripts/mobile-lazy-import-allowlist.json: apps/mobile/src/App.tsx expo-haptics x2 (base allows 1)",
    "scripts/mobile-lazy-import-allowlist.json: apps/mobile/src/lib/theme.ts expo-sharing x1 (base allows 0)",
  ]);

  // A rename carries the lifted path, the lazy-import entry and the allowlist entry to the new name.
  write(root, {
    "scripts/lifted-v1-package-files.json": lifted(["src/index.ts", "src/renamed.ts"]),
    "scripts/mobile-lazy-import-allowlist.json": lazy([{ file: "apps/mobile/src/Root.tsx", specifier: "expo-haptics", count: 1 }]),
  });
  git(root, "mv", "packages/client/src/old.ts", "packages/client/src/renamed.ts");
  git(root, "mv", "apps/mobile/src/App.tsx", "apps/mobile/src/Root.tsx");
  git(root, "mv", "apps/web/src/lib/format.ts", "apps/web/src/lib/formatting.ts");
  allowlist(root, { "layer apps/web/src/lib/formatting.ts -> web:shell": 1 });
  const moved = check(root, "--changed", base);
  assert.equal(moved.status, 0, moved.out);
});

test("bad arguments exit 2 with usage instead of a traceback", () => {
  const run = NodeChildProcess.spawnSync(layersPython(), [CHECKER, "--changed"], { encoding: "utf8" });
  assert.equal(run.status, 2);
  assert.match(run.stderr, /usage: /u);
  assert.doesNotMatch(run.stderr, /Traceback/u);
});

test("an allowlist entry counts import sites: a listed pair cannot gain sites, and fewer sites must be lowered", () => {
  const root = fixture({ "apps/mobile/src/App.tsx": 'import { Home } from "./features/home/Home";\nexport const App = Home;\n' });
  assert.equal(check(root, "--init").status, 0);
  write(root, { "apps/mobile/src/App.tsx": 'import { Home } from "./features/home/Home";\nimport { Chat } from "./features/home/Home.tsx";\nexport const App = [Home, Chat];\n' });
  const more = check(root);
  assert.equal(more.status, 1, more.out);
  assert.match(more.out, /MORE {2}barrel apps\/mobile\/src\/App\.tsx -> mobile:features\/home\n {6}2 import sites, the allowlist allows 1/u);
  allowlist(root, { "barrel apps/mobile/src/App.tsx -> mobile:features/home": 3 });
  const fewer = check(root);
  assert.equal(fewer.status, 1, fewer.out);
  assert.match(fewer.out, /STALE barrel apps\/mobile\/src\/App\.tsx -> mobile:features\/home\n {6}2 import sites left of 3/u);
  assert.equal(check(root, "--prune").status, 0);
  assert.deepEqual(listed(root), { "barrel apps/mobile/src/App.tsx -> mobile:features/home": 2 });
});

test("the first allowlist (no allowlist at the base) may only freeze importers the base already had, unchanged", () => {
  const root = fixture({ "apps/web/src/lib/format.ts": 'import { App } from "../App";\nexport const format = App;\n' });
  const base = git(root, "rev-parse", "HEAD").trim();
  write(root, { "packages/icons/src/index.ts": 'import { id } from "@goat2/client";\nexport const icon = id;\n' });
  assert.equal(check(root, "--init").status, 0);
  const boot = check(root, "--changed", base);
  assert.equal(boot.status, 1, boot.out);
  assert.match(boot.out, /ADDED layer packages\/icons\/src\/index\.ts -> @goat2\/client \(its importer changed/u);
  assert.doesNotMatch(boot.out, /ADDED layer apps\/web/u);
});

test("--changed: dropping a kit prefix that still holds files loosens the config; adding a features folder does not", () => {
  const root = fixture();
  const base = git(root, "rev-parse", "HEAD").trim();
  const dropped = structuredClone(CONFIG);
  dropped.apps.mobile.kit = [];
  write(root, { "scripts/frontend-layers.json": JSON.stringify(dropped) });
  const loose = check(root, "--changed", base);
  assert.equal(loose.status, 1, loose.out);
  assert.match(loose.out, /^LOOSE app mobile kit lost src\/lib\/$/mu);

  const features = structuredClone(CONFIG) as typeof CONFIG & { apps: { web: { features?: string } } };
  features.apps.web.features = "src/features/";
  write(root, {
    "scripts/frontend-layers.json": JSON.stringify(features),
    "apps/web/src/features/search/index.ts": "export const search = 1;\n",
  });
  const stricter = check(root, "--changed", base);
  assert.equal(stricter.status, 0, stricter.out);
});

test("an app imported by its package name and a subpath resolves to the file, so the barrel rule still applies", () => {
  const root = fixture({
    "apps/mobile/src/features/chat/Chat.tsx": 'import { theme } from "@goat/mobile/src/lib/theme";\nimport { Home } from "@goat/mobile/src/features/home/Home";\nexport const Chat = [theme, Home];\n',
  });
  const { status, out } = check(root);
  assert.equal(status, 1, out);
  assert.match(out, /NEW {3}barrel apps\/mobile\/src\/features\/chat\/Chat\.tsx -> mobile:features\/home/u);
  assert.doesNotMatch(out, /lib\/theme/u);
});

test("--changed: renaming a feature folder carries the allowlist entries that point at it", () => {
  const root = fixture({ "apps/mobile/src/App.tsx": 'import { Home } from "./features/home/Home";\nexport const App = Home;\n' });
  assert.equal(check(root, "--init").status, 0);
  git(root, "add", "-A");
  git(root, "commit", "-q", "-m", "freeze");
  const base = git(root, "rev-parse", "HEAD").trim();
  git(root, "mv", "apps/mobile/src/features/home", "apps/mobile/src/features/start");
  write(root, { "apps/mobile/src/App.tsx": 'import { Home } from "./features/start/Home";\nexport const App = Home;\n' });
  allowlist(root, { "barrel apps/mobile/src/App.tsx -> mobile:features/start": 1 });
  const moved = check(root, "--changed", base);
  assert.equal(moved.status, 0, moved.out);
  allowlist(root, { "barrel apps/mobile/src/App.tsx -> mobile:features/start": 2 });
  const more = check(root, "--changed", base);
  assert.match(more.out, /ADDED barrel apps\/mobile\/src\/App\.tsx -> mobile:features\/start \(2 import sites, base allows 1\)/u);
});

test("--changed: a lifted file renamed out of the lifted packages loses its exemption", () => {
  const lifted = (files: Record<string, string[]>) => JSON.stringify({ files });
  const root = fixture({
    "packages/client/src/old.ts": "export const old = 1;\n",
    "scripts/lifted-v1-package-files.json": lifted({ "packages/client/": ["src/old.ts"] }),
  });
  const base = git(root, "rev-parse", "HEAD").trim();
  git(root, "mv", "packages/client/src/old.ts", "packages/icons/src/old.ts");
  write(root, { "scripts/lifted-v1-package-files.json": lifted({ "packages/client/": [], "packages/icons/": ["src/old.ts"] }) });
  const out = check(root, "--changed", base);
  assert.equal(out.status, 1, out.out);
  assert.match(out.out, /^GROWN scripts\/lifted-v1-package-files\.json: packages\/icons\/src\/old\.ts$/mu);
});

test("an app missing from the config is reported, and an app's own module package resolves into that app", () => {
  const root = fixture({
    "apps/extra/package.json": pkg("@goat2/extra"),
    "apps/extra/src/index.ts": "export const extra = 1;\n",
    "apps/mobile/modules/pen/package.json": pkg("@goat/mobile-pen"),
    "apps/mobile/modules/pen/index.ts": "export const pen = 1;\n",
    "packages/icons/src/index.ts": 'import { pen } from "@goat/mobile-pen";\nexport const icon = pen;\n',
  });
  const { status, out } = check(root);
  assert.equal(status, 1, out);
  assert.match(out, /^@goat2\/extra: workspace package without a layer/mu);
  assert.match(out, /NEW {3}layer packages\/icons\/src\/index\.ts -> mobile:shell/u);
});

test("--changed: moving one file between two features that both stay does not lend the old feature's allowlist budget", () => {
  const root = fixture({
    "apps/mobile/src/App.tsx": 'import { Home } from "./features/home/Home";\nexport const App = Home;\n',
    "apps/mobile/src/features/home/Extra.ts": "export const extra = 1;\n",
  });
  assert.equal(check(root, "--init").status, 0);
  git(root, "add", "-A");
  git(root, "commit", "-q", "-m", "freeze");
  const base = git(root, "rev-parse", "HEAD").trim();
  git(root, "mv", "apps/mobile/src/features/home/Extra.ts", "apps/mobile/src/features/chat/Extra.ts");
  write(root, { "apps/mobile/src/App.tsx": 'import { Home } from "./features/home/Home";\nimport { Chat } from "./features/chat/Chat";\nexport const App = [Home, Chat];\n' });
  allowlist(root, { "barrel apps/mobile/src/App.tsx -> mobile:features/home": 1, "barrel apps/mobile/src/App.tsx -> mobile:features/chat": 1 });
  const out = check(root, "--changed", base);
  assert.equal(out.status, 1, out.out);
  assert.match(out.out, /ADDED barrel apps\/mobile\/src\/App\.tsx -> mobile:features\/chat \(1 import sites, base allows 0\)/u);
});

test("--changed: splitting a feature folder in two lends neither half the old feature's allowlist budget", () => {
  const root = fixture({ "apps/mobile/src/App.tsx": 'import { Home } from "./features/home/Home";\nexport const App = Home;\n' });
  assert.equal(check(root, "--init").status, 0);
  git(root, "add", "-A");
  git(root, "commit", "-q", "-m", "freeze");
  const base = git(root, "rev-parse", "HEAD").trim();
  NodeFS.mkdirSync(NodePath.join(root, "apps/mobile/src/features/start"), { recursive: true });
  NodeFS.mkdirSync(NodePath.join(root, "apps/mobile/src/features/lobby"), { recursive: true });
  git(root, "mv", "apps/mobile/src/features/home/Home.tsx", "apps/mobile/src/features/start/Home.tsx");
  git(root, "mv", "apps/mobile/src/features/home/index.ts", "apps/mobile/src/features/lobby/index.ts");
  write(root, {
    "apps/mobile/src/features/start/index.ts": 'export { Home } from "./Home";\n',
    "apps/mobile/src/App.tsx": 'import { Home } from "./features/start/Home";\nexport const App = Home;\n',
  });
  allowlist(root, { "barrel apps/mobile/src/App.tsx -> mobile:features/start": 1 });
  const out = check(root, "--changed", base);
  assert.equal(out.status, 1, out.out);
  assert.match(out.out, /ADDED barrel apps\/mobile\/src\/App\.tsx -> mobile:features\/start \(1 import sites, base allows 0\)/u);
});

test("a specifier with a dollar sign is read", () => {
  const root = fixture({
    "packages/client/src/$x.ts": "export const x = 1;\n",
    "packages/icons/src/index.ts": 'import { x } from "@goat2/client/src/$x.ts";\nexport const icon = x;\n',
  });
  const { status, out } = check(root);
  assert.equal(status, 1, out);
  assert.match(out, /NEW {3}layer packages\/icons\/src\/index\.ts -> @goat2\/client/u);
});

test("--changed: android-expoview-layout-allowlist and react-compiler-bailouts only shrink and reject note mutation", () => {
  const ktFile = "apps/mobile/modules/feed/android/src/main/FeedView.kt";
  const root = fixture({
    [ktFile]: "class FeedView\n",
    "scripts/react-compiler-bailouts.json": JSON.stringify({ bailouts: { "apps/web/src/App.tsx#App": "P2 (try/finally): base" } }),
  });
  const base = git(root, "rev-parse", "HEAD").trim();

  // Bootstrap allowlist for an unchanged base file passes; adding a new/changed file fails.
  write(root, {
    "scripts/android-expoview-layout-allowlist.json": JSON.stringify({
      entries: [{ file: ktFile, className: "FeedView", reason: "base" }],
    }),
  });
  assert.equal(check(root, "--changed", base).status, 0);

  write(root, {
    "apps/mobile/modules/feed/android/src/main/NewView.kt": "class NewView\n",
    "scripts/android-expoview-layout-allowlist.json": JSON.stringify({
      entries: [
        { file: ktFile, className: "FeedView", reason: "base" },
        { file: "apps/mobile/modules/feed/android/src/main/NewView.kt", className: "NewView", reason: "new" },
      ],
    }),
  });
  const bootstrapFail = check(root, "--changed", base);
  assert.equal(bootstrapFail.status, 1, bootstrapFail.out);
  assert.match(bootstrapFail.out, /GROWN scripts\/android-expoview-layout-allowlist\.json: .*NewView\.kt#NewView/u);

  // Commit valid allowlist, then verify growing it or mutating a react-compiler-bailouts note fails.
  write(root, {
    "apps/mobile/modules/feed/android/src/main/NewView.kt": null,
    "scripts/android-expoview-layout-allowlist.json": JSON.stringify({
      entries: [{ file: ktFile, className: "FeedView", reason: "base" }],
    }),
  });
  git(root, "add", "-A");
  git(root, "commit", "-q", "-m", "add allowlist");
  const base2 = git(root, "rev-parse", "HEAD").trim();

  write(root, {
    "scripts/android-expoview-layout-allowlist.json": JSON.stringify({
      entries: [
        { file: ktFile, className: "FeedView", reason: "base" },
        { file: ktFile, className: "SecondView", reason: "added" },
      ],
    }),
    "scripts/react-compiler-bailouts.json": JSON.stringify({
      bailouts: { "apps/web/src/App.tsx#App": "P2 (try/finally, ref read/write in render): widened" },
    }),
  });
  const grown = check(root, "--changed", base2);
  assert.equal(grown.status, 1, grown.out);
  assert.match(grown.out, /GROWN scripts\/android-expoview-layout-allowlist\.json: .*#SecondView/u);
  assert.match(grown.out, /GROWN scripts\/react-compiler-bailouts\.json: apps\/web\/src\/App\.tsx#App \(reason note changed against base\)/u);
});
