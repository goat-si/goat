import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

/**
 * Hermes runtime guard (TestFlight 29945313: one module-load Intl.PluralRules froze iOS Release on the splash).
 *
 * Walks every module the app bundle can load from index.ts on iOS and Android, through the workspace packages it
 * imports (@goat2/*, @goat/*), and fails on APIs this React Native 0.88 + Hermes runtime does not provide.
 * Third-party node_modules are out of scope. Sources:
 * - Hermes Intl ships Collator, DateTimeFormat and NumberFormat only (meta/hermes doc/IntlAPIs.md, doc/Features.md);
 *   Array.fromAsync is unimplemented (doc/Features.md). Intl.Locale and Intl.DisplayNames exist only after
 *   src/i18n/intl-polyfills.ts runs (it installs each @formatjs polyfill only where the runtime lacks the API), so other
 *   modules must not reach them at import time.
 * - React Native installs no structuredClone, URLPattern or crypto global, and its URL class has no static
 *   canParse/parse (react-native Libraries/Core/setUpXHR.js, Libraries/Blob/URL.js).
 *
 * A reference is allowed under typeof, in the branch an if / ?: / && opens after a typeof check of the same name, or
 * with a "hermes-safe: <reason>" comment on its line or the line above it. Uses checked by hand (never run on the phone,
 * or feature-detected in a shape the scanner cannot follow) are listed in CHECKED_SAFE with the reason.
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

/** "<file> <api>" checked by hand, with the reason. */
const CHECKED_SAFE: Readonly<Record<string, string>> = {
  "apps/mobile/src/features/goat-bot/goatBotAvatarPicture.ts Intl.Segmenter":
    "read through a cast and constructed only when present (Constructor ? new Constructor(...) : null)",
  "packages/goat2-client/src/liveTranscript/normalize.ts Intl.Segmenter":
    "graphemePrefix returns its word-boundary fallback first when Intl or Intl.Segmenter is missing (typeof Intl === \"undefined\" || !Intl.Segmenter)",
  "packages/client-runtime/src/goat2/wire.ts crypto":
    "the fallback id generator; the phone always passes expo-crypto's randomUUID as newId (Goat2MachineIdentity, apps/mobile/src/connection/goat2Session.ts)",
};

// Metro's order: each platform suffix (platform, native, none) over every source extension.
const SOURCE_EXTENSIONS = [".ts", ".tsx", ".mjs", ".js", ".jsx", ".cjs"];
const platformExtensions = (platform: string) =>
  [`.${platform}`, ".native", ""].flatMap((suffix) => SOURCE_EXTENSIONS.map((ext) => suffix + ext));
const PLATFORM_EXTENSIONS = { ios: platformExtensions("ios"), android: platformExtensions("android") } as const;
const CODE_FILE = /\.(?:[cm]?[jt]sx?)$/;
const HERMES_SAFE_MARKER = /hermes-safe:\s*\S/;

/** The slice of a Babel AST node and path this guard reads (apps/mobile has no @babel/core types). */
interface AstNode {
  readonly type: string;
  readonly loc?: { readonly start: { readonly line: number } } | null;
  readonly [field: string]: unknown;
}
interface AstPath {
  readonly node: AstNode;
  readonly parentPath: AstPath | null;
  readonly scope: { hasBinding(name: string, noGlobals?: boolean): boolean };
  get(key: string): AstPath;
  isReferencedIdentifier(): boolean;
}
const babel = NodeModule.createRequire(NodePath.join(MOBILE_ROOT, "package.json"))("@babel/core") as {
  parseSync(code: string, options: Record<string, unknown>): AstNode | null;
  traverse(ast: AstNode, visitors: Record<string, (path: AstPath) => void>): void;
};

function isNode(value: unknown): value is AstNode {
  return typeof value === "object" && value !== null && typeof (value as { type?: unknown }).type === "string";
}
function child(node: AstNode | null | undefined, key: string): AstNode | null {
  const value = node?.[key];
  return isNode(value) ? value : null;
}
function children(node: AstNode, key: string): ReadonlyArray<AstNode> {
  const value = node[key];
  return Array.isArray(value) ? value.filter(isNode) : [];
}
function stringField(node: AstNode | null | undefined, key: string): string | null {
  const value = node?.[key];
  return typeof value === "string" ? value : null;
}
const identifierName = (node: AstNode | null | undefined) => (node?.type === "Identifier" ? stringField(node, "name") : null);
const isMember = (node: AstNode | null | undefined) => node?.type === "MemberExpression" || node?.type === "OptionalMemberExpression";

