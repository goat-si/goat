// Counts the modules a Metro export initializes at startup, from the bundle's own module table.
// Usage: node scripts/measure-startup-modules.mts <js-export-dir> [--hbc <hermes-export-dir>] [--json <out>] [--why <path-part>] [--root <path-part>]...
// --root adds the module whose source contains <path-part> as another start, e.g. --root apps/mobile/src/App.tsx
// for the app root index.ts loads right after the first frame (src/startupModuleGraph.test.ts starts from both).
// Make <js-export-dir> with: expo export --platform ios --no-bytecode --no-minify --source-maps --output-dir <dir>
// A dependency counts as startup work when its require runs in the module factory body (or in a
// function invoked right there); requires inside other functions, getters and import() run later.
// Startup modules are every module reachable that way from the bundle's __r(...) entries.
// It is a static approximation: a require inside a named function that module code calls at once
// counts as deferred, and one in an untaken top-level branch counts as startup work.
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";

interface AstNode {
  readonly type: string;
  readonly [field: string]: unknown;
}
interface AstPath {
  readonly node: AstNode;
  readonly parentPath: AstPath | null;
}
const mobileRoot = NodePath.resolve(import.meta.dirname, "..");
const workspaceRoot = NodePath.resolve(mobileRoot, "../..");
const babel = NodeModule.createRequire(NodePath.join(mobileRoot, "package.json"))(
  "@babel/core",
) as {
  parseSync(code: string, options: Record<string, unknown>): AstNode | null;
  traverse(ast: AstNode, visitors: Record<string, (path: AstPath) => void>): void;
};

export interface BundleModule {
  readonly id: number;
  readonly source: string;
  readonly bytes: number;
  readonly eagerDeps: ReadonlyArray<number>;
  readonly lazyDeps: ReadonlyArray<number>;
}

// Dependency lists hold null for optional modules Metro did not resolve; positions must be kept.
const MODULE_END = /\},(\d+),\[((?:\d+|null|,)*)\](?:,"[^"]*")?\);$/;
const ENTRY = /^__r\((\d+)\);$/;
const FUNCTION_TYPES = new Set([
  "FunctionExpression",
  "ArrowFunctionExpression",
  "FunctionDeclaration",
  "ObjectMethod",
  "ClassMethod",
  "ClassPrivateMethod",
]);
/** Source file of each module, from an indexed source map's per-module sections (keyed by 0-based line). */
export function sectionSources(map: {
  readonly sections?: ReadonlyArray<SourceMapSection>;
}): Map<number, string> {
  if (map.sections === undefined)
    throw new Error("expected an indexed source map with sections (export with --no-minify)");
  return new Map(
    map.sections.flatMap((section) => {
      const source = section.map.sources?.[0];
      return source === undefined ? [] : [[section.offset.line, source] as const];
    }),
  );
}

interface SourceMapSection {
  readonly offset: { readonly line: number };
  readonly map: { readonly sources?: ReadonlyArray<string> };
}

function isNode(value: unknown): value is AstNode {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as { type?: unknown }).type === "string"
  );
}

/** True when the call runs while the module factory itself runs. */
function runsAtInit(path: AstPath, factory: AstNode): boolean {
  for (let current = path.parentPath; current !== null; current = current.parentPath) {
    const node = current.node;
    if (node === factory) return true;
    if (!FUNCTION_TYPES.has(node.type)) continue;
    const parent = current.parentPath?.node;
    if (parent?.type !== "CallExpression" || parent.callee !== node) return false;
  }
  return false;
}

