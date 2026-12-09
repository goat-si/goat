import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { parseSync, traverse, type NodePath as BabelPath, type types as BabelTypes } from "@babel/core";
import { describe, expect, it } from "vite-plus/test";

/**
 * Hermes runtime guard (TestFlight 29945313: one module-load Intl.PluralRules froze iOS Release on the splash).
 *
 * Walks every module the app bundle can load from index.ts on iOS and Android, through the workspace packages it
 * imports (@goat2/*, @goat/*), and fails on APIs this React Native 0.88 + Hermes runtime does not provide.
 * Third-party node_modules are out of scope. Sources:
 * - Hermes Intl ships Collator, DateTimeFormat and NumberFormat only (meta/hermes doc/IntlAPIs.md, doc/Features.md);
 *   Array.fromAsync is unimplemented (doc/Features.md). Intl.Locale and Intl.DisplayNames exist only after
 *   src/i18n/intl-polyfills.ts runs, so other modules must not reach them at import time.
 * - React Native installs no structuredClone, URLPattern or crypto global, and its URL class has no static
 *   canParse/parse (react-native Libraries/Core/setUpXHR.js, Libraries/Blob/URL.js).
 *
 * A reference is allowed under typeof, in the branch an if / ?: / && opens after a typeof check of the same name, or
 * with a "hermes-safe: <reason>" comment on its line or the line above it. Code the bundle reaches but the phone never
 * runs is listed in NOT_RUN_ON_MOBILE with its reason.
 */

const MOBILE_ROOT = NodePath.resolve(__dirname, "..");
const WORKSPACE_ROOT = NodePath.resolve(MOBILE_ROOT, "../..");
const ENTRY = NodePath.join(MOBILE_ROOT, "index.ts");

const HERMES_MISSING_INTL = new Set([
  "PluralRules",
  "RelativeTimeFormat",
  "ListFormat",
  "Segmenter",
  "DurationFormat",
  "Locale",
  "DisplayNames",
]);
const MISSING_GLOBALS = new Set(["structuredClone", "URLPattern", "crypto"]);
const MISSING_STATICS: Readonly<Record<string, ReadonlySet<string>>> = {
  Array: new Set(["fromAsync"]),
  URL: new Set(["canParse", "parse"]),
};
const GLOBAL_OBJECTS = new Set(["globalThis", "global", "window", "self"]);

/** "<file> <api>" reached by the bundle but never run on the phone, with the reason. */
const NOT_RUN_ON_MOBILE: Readonly<Record<string, string>> = {
  "packages/v1/client-runtime/src/goat2/wire.ts crypto":
    "the fallback id generator; the phone always passes expo-crypto's randomUUID as newId (Goat2MachineIdentity, apps/mobile/src/connection/goat2Session.ts)",
  "packages/v1/source-control-github/src/shared/gitHubMedia.ts URL.parse":
    "gitHubLfsMediaUrl is called only by the host (packages/v1/source-control-github/src/server/gitHubMediaFetch.ts)",
};

const PLATFORM_EXTENSIONS = {
  ios: [".ios.ts", ".ios.tsx", ".native.ts", ".native.tsx", ".ts", ".tsx", ".js", ".jsx", ".mjs"],
  android: [".android.ts", ".android.tsx", ".native.ts", ".native.tsx", ".ts", ".tsx", ".js", ".jsx", ".mjs"],
} as const;
const CODE_FILE = /\.(?:[cm]?[jt]sx?)$/;
const HERMES_SAFE_MARKER = /hermes-safe:\s*\S/;

interface Offender {
  readonly line: number;
  readonly api: string;
}

function parse(source: string, filename: string): BabelTypes.File {
  const isTypeScript = /\.[cm]?tsx?$/.test(filename);
  const ast = parseSync(source, {
    babelrc: false,
    configFile: false,
    filename,
    sourceType: "module",
    parserOpts: { plugins: [isTypeScript ? "typescript" : "flow", ...(/\.[cm]?ts$/.test(filename) ? [] : ["jsx" as const])] },
  });
  if (ast === null || ast.type !== "File") throw new Error(`could not parse ${filename}`);
  return ast;
}

function isGlobal(path: BabelPath, name: string): boolean {
  return !path.scope.hasBinding(name, true);
}