/** Wrappers that change a value's type, not the value: (Intl as any), Intl!, (Intl satisfies object), (Intl). */
const VALUE_WRAPPERS = new Set(["TSAsExpression", "TSSatisfiesExpression", "TSNonNullExpression", "TSTypeAssertion", "TypeCastExpression", "ParenthesizedExpression"]);
function unwrapPath(path: AstPath): AstPath {
  let current = path;
  while (VALUE_WRAPPERS.has(current.node.type)) current = current.get("expression");
  return current;
}
function unwrapNode(node: AstNode | null): AstNode | null {
  let current = node;
  while (current !== null && VALUE_WRAPPERS.has(current.type)) current = child(current, "expression");
  return current;
}

interface Offender {
  readonly line: number;
  readonly api: string;
}

function parse(source: string, filename: string): AstNode {
  const isTypeScript = /\.[cm]?tsx?$/.test(filename);
  const ast = babel.parseSync(source, {
    babelrc: false,
    configFile: false,
    filename,
    sourceType: "module",
    parserOpts: { plugins: [isTypeScript ? "typescript" : "flow", ...(/\.[cm]?ts$/.test(filename) ? [] : ["jsx"])] },
  });
  if (ast === null || ast.type !== "File") throw new Error(`could not parse ${filename}`);
  return ast;
}

function isGlobal(path: AstPath, name: string): boolean {
  return !path.scope.hasBinding(name, true);
}

function memberName(node: AstNode): string | null {
  const property = child(node, "property");
  if (node.computed !== true && property?.type === "Identifier") return stringField(property, "name");
  if (property?.type === "StringLiteral") return stringField(property, "value");
  return null;
}

/** The global a value names (Intl, globalThis.Intl, ...) when no local binding shadows it; otherwise null. */
function globalObjectName(path: AstPath): string | null {
  const unwrapped = unwrapPath(path);
  const node = unwrapped.node;
  const name = identifierName(node);
  if (name !== null) return isGlobal(unwrapped, name) && !GLOBAL_OBJECTS.has(name) ? name : null;
  const objectName = isMember(node) ? identifierName(unwrapNode(child(node, "object"))) : null;
  return objectName !== null && GLOBAL_OBJECTS.has(objectName) && isGlobal(unwrapped, objectName) ? memberName(node) : null;
}

function underTypeof(path: AstPath): boolean {
  let current = path;
  while (current.parentPath) {
    const parent = current.parentPath;
    if (parent.node.type === "UnaryExpression" && parent.node.operator === "typeof") return true;
    if (!isMember(parent.node) || parent.node.object !== current.node) return false;
    current = parent;
  }
  return false;
}

/** Names along a typeof operand: typeof globalThis.crypto?.randomUUID -> globalThis, crypto, randomUUID. */
function typeofOperandNames(node: AstNode | null, out: Set<string>): void {
  const value = unwrapNode(node);
  const name = identifierName(value);
  if (name !== null) out.add(name);
  else if (value !== null && isMember(value)) {
    const property = memberName(value);
    if (property !== null) out.add(property);
    typeofOperandNames(child(value, "object"), out);
  }
}

/** True when node holds a typeof check naming every segment of the API (Intl and ListFormat for Intl.ListFormat). */
function checksTypeofOf(node: AstNode | null, segments: ReadonlyArray<string>): boolean {
  if (node === null) return false;
  if (node.type === "UnaryExpression" && node.operator === "typeof") {
    const names = new Set<string>();
    typeofOperandNames(child(node, "argument"), names);
    if (segments.every((segment) => names.has(segment))) return true;
  }
  for (const [key, value] of Object.entries(node)) {
    if (key === "loc" || key.endsWith("Comments")) continue;
    for (const item of Array.isArray(value) ? value : [value]) {
      if (isNode(item) && checksTypeofOf(item, segments)) return true;
    }
  }
  return false;
}

/** True inside the branch an if / ?: / && opens only after a typeof check of the API itself. */
function insideTypeofGuard(path: AstPath, segments: ReadonlyArray<string>): boolean {
  let current = path;
  while (current.parentPath) {
    const parent = current.parentPath;
    const node = parent.node;
    const guarded =
      ((node.type === "IfStatement" || node.type === "ConditionalExpression") &&
        node.consequent === current.node &&
        checksTypeofOf(child(node, "test"), segments)) ||
      (node.type === "LogicalExpression" && node.operator === "&&" && node.right === current.node && checksTypeofOf(child(node, "left"), segments));
    if (guarded) return true;
    current = parent;
  }
  return false;
}