function classifyDeps(body: string, deps: ReadonlyArray<number | undefined>) {
  const ast = babel.parseSync(body, {
    babelrc: false,
    configFile: false,
    sourceType: "script",
    parserOpts: { plugins: [] },
  });
  if (ast === null) throw new Error("could not parse a module factory");
  let factory: AstNode | null = null;
  let requireNames = new Set<string>();
  let mapName = "";
  const eager = new Set<number>();
  const lazy = new Set<number>();
  babel.traverse(ast, {
    FunctionExpression(path) {
      if (factory !== null) return;
      factory = path.node;
      const params = (path.node.params as ReadonlyArray<AstNode>).map((param) =>
        String(param.name ?? ""),
      );
      requireNames = new Set(
        [params[1], params[2], params[3]].filter((name): name is string => !!name),
      );
      mapName = params[6] ?? "";
    },
    CallExpression(path) {
      const callee = path.node.callee;
      if (!isNode(callee) || callee.type !== "Identifier" || !requireNames.has(String(callee.name)))
        return;
      const arg = (path.node.arguments as ReadonlyArray<unknown>)[0];
      if (!isNode(arg) || arg.type !== "MemberExpression" || !isNode(arg.object)) return;
      if (
        arg.object.name !== mapName ||
        !isNode(arg.property) ||
        arg.property.type !== "NumericLiteral"
      )
        return;
      const dep = deps[Number(arg.property.value)];
      if (dep === undefined || factory === null) return;
      (runsAtInit(path, factory) ? eager : lazy).add(dep);
    },
  });
  return { eagerDeps: [...eager], lazyDeps: [...lazy].filter((dep) => !eager.has(dep)) };
}