function memberName(node: BabelTypes.MemberExpression | BabelTypes.OptionalMemberExpression): string | null {
  if (!node.computed && node.property.type === "Identifier") return node.property.name;
  if (node.property.type === "StringLiteral") return node.property.value;
  return null;
}

/** The global a value names (Intl, globalThis.Intl, ...) when no local binding shadows it; otherwise null. */
function globalObjectName(path: BabelPath): string | null {
  const node = path.node;
  if (node.type === "Identifier") return isGlobal(path, node.name) && !GLOBAL_OBJECTS.has(node.name) ? node.name : null;
  if (
    (node.type === "MemberExpression" || node.type === "OptionalMemberExpression") &&
    node.object.type === "Identifier" &&
    GLOBAL_OBJECTS.has(node.object.name) &&
    isGlobal(path, node.object.name)
  ) {
    return memberName(node);
  }
  return null;
}

function underTypeof(path: BabelPath): boolean {
  let current: BabelPath = path;
  while (current.parentPath) {
    const parent: BabelPath = current.parentPath;
    if (parent.isUnaryExpression({ operator: "typeof" })) return true;
    const isObjectOfMember = (parent.isMemberExpression() || parent.isOptionalMemberExpression()) && parent.node.object === current.node;
    if (!isObjectOfMember) return false;
    current = parent;
  }
  return false;
}

/** Names along a typeof operand: typeof globalThis.crypto?.randomUUID -> globalThis, crypto, randomUUID. */
function typeofOperandNames(node: BabelTypes.Node, out: Set<string>): void {
  if (node.type === "Identifier") out.add(node.name);
  else if (node.type === "MemberExpression" || node.type === "OptionalMemberExpression") {
    const name = memberName(node);
    if (name !== null) out.add(name);
    typeofOperandNames(node.object, out);
  }
}

function checksTypeofOf(node: BabelTypes.Node | null | undefined, name: string): boolean {
  if (node == null || typeof node !== "object") return false;
  if (node.type === "UnaryExpression" && node.operator === "typeof") {
    const names = new Set<string>();
    typeofOperandNames(node.argument, names);
    if (names.has(name)) return true;
  }
  for (const [key, value] of Object.entries(node)) {
    if (key === "loc" || key === "start" || key === "end" || key.endsWith("Comments")) continue;
    const children: ReadonlyArray<unknown> = Array.isArray(value) ? value : [value];
    for (const child of children) {
      if (child !== null && typeof child === "object" && "type" in child && checksTypeofOf(child as BabelTypes.Node, name)) return true;
    }
  }
  return false;
}

/** True inside the branch an if / ?: / && opens only after a typeof check of the API's own name. */
function insideTypeofGuard(path: BabelPath, name: string): boolean {
  let current: BabelPath = path;
  while (current.parentPath) {
    const parent: BabelPath = current.parentPath;
    const node = parent.node;
    if (
      (node.type === "IfStatement" && node.consequent === current.node && checksTypeofOf(node.test, name)) ||
      (node.type === "ConditionalExpression" && node.consequent === current.node && checksTypeofOf(node.test, name)) ||
      (node.type === "LogicalExpression" && node.operator === "&&" && node.right === current.node && checksTypeofOf(node.left, name))
    ) {
      return true;
    }
    current = parent;
  }
  return false;
}