/** Finds references to APIs Hermes or React Native lacks in one module's source. */
function scanHermesMissingApis(source: string, filename: string): ReadonlyArray<Offender> {
  const ast = parse(source, filename);
  const lines = source.split("\n");
  const offenders: Array<Offender> = [];
  const report = (path: AstPath, api: string) => {
    if (underTypeof(path) || insideTypeofGuard(path, api.split("."))) return;
    const line = path.node.loc?.start.line ?? 0;
    if (HERMES_SAFE_MARKER.test(lines[line - 1] ?? "") || HERMES_SAFE_MARKER.test(lines[line - 2] ?? "")) return;
    offenders.push({ line, api });
  };
  const visitMember = (path: AstPath) => {
    const property = memberName(path.node);
    if (property === null) return;
    const objectPath = unwrapPath(path.get("object"));
    const owner = globalObjectName(objectPath);
    const objectName = identifierName(objectPath.node);
    if (owner === "Intl" && HERMES_MISSING_INTL.has(property)) {
      report(path, `Intl.${property}`);
    } else if (owner !== null && MISSING_STATICS[owner]?.has(property)) {
      report(path, `${owner}.${property}`);
    } else if (MISSING_GLOBALS.has(property) && objectName !== null && GLOBAL_OBJECTS.has(objectName) && isGlobal(path, objectName)) {
      report(path, property);
    }
  };
  babel.traverse(ast, {
    MemberExpression: visitMember,
    OptionalMemberExpression: visitMember,
    VariableDeclarator(path) {
      const id = child(path.node, "id");
      if (id?.type !== "ObjectPattern" || child(path.node, "init") === null) return;
      if (globalObjectName(path.get("init")) !== "Intl") return;
      for (const property of children(id, "properties")) {
        if (property.type !== "ObjectProperty") continue;
        const key = child(property, "key");
        const name = identifierName(key) ?? (key?.type === "StringLiteral" ? stringField(key, "value") : null);
        if (name !== null && HERMES_MISSING_INTL.has(name)) report(path, `Intl.${name}`);
      }
    },
    Identifier(path) {
      const name = identifierName(path.node);
      if (name === null || !MISSING_GLOBALS.has(name) || !path.isReferencedIdentifier() || !isGlobal(path, name)) return;
      const parentType = path.parentPath?.node.type;
      if (parentType === "TSQualifiedName" || parentType === "TSTypeReference" || parentType === "TSTypeQuery") return;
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
  // apps/mobile/modules holds the app's local Expo modules (@goat/mobile-pen-native, ...).
  for (const group of ["apps", "apps/mobile/modules", "packages"]) {
    const groupDir = NodePath.join(WORKSPACE_ROOT, group);
    for (const entry of NodeFS.readdirSync(groupDir, { withFileTypes: true })) {
      const manifest = NodePath.join(groupDir, entry.name, "package.json");
      if (!entry.isDirectory() || !NodeFS.existsSync(manifest)) continue;
      const json = JSON.parse(NodeFS.readFileSync(manifest, "utf8")) as { name?: string; exports?: unknown; main?: string };
      if (json.name) out.push({ name: json.name, dir: NodePath.dirname(manifest), exports: json.exports, main: json.main });
    }
  }
  // Longest names first, so a longer workspace package wins over a matching prefix.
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
  if (pkg.exports === undefined) return subpath === "." ? (pkg.main ?? "./index") : subpath;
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
function runtimeImports(ast: AstNode): ReadonlyArray<string> {
  const specifiers: Array<string> = [];
  const onlyTypes = (node: AstNode, specifierType: string, kindField: string) => {
    const list = children(node, "specifiers");
    return list.length > 0 && list.every((specifier) => specifier.type === specifierType && specifier[kindField] === "type");
  };
  const push = (node: AstNode | null) => {
    const value = node?.type === "StringLiteral" ? stringField(node, "value") : null;
    if (value !== null) specifiers.push(value);
  };
  babel.traverse(ast, {
    ImportDeclaration(path) {
      const node = path.node;
      if (node.importKind === "type" || node.importKind === "typeof" || onlyTypes(node, "ImportSpecifier", "importKind")) return;
      push(child(node, "source"));
    },
    ExportNamedDeclaration(path) {
      const node = path.node;
      if (node.exportKind === "type" || onlyTypes(node, "ExportSpecifier", "exportKind")) return;
      push(child(node, "source"));
    },
    ExportAllDeclaration(path) {
      if (path.node.exportKind !== "type") push(child(path.node, "source"));
    },
    CallExpression(path) {
      const callee = child(path.node, "callee");
      const loads = callee?.type === "Import" || (identifierName(callee) === "require" && isGlobal(path, "require"));
      if (loads) push(children(path.node, "arguments")[0] ?? null);
    },
  });
  return specifiers;
}

/**
 * Lines that load react-native with a dynamic import(). Metro turns it into an interop wildcard that reads every
 * react-native export, and the deprecated PushNotificationIOS getter throws (new NativeEventEmitter() without its
 * native module) inside Metro's guarded module load, which reports it as a fatal error: composer Take Photo closed
 * the Release app this way (TestFlight 29947809, 29950872). Import react-native statically.
 */
function dynamicReactNativeImports(ast: AstNode): ReadonlyArray<number> {
  const lines: Array<number> = [];
  babel.traverse(ast, {
    CallExpression(path) {
      const argument = children(path.node, "arguments")[0] ?? null;
      if (child(path.node, "callee")?.type === "Import" && stringField(argument, "value") === "react-native") {
        lines.push((path.node.loc as { start: { line: number } } | undefined)?.start.line ?? 0);
      }
    },
  });
  return lines;
}

interface ShippedModules {
  readonly files: ReadonlySet<string>;
  readonly unresolved: ReadonlyArray<string>;
  readonly offenders: ReadonlyArray<string>;
  readonly dynamicReactNative: ReadonlyArray<string>;
}

function walkShippedModules(): ShippedModules {
  const packages = workspacePackages();
  const files = new Set<string>();
  const unresolved = new Set<string>();
  const offenders = new Set<string>();
  const dynamicReactNative = new Set<string>();
  const parsed = new Map<string, AstNode>();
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
        for (const line of dynamicReactNativeImports(ast)) {
          dynamicReactNative.add(`${NodePath.relative(WORKSPACE_ROOT, file)}:${line}`);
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
  return {
    files,
    unresolved: [...unresolved].sort(),
    offenders: [...offenders].sort(),
    dynamicReactNative: [...dynamicReactNative].sort(),
  };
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
    expect(scan("const rules = new (Intl as any).PluralRules('en');")).toEqual(["Intl.PluralRules"]);
    expect(scan("const segmenter = new Intl!.Segmenter('en'); const rules = Intl?.PluralRules;")).toEqual(["Intl.Segmenter", "Intl.PluralRules"]);
    expect(scan("const copy = (globalThis as any).structuredClone(value);")).toEqual(["structuredClone"]);
    expect(scan("const { ListFormat } = Intl as typeof Intl;")).toEqual(["Intl.ListFormat"]);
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
    expect(scan("const list = typeof polyfill.ListFormat === 'function' ? new Intl.ListFormat('en') : null;")).toEqual(["Intl.ListFormat"]);
    expect(scan("const list = typeof globalThis.Intl?.ListFormat === 'function' ? new Intl.ListFormat('en') : null;")).toEqual([]);
  });
});

describe("modules the mobile bundle can load", { timeout: 120_000 }, () => {
  it("finds a dynamic import of react-native and ignores static and type-only uses", () => {
    const lines = (source: string) => dynamicReactNativeImports(parse(source, "probe.ts"));
    expect(lines('async function f() {\n  const { Platform } = await import("react-native");\n}')).toEqual([2]);
    expect(lines('import { Platform } from "react-native"; type C = import("react-native").ColorValue;')).toEqual([]);
    expect(lines('const m = await import("expo-device");')).toEqual([]);
  });

  it("reach the app and the shared client packages it imports, and never use an API Hermes or React Native lacks", () => {
    const shipped = walkShippedModules();
    const relative = [...shipped.files].map((file) => NodePath.relative(WORKSPACE_ROOT, file));
    expect(relative).toContain("apps/mobile/src/App.tsx");
    expect(relative).toContain("apps/mobile/src/i18n/safeGT.ts");
    // Mobile Pen L3-A: the shipped bundle never reaches the Go-linked package (L3-B deletes it).
    expect(relative.filter((file) => file.startsWith("apps/mobile/modules/goat-pen/"))).toEqual([]);
    expect(relative.some((file) => file.startsWith("packages/goat2-client/src/"))).toBe(true);
    expect(relative.some((file) => file.startsWith("packages/client-runtime/src/"))).toBe(true);
    expect(shipped.unresolved).toEqual([]);
    // A dynamic import("react-native") closes the Release app; see dynamicReactNativeImports.
    expect(shipped.dynamicReactNative).toEqual([]);
    const checked = (offender: string) => offender.replace(/:\d+ /, " ") in CHECKED_SAFE;
    expect(shipped.offenders.filter((offender) => !checked(offender))).toEqual([]);
    // A CHECKED_SAFE entry that no longer matches anything is stale and must be removed.
    const matched = new Set(shipped.offenders.filter(checked).map((offender) => offender.replace(/:\d+ /, " ")));
    expect(Object.keys(CHECKED_SAFE).filter((key) => !matched.has(key))).toEqual([]);
  });
});