function normalizeSource(source: string): string {
  // Metro names sources from the server root (the workspace): "/apps/mobile/src/App.tsx".
  const relative = source.startsWith(workspaceRoot)
    ? NodePath.relative(workspaceRoot, source)
    : source.replace(/^\//, "");
  const pnpm = /node_modules\/\.pnpm\/[^/]+\/node_modules\/(.+)$/.exec(relative);
  return pnpm?.[1] !== undefined ? "node_modules/" + pnpm[1] : relative;
}

/** Splits an unminified Metro bundle into modules and classifies each dependency. */
export function readBundle(code: string, sourceByLine: ReadonlyMap<number, string>) {
  // Each factory ends on a line of its own ("},12,[3,null]);"), or on its first line when empty.
  const lines = code.split("\n");
  const modules = new Map<number, BundleModule>();
  const entries: Array<number> = [];
  let start = -1;
  lines.forEach((line, index) => {
    if (start < 0) {
      const entry = ENTRY.exec(line);
      if (entry !== null) entries.push(Number(entry[1]));
      if (line.startsWith("__d(function")) start = index;
    }
    const end =
      start < 0 || (start !== index && !line.startsWith("},")) ? null : MODULE_END.exec(line);
    if (end === null) return;
    const id = Number(end[1]);
    const deps = (end[2] ?? "")
      .split(",")
      .filter((dep) => dep !== "")
      .map((dep) => (dep === "null" ? undefined : Number(dep)));
    const head = start === index ? [line.slice(0, end.index)] : lines.slice(start, index);
    const body = head.join("\n").replace(/^__d\(/, "(") + "\n})";
    const source = normalizeSource(sourceByLine.get(start) ?? "<unmapped " + String(id) + ">");
    modules.set(id, { id, source, bytes: Buffer.byteLength(body), ...classifyDeps(body, deps) });
    start = -1;
  });
  return { modules, entries };
}

/** Modules startup initializes, each with the module that first pulled it in. */
export function startupClosure(
  modules: ReadonlyMap<number, BundleModule>,
  entries: ReadonlyArray<number>,
) {
  const parent = new Map<number, number | null>(entries.map((entry) => [entry, null]));
  const queue = [...entries];
  for (let at = 0; at < queue.length; at++) {
    const id = queue[at];
    for (const dep of id === undefined ? [] : (modules.get(id)?.eagerDeps ?? [])) {
      if (parent.has(dep)) continue;
      parent.set(dep, id ?? null);
      queue.push(dep);
    }
  }
  return parent;
}

const area = (source: string) => {
  if (source.startsWith("apps/mobile/")) return "apps/mobile";
  if (source.startsWith("packages/")) return source.split("/").slice(0, 2).join("/");
  const pkg = /^node_modules\/((?:@[^/]+\/)?[^/]+)/.exec(source);
  return pkg?.[1] ?? "other";
};

function bundleFile(dir: string, extension: string): string {
  const folder = NodePath.join(dir, "_expo/static/js/ios");
  const name = NodeFS.readdirSync(folder).find((file) => file.endsWith(extension));
  if (name === undefined) throw new Error("no " + extension + " bundle in " + folder);
  return NodePath.join(folder, name);
}

function main(argv: ReadonlyArray<string>) {
  const option = (flag: string) => {
    const at = argv.indexOf(flag);
    return at >= 0 ? argv[at + 1] : undefined;
  };
  const jsDir = argv[0];
  if (jsDir === undefined || jsDir.startsWith("--")) {
    throw new Error(
      "usage: measure-startup-modules.mts <js-export-dir> [--hbc <dir>] [--json <out>] [--why <path-part>] [--root <path-part>]...",
    );
  }
  const jsFile = bundleFile(jsDir, ".js");
  const map = JSON.parse(NodeFS.readFileSync(jsFile + ".map", "utf8")) as {
    readonly sections?: ReadonlyArray<SourceMapSection>;
  };
  const bundle = readBundle(NodeFS.readFileSync(jsFile, "utf8"), sectionSources(map));
  const roots = argv.flatMap((arg, at) => {
    if (arg !== "--root") return [];
    const part = argv[at + 1];
    const root =
      part === undefined
        ? undefined
        : [...bundle.modules.values()].find((module) => module.source.includes(part));
    if (root === undefined) throw new Error("--root matches no module: " + String(part));
    return [root.id];
  });
  const startup = startupClosure(bundle.modules, [...bundle.entries, ...roots]);
  const startupModules = [...startup.keys()].flatMap((id) => bundle.modules.get(id) ?? []);
  const byArea = new Map<string, { modules: number; bytes: number }>();
  for (const module of startupModules) {
    const entry = byArea.get(area(module.source)) ?? { modules: 0, bytes: 0 };
    byArea.set(area(module.source), {
      modules: entry.modules + 1,
      bytes: entry.bytes + module.bytes,
    });
  }
  const hbcDir = option("--hbc");
  const hbcFile = hbcDir === undefined ? null : bundleFile(hbcDir, ".hbc");
  const report = {
    jsBundleBytes: NodeFS.statSync(jsFile).size,
    hermesBundleBytes: hbcFile === null ? null : NodeFS.statSync(hbcFile).size,
    bundleModules: bundle.modules.size,
    startupModules: startupModules.length,
    startupModuleBytes: startupModules.reduce((sum, module) => sum + module.bytes, 0),
    deferredModules: bundle.modules.size - startupModules.length,
    startupByArea: Object.fromEntries([...byArea].sort((a, b) => b[1].bytes - a[1].bytes)),
    startupMobileSources: startupModules
      .map((module) => module.source)
      .filter((source) => source.startsWith("apps/mobile/"))
      .sort(),
  };
  const jsonOut = option("--json");
  if (jsonOut !== undefined) NodeFS.writeFileSync(jsonOut, JSON.stringify(report, null, 2) + "\n");
  const { startupByArea, startupMobileSources, ...totals } = report;
  const topAreas = Object.entries(startupByArea).slice(0, 12);
  console.log(
    JSON.stringify(
      { ...totals, startupMobileModules: startupMobileSources.length, topAreas },
      null,
      2,
    ),
  );
  const why = option("--why");
  if (why === undefined) return;
  const target = startupModules.find((module) => module.source.includes(why));
  if (target === undefined) {
    console.log("not loaded at startup: " + why);
    return;
  }
  const chain: Array<string> = [];
  for (
    let id: number | null | undefined = target.id;
    id !== null && id !== undefined;
    id = startup.get(id)
  ) {
    chain.push(bundle.modules.get(id)?.source ?? String(id));
  }
  console.log(chain.reverse().join("\n  -> "));
}

if (import.meta.main) main(process.argv.slice(2));