/** Finds references to APIs Hermes or React Native lacks in one module's source. */
function scanHermesMissingApis(source: string, filename: string): ReadonlyArray<Offender> {
  const ast = parse(source, filename);
  const lines = source.split("\n");
  const offenders: Array<Offender> = [];
  const report = (path: BabelPath, api: string) => {
    if (underTypeof(path) || insideTypeofGuard(path, api.split(".").at(-1)!)) return;
    const line = path.node.loc?.start.line ?? 0;
    if (HERMES_SAFE_MARKER.test(lines[line - 1] ?? "") || HERMES_SAFE_MARKER.test(lines[line - 2] ?? "")) return;
    offenders.push({ line, api });
  };
  const visitMember = (path: BabelPath<BabelTypes.MemberExpression | BabelTypes.OptionalMemberExpression>) => {
    const property = memberName(path.node);
    if (property === null) return;
    const objectPath = path.get("object") as BabelPath;
    const owner = globalObjectName(objectPath);
    if (owner === "Intl" && HERMES_MISSING_INTL.has(property)) {
      report(path, `Intl.${property}`);
    } else if (owner !== null && MISSING_STATICS[owner]?.has(property)) {
      report(path, `${owner}.${property}`);
    } else if (
      MISSING_GLOBALS.has(property) &&
      objectPath.node.type === "Identifier" &&
      GLOBAL_OBJECTS.has(objectPath.node.name) &&
      isGlobal(path, objectPath.node.name)
    ) {
      report(path, property);
    }
  };
  traverse(ast, {
    MemberExpression: visitMember,
    OptionalMemberExpression: visitMember,
    VariableDeclarator(path) {
      const { id, init } = path.node;
      if (id.type !== "ObjectPattern" || init == null) return;
      if (globalObjectName(path.get("init") as BabelPath) !== "Intl") return;
      for (const property of id.properties) {
        if (property.type !== "ObjectProperty") continue;
        const key =
          property.key.type === "Identifier" ? property.key.name : property.key.type === "StringLiteral" ? property.key.value : null;
        if (key !== null && HERMES_MISSING_INTL.has(key)) report(path, `Intl.${key}`);
      }
    },
    Identifier(path) {
      const name = path.node.name;
      if (!MISSING_GLOBALS.has(name) || !path.isReferencedIdentifier() || !isGlobal(path, name)) return;
      if (path.parentPath.isTSQualifiedName() || path.parentPath.isTSTypeReference() || path.parentPath.isTSTypeQuery()) return;
      report(path, name);
    },
  });
  return offenders;
}

interface WorkspacePackage {
  readonly name: string;
  readonly dir: string;
  readonly exports: unknown;
  readonly main: string | undefined;
}

function workspacePackages(): ReadonlyArray<WorkspacePackage> {
  const out: Array<WorkspacePackage> = [];
  for (const group of ["apps", "packages", "packages/v1"]) {
    const groupDir = NodePath.join(WORKSPACE_ROOT, group);
    for (const entry of NodeFS.readdirSync(groupDir, { withFileTypes: true })) {
      const manifest = NodePath.join(groupDir, entry.name, "package.json");
      if (!entry.isDirectory() || !NodeFS.existsSync(manifest)) continue;
      const json = JSON.parse(NodeFS.readFileSync(manifest, "utf8")) as { name?: string; exports?: unknown; main?: string };
      if (json.name) out.push({ name: json.name, dir: NodePath.dirname(manifest), exports: json.exports, main: json.main });
    }
  }
  // Longest name first, so "@goat/provider-acp-registry" wins over "@goat/provider-acp".
  return out.sort((a, b) => b.name.length - a.name.length);
}

function pickCondition(target: unknown): string | null {
  if (typeof target === "string") return target;
  if (target === null || typeof target !== "object") return null;
  const conditions = target as Record<string, unknown>;
  for (const condition of ["react-native", "import", "default", "require", "types"]) {
    const picked = pickCondition(conditions[condition]);
    if (picked !== null) return picked;
  }
  return null;
}

function resolveExport(pkg: WorkspacePackage, subpath: string): string | null {
  if (pkg.exports === undefined) return subpath === "." ? (pkg.main ?? "./src/index.ts") : subpath;
  if (typeof pkg.exports === "string") return subpath === "." ? pkg.exports : null;
  const exportsMap = pkg.exports as Record<string, unknown>;
  if (!Object.keys(exportsMap).some((key) => key.startsWith("."))) return subpath === "." ? pickCondition(exportsMap) : null;
  if (subpath in exportsMap) return pickCondition(exportsMap[subpath]);
  for (const [key, value] of Object.entries(exportsMap)) {
    const star = key.indexOf("*");
    if (star < 0) continue;
    const prefix = key.slice(0, star);
    const suffix = key.slice(star + 1);
    if (subpath.startsWith(prefix) && subpath.endsWith(suffix) && subpath.length >= prefix.length + suffix.length) {
      return pickCondition(value)?.replace("*", subpath.slice(prefix.length, subpath.length - suffix.length)) ?? null;
    }
  }
  return null;
}

function resolveFile(base: string, extensions: ReadonlyArray<string>): string | null {
  const candidates = [base, base.replace(/\.[cm]?js$/, ".ts"), base.replace(/\.[cm]?js$/, ".tsx")];
  for (const ext of extensions) candidates.push(base + ext, NodePath.join(base, `index${ext}`));
  for (const candidate of candidates) {
    try {
      if (NodeFS.statSync(candidate).isFile()) return NodePath.resolve(candidate);
    } catch {}
  }
  return null;
}

/** Specifiers this module loads at runtime: value imports and re-exports, import() and require(). */
function runtimeImports(ast: BabelTypes.File): ReadonlyArray<string> {
  const specifiers: Array<string> = [];
  traverse(ast, {
    ImportDeclaration(path) {
      const node = path.node;
      if (node.importKind === "type" || node.importKind === "typeof") return;
      if (node.specifiers.length > 0 && node.specifiers.every((s) => s.type === "ImportSpecifier" && s.importKind === "type")) return;
      specifiers.push(node.source.value);
    },
    ExportNamedDeclaration(path) {
      const node = path.node;
      if (node.source == null || node.exportKind === "type") return;
      if (node.specifiers.length > 0 && node.specifiers.every((s) => s.type === "ExportSpecifier" && s.exportKind === "type")) return;
      specifiers.push(node.source.value);
    },
    ExportAllDeclaration(path) {
      if (path.node.exportKind !== "type") specifiers.push(path.node.source.value);
    },
    CallExpression(path) {
      const { callee, arguments: args } = path.node;
      const loads = callee.type === "Import" || (callee.type === "Identifier" && callee.name === "require" && isGlobal(path, "require"));
      if (loads && args[0]?.type === "StringLiteral") specifiers.push(args[0].value);
    },
  });
  return specifiers;
}

interface ShippedModules {
  readonly files: ReadonlySet<string>;
  readonly unresolved: ReadonlyArray<string>;
  readonly offenders: ReadonlyArray<string>;
}

function walkShippedModules(): ShippedModules {
  const packages = workspacePackages();
  const files = new Set<string>();
  const unresolved = new Set<string>();
  const offenders = new Set<string>();
  const parsed = new Map<string, BabelTypes.File>();
  for (const extensions of Object.values(PLATFORM_EXTENSIONS)) {
    const seen = new Set<string>();
    const queue = [ENTRY];
    while (queue.length > 0) {
      const file = queue.pop()!;
      if (seen.has(file)) continue;
      seen.add(file);
      files.add(file);
      let ast = parsed.get(file);
      if (ast === undefined) {
        const source = NodeFS.readFileSync(file, "utf8");
        ast = parse(source, file);
        parsed.set(file, ast);
        for (const offender of scanHermesMissingApis(source, file)) {
          offenders.add(`${NodePath.relative(WORKSPACE_ROOT, file)}:${offender.line} ${offender.api}`);
        }
      }
      for (const specifier of runtimeImports(ast)) {
        let target: string | null;
        if (specifier.startsWith(".")) {
          target = resolveFile(NodePath.resolve(NodePath.dirname(file), specifier), extensions);
        } else {
          const pkg = packages.find((candidate) => specifier === candidate.name || specifier.startsWith(`${candidate.name}/`));
          if (pkg === undefined) continue;
          const exported = resolveExport(pkg, specifier === pkg.name ? "." : `./${specifier.slice(pkg.name.length + 1)}`);
          target = exported === null ? null : resolveFile(NodePath.resolve(pkg.dir, exported), extensions);
        }
        if (target === null) unresolved.add(`${NodePath.relative(WORKSPACE_ROOT, file)} -> ${specifier}`);
        else if (CODE_FILE.test(target) && !target.endsWith(".d.ts")) queue.push(target);
      }
    }
  }
  return { files, unresolved: [...unresolved].sort(), offenders: [...offenders].sort() };
}

describe("Hermes-missing API scanner", () => {
  const scan = (source: string, filename = "probe.ts") => scanHermesMissingApis(source, filename).map((offender) => offender.api);

  it("flags direct, aliased and global-object references", () => {
    expect(scan("const rules = new Intl.PluralRules('en');")).toEqual(["Intl.PluralRules"]);
    expect(scan("const { Segmenter, NumberFormat } = Intl;")).toEqual(["Intl.Segmenter"]);
    expect(scan("const List = globalThis.Intl['ListFormat'];")).toEqual(["Intl.ListFormat"]);
    expect(scan("const copy = structuredClone({ a: 1 });")).toEqual(["structuredClone"]);
    expect(scan("const copy = globalThis.structuredClone(value);")).toEqual(["structuredClone"]);
    expect(scan("const id = crypto.randomUUID();")).toEqual(["crypto"]);
    expect(scan("const pattern = new URLPattern({ pathname: '/t/:id' });")).toEqual(["URLPattern"]);
    expect(scan("const ok = URL.canParse(input);")).toEqual(["URL.canParse"]);
    expect(scan("const all = await Array.fromAsync(stream);")).toEqual(["Array.fromAsync"]);
    expect(scan("export const f = () => <Text>{new Intl.RelativeTimeFormat('en').format(1, 'day')}</Text>;", "probe.tsx")).toEqual([
      "Intl.RelativeTimeFormat",
    ]);
  });

  it("allows what Hermes and React Native provide, local bindings, feature detection and marked lines", () => {
    expect(scan("new Intl.NumberFormat('en').format(1); new Intl.DateTimeFormat().resolvedOptions(); new Intl.Collator('en');")).toEqual([]);
    expect(scan("import * as Crypto from 'expo-crypto'; const id = Crypto.randomUUID();")).toEqual([]);
    expect(scan("import { crypto } from './crypto'; crypto.randomUUID();")).toEqual([]);
    expect(scan("function f(crypto: { randomUUID(): string }) { return crypto.randomUUID(); }")).toEqual([]);
    expect(scan("const has = typeof Intl.PluralRules === 'function'; const hasClone = typeof globalThis.structuredClone;")).toEqual([]);
    expect(scan("AbortSignal.timeout(1000); new URL('https://x').hostname; Promise.withResolvers();")).toEqual([]);
    expect(scan("// hermes-safe: polyfilled by @formatjs/intl-locale\nconst locale = new Intl.Locale('en');")).toEqual([]);
    expect(scan("type Rules = Intl.PluralRules; let c: Crypto;")).toEqual([]);
  });

  it("allows only the branch a typeof check of the same API opens", () => {
    expect(scan("if (typeof globalThis.crypto?.randomUUID === 'function') { id = globalThis.crypto.randomUUID(); }")).toEqual([]);
    expect(scan("const list = typeof Intl.ListFormat === 'function' ? new Intl.ListFormat('en') : null;")).toEqual([]);
    expect(scan("const ok = typeof URL.canParse === 'function' && URL.canParse(input);")).toEqual([]);
    expect(scan("if (typeof globalThis.crypto?.randomUUID === 'function') {} else { crypto.getRandomValues(bytes); }")).toEqual(["crypto"]);
    expect(scan("const list = typeof Intl.Collator === 'function' ? new Intl.ListFormat('en') : null;")).toEqual(["Intl.ListFormat"]);
  });
});

describe("modules the mobile bundle can load", { timeout: 120_000 }, () => {
  it("reach the app and the shared client packages it imports, and never use an API Hermes or React Native lacks", () => {
    const shipped = walkShippedModules();
    const relative = [...shipped.files].map((file) => NodePath.relative(WORKSPACE_ROOT, file));
    expect(relative).toContain("apps/mobile/src/App.tsx");
    expect(relative).toContain("apps/mobile/src/i18n/safeGT.ts");
    expect(relative.some((file) => file.startsWith("packages/goat2-client/src/"))).toBe(true);
    expect(relative.some((file) => file.startsWith("packages/v1/client-runtime/src/"))).toBe(true);
    expect(shipped.unresolved).toEqual([]);
    const notRun = (offender: string) => offender.replace(/:\d+ /, " ") in NOT_RUN_ON_MOBILE;
    expect(shipped.offenders.filter((offender) => !notRun(offender))).toEqual([]);
    // A NOT_RUN_ON_MOBILE entry that no longer matches anything is stale and must be removed.
    const matched = new Set(shipped.offenders.filter(notRun).map((offender) => offender.replace(/:\d+ /, " ")));
    expect(Object.keys(NOT_RUN_ON_MOBILE).filter((key) => !matched.has(key))).toEqual([]);
  });
});
