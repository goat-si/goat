// Import-graph half of the unwired-seam audit: TypeScript the product ships but no shipped entry point reaches.
//
// A name search calls code used when any file mentions the name, so it misses the usual shadow replacement: a new
// component only its tests import, the old one it was meant to replace, or a group of dead modules that import each other.
// This follows real imports instead, one top-level declaration at a time, from SHIPPED_ENTRIES and the build scripts.
// Test files are never read, so an import from a test proves nothing.
//
// Lenient on purpose, so a report is never a guess: an identifier counts as a use wherever it stands in a live
// declaration, statements a reached module runs when it loads are live (an unread const that calls something too), and a
// dynamic import whose names cannot be read keeps every export. Types, ambient declarations, test support and wire contracts
// are not reported.
import ts from "typescript";

import { GENERATED_PATTERN, IGNORED_DIRS_PATTERN, isTestCode, scriptKindFor } from "./ratchet-source.ts";

export interface ModuleRepo {
  readonly files: readonly string[];
  read(file: string): string | undefined;
}

/** What each shipped program starts from. A new window, preload, worker process or extension page is added here. */
export const SHIPPED_ENTRIES: readonly string[] = [
  "apps/web/src/main.tsx",
  "apps/desktop/src/main.ts",
  "apps/desktop/src/preload.cts",
  "apps/desktop/src/mac-permission-preload.cts",
  "apps/desktop/src/preview/guestPreload.cts",
  "apps/desktop/src/preview/popupPreload.cts",
  "apps/desktop/src/appPages/appPagePreload.cts",
  "apps/chrome-extension/src/background.ts",
  "apps/chrome-extension/src/popup/popup.ts",
  "apps/chrome-extension/src/options/options.ts",
  // The Cloudflare worker behind channels.trygoat.ai, deployed from its own project.
  "packages/channels-bridge/src/index.ts",
];

const CODE = /\.[cm]?[jt]sx?$/u;
const DECLARATION = /\.d\.[cm]?ts$/u;
/** Wire schemas and generated bindings: other programs and languages are their consumers. */
const CONTRACTS = /^packages\/(?:contracts|contracts-rs)\//u;
/** Feature manifests: scripts/generate-feature-index.ts reads each one by path to write the feature index. */
const FEATURE_MANIFEST = /^apps\/web\/src\/slot-features\/[^/]+\/manifest\.ts$/u;
const TOOLING = /(?:^|\/)scripts\/|\.config\.[cm]?[jt]s$|^apps\/web\/vite-[\w-]+\.ts$/u;
const TEST_SUPPORT_FILE = /(?:^|\/)(?:testing|test-fixtures|oracle)\/|(?:testkit|test-?(?:utils?|helpers?|shims|harness)|harness|fixtures?|fakes?)\.[cm]?[jt]sx?$|(?:^|\/)(?:fake|Fake)[A-Z]\w*\.[cm]?tsx?$/iu;
const TEST_SUPPORT_NAME = /ForTests?$|^__/u;
const PARITY_PAIR = /^\/\/ Parity-Pair: /u;

function isGraphFile(file: string): boolean {
  return CODE.test(file) && !DECLARATION.test(file) && /^(?:apps|packages|scripts)\//u.test(file) && !CONTRACTS.test(file) && !isTestCode(file) &&
    !IGNORED_DIRS_PATTERN.test(file) && !/(?:^|\/)e2e\//u.test(file) && !/^apps\/mobile-/u.test(file);
}
/** Files whose unreached code is reported. */
export function isReported(file: string): boolean {
  return /\.[cm]?tsx?$/u.test(file) && /^(?:apps|packages)\//u.test(file) && isGraphFile(file) && !TOOLING.test(file) &&
    !GENERATED_PATTERN.test(file) && !TEST_SUPPORT_FILE.test(file);
}

interface Binding { readonly target: string; readonly name: string }
interface Declaration {
  readonly file: string;
  readonly names: readonly string[];
  /** A statement that runs when its module loads, live as soon as the module is reached. */
  effect: boolean;
  /** A variable whose value comes from a call. */
  readonly calls: boolean;
  /** Types and ambient declarations carry liveness but ship no code. */
  readonly erased: boolean;
  readonly locals: Set<string>;
  readonly imports: { readonly local: string; readonly member: string | undefined }[];
  /** import() and require() calls and new URL() workers; names is undefined when any export may be used. */
  readonly dynamic: { readonly target: string; readonly names: readonly string[] | undefined }[];
}
interface Module {
  readonly declarations: Declaration[];
  readonly byName: Map<string, Declaration[]>;
  readonly imports: Map<string, Binding>;
  readonly exports: Map<string, Binding | { readonly local: string }>;
  readonly stars: string[];
  /** Modules that load with this one. import(), require() and workers load only when the code around them runs. */
  readonly loads: Set<string>;
}

type ExportMap = Readonly<Record<string, unknown>>;
function exportTarget(value: unknown): string | undefined {
  if (typeof value === "string") return value;
  if (typeof value !== "object" || value === null) return undefined;
  const conditions = value as Record<string, unknown>;
  return exportTarget(conditions.import ?? conditions.default ?? conditions.types);
}

/** Resolves an import the way the bundlers do: relative, "~/" (apps/web/src) and the workspace packages' exports. */
function createResolver(repo: ModuleRepo, known: ReadonlySet<string>): (from: string, specifier: string) => string | undefined {
  const packages = new Map<string, { readonly dir: string; readonly exports: ExportMap }>();
  for (const file of repo.files) {
    const dir = /^((?:apps|packages)\/[^/]+)\/package\.json$/u.exec(file)?.[1];
    const text = dir === undefined ? undefined : repo.read(file);
    if (dir === undefined || text === undefined) continue;
    const manifest = JSON.parse(text) as { name?: string; exports?: unknown };
    if (manifest.name === undefined || manifest.exports === undefined) continue;
    packages.set(manifest.name, { dir, exports: typeof manifest.exports === "string" ? { ".": manifest.exports } : (manifest.exports as ExportMap) });
  }
  const normalize = (path: string): string => {
    const out: string[] = [];
    for (const part of path.split("/")) if (part === "..") out.pop(); else if (part !== "." && part !== "") out.push(part);
    return out.join("/");
  };
  const probe = (path: string): string | undefined => {
    const base = normalize(path);
    const stem = base.replace(/\.[cm]?jsx?$/u, "");
    return [base, stem + ".ts", stem + ".tsx", base + ".ts", base + ".tsx", base + ".js", base + ".mjs", base + "/index.ts", base + "/index.tsx"].find((path_) => known.has(path_));
  };
  return (from, raw) => {
    const specifier = raw.replace(/\?.*$/u, "");
    if (specifier.startsWith(".")) return probe(from.slice(0, from.lastIndexOf("/") + 1) + specifier);
    if (specifier.startsWith("~/")) return probe("apps/web/src/" + specifier.slice(2));
    const [, name, rest] = /^(@[^/]+\/[^/]+|[^/]+)(?:\/(.*))?$/u.exec(specifier) ?? [];
    const found = name === undefined ? undefined : packages.get(name);
    if (found === undefined) return undefined;
    const key = rest === undefined ? "." : "./" + rest;
    const direct = exportTarget(found.exports[key]);
    if (direct !== undefined) return probe(found.dir + "/" + direct);
    for (const [pattern, value] of Object.entries(found.exports)) {
      const star = pattern.indexOf("*");
      const target = star < 0 ? undefined : exportTarget(value);
      if (target === undefined || !key.startsWith(pattern.slice(0, star)) || !key.endsWith(pattern.slice(star + 1))) continue;
      return probe(found.dir + "/" + target.replace("*", key.slice(star, key.length - (pattern.length - star - 1))));
    }
    return undefined;
  };
}

function bindingNames(name: ts.BindingName): string[] {
  if (ts.isIdentifier(name)) return [name.text];
  return name.elements.flatMap((element) => (ts.isOmittedExpression(element) ? [] : bindingNames(element.name)));
}
function patternKeys(name: ts.BindingName): string[] | undefined {
  if (!ts.isObjectBindingPattern(name) || name.elements.some((element) => element.dotDotDotToken !== undefined)) return undefined;
  return name.elements.map((element) => (element.propertyName ?? element.name).getText());
}

/** The exports an import() call reads, or undefined when that cannot be told from the syntax around it. */
function dynamicNames(call: ts.CallExpression): readonly string[] | undefined {
  const parent = call.parent;
  if (ts.isPropertyAccessExpression(parent) && parent.name.text === "then" && ts.isCallExpression(parent.parent)) {
    const callback = parent.parent.arguments[0];
    if (callback === undefined || !(ts.isArrowFunction(callback) || ts.isFunctionExpression(callback))) return undefined;
    const parameter = callback.parameters[0]?.name;
    if (parameter === undefined) return [];
    if (!ts.isIdentifier(parameter)) return patternKeys(parameter);
    const names: string[] = [];
    let whole = false;
    const visit = (node: ts.Node): void => {
      if (ts.isIdentifier(node) && node.text === parameter.text) {
        if (ts.isPropertyAccessExpression(node.parent) && node.parent.expression === node) names.push(node.parent.name.text);
        else if (!(ts.isPropertyAccessExpression(node.parent) && node.parent.name === node)) whole = true;
      }
      ts.forEachChild(node, visit);
    };
    visit(callback.body);
    return whole ? undefined : names;
  }
  if (!ts.isAwaitExpression(parent)) return undefined;
  const holder = ts.isParenthesizedExpression(parent.parent) ? parent.parent.parent : parent.parent;
  if (ts.isPropertyAccessExpression(holder)) return [holder.name.text];
  return ts.isVariableDeclaration(holder) ? patternKeys(holder.name) : undefined;
}

/** Whether evaluating the expression calls something, outside the functions it only creates. */
function runsCall(node: ts.Node): boolean {
  if (ts.isCallExpression(node) || ts.isNewExpression(node) || ts.isTaggedTemplateExpression(node) || ts.isAwaitExpression(node)) return true;
  if (ts.isFunctionLike(node)) return false;
  return ts.forEachChild(node, (child) => runsCall(child) || undefined) ?? false;
}

/** A name that is only a member or key, so it refers to no binding of the module. */
function isMemberName(node: ts.Identifier): boolean {
  const parent = node.parent;
  if (ts.isPropertyAccessExpression(parent)) return parent.name === node;
  if (ts.isQualifiedName(parent)) return parent.right === node;
  return (ts.isPropertyAssignment(parent) || ts.isJsxAttribute(parent) || ts.isPropertySignature(parent) || ts.isMethodDeclaration(parent) ||
    ts.isMethodSignature(parent) || ts.isPropertyDeclaration(parent)) && parent.name === node;
}

function parseModule(file: string, text: string, resolve: (from: string, specifier: string) => string | undefined): Module {
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const module: Module = { declarations: [], byName: new Map(), imports: new Map(), exports: new Map(), stars: [], loads: new Set() };
  const nodes: ts.Node[] = [];
  const add = (node: ts.Node, names: readonly string[], effect: boolean, erased: boolean, calls = false): void => {
    const declaration: Declaration = { file, names, effect, erased, calls, locals: new Set(), imports: [], dynamic: [] };
    module.declarations.push(declaration);
    nodes.push(node);
    for (const name of names) module.byName.set(name, [...(module.byName.get(name) ?? []), declaration]);
  };
  const target = (specifier: ts.Expression | undefined): string | undefined =>
    specifier !== undefined && ts.isStringLiteralLike(specifier) ? resolve(file, specifier.text) : undefined;
  const loaded = (specifier: ts.Expression | undefined): string | undefined => {
    const found = target(specifier);
    if (found !== undefined) module.loads.add(found);
    return found;
  };
  for (const statement of source.statements) {
    if (ts.isImportDeclaration(statement)) {
      const from = loaded(statement.moduleSpecifier);
      const clause = statement.importClause;
      if (from === undefined || clause === undefined) continue;
      if (clause.name !== undefined) module.imports.set(clause.name.text, { target: from, name: "default" });
      const bindings = clause.namedBindings;
      if (bindings !== undefined && ts.isNamespaceImport(bindings)) module.imports.set(bindings.name.text, { target: from, name: "*" });
      else if (bindings !== undefined) for (const element of bindings.elements) module.imports.set(element.name.text, { target: from, name: (element.propertyName ?? element.name).text });
      continue;
    }
    if (ts.isExportDeclaration(statement)) {
      const from = loaded(statement.moduleSpecifier);
      const clause = statement.exportClause;
      if (clause === undefined) { if (from !== undefined) module.stars.push(from); continue; }
      if (ts.isNamespaceExport(clause)) { if (from !== undefined) module.exports.set(clause.name.text, { target: from, name: "*" }); continue; }
      for (const element of clause.elements) {
        const name = (element.propertyName ?? element.name).text;
        if (statement.moduleSpecifier === undefined) module.exports.set(element.name.text, { local: name });
        else if (from !== undefined) module.exports.set(element.name.text, { target: from, name });
      }
      continue;
    }
    if (ts.isExportAssignment(statement)) { add(statement, ["default"], false, false); module.exports.set("default", { local: "default" }); continue; }
    const modifiers = ts.canHaveModifiers(statement) ? (ts.getModifiers(statement) ?? []) : [];
    const has = (kind: ts.SyntaxKind): boolean => modifiers.some((modifier) => modifier.kind === kind);
    const erased = has(ts.SyntaxKind.DeclareKeyword) || ts.isInterfaceDeclaration(statement) || ts.isTypeAliasDeclaration(statement);
    if (ts.isVariableStatement(statement)) {
      for (const declaration of statement.declarationList.declarations) {
        const names = bindingNames(declaration.name);
        add(declaration, names, false, erased, declaration.initializer !== undefined && runsCall(declaration.initializer));
        if (has(ts.SyntaxKind.ExportKeyword)) for (const name of names) module.exports.set(name, { local: name });
      }
    } else if (ts.isFunctionDeclaration(statement) || ts.isClassDeclaration(statement) || ts.isInterfaceDeclaration(statement) || ts.isTypeAliasDeclaration(statement) || ts.isEnumDeclaration(statement)) {
      const name = statement.name?.text ?? "default";
      add(statement, [name], false, erased);
      if (has(ts.SyntaxKind.ExportKeyword)) module.exports.set(has(ts.SyntaxKind.DefaultKeyword) ? "default" : name, { local: name });
    } else add(statement, [], true, false);
  }
  module.declarations.forEach((declaration, index) => {
    const visit = (node: ts.Node): void => {
      if (ts.isIdentifier(node) && !isMemberName(node)) {
        const imported = module.imports.get(node.text);
        const parent = node.parent;
        const member = imported?.name !== "*" ? undefined
          : ts.isPropertyAccessExpression(parent) && parent.expression === node ? parent.name.text
          : ts.isQualifiedName(parent) && parent.left === node ? parent.right.text : undefined;
        if (imported !== undefined) declaration.imports.push({ local: node.text, member });
        if (module.byName.has(node.text)) declaration.locals.add(node.text);
      } else if (ts.isCallExpression(node) && (node.expression.kind === ts.SyntaxKind.ImportKeyword || (ts.isIdentifier(node.expression) && node.expression.text === "require"))) {
        const from = target(node.arguments[0]);
        const lazy = node.expression.kind === ts.SyntaxKind.ImportKeyword;
        if (from !== undefined) declaration.dynamic.push({ target: from, names: lazy ? dynamicNames(node) : undefined });
      } else if (ts.isImportTypeNode(node) && ts.isLiteralTypeNode(node.argument) && ts.isStringLiteral(node.argument.literal)) {
        const from = target(node.argument.literal);
        if (from !== undefined) declaration.dynamic.push({ target: from, names: undefined });
      } else if (ts.isNewExpression(node) && ts.isIdentifier(node.expression) && node.expression.text === "URL") {
        const from = target(node.arguments?.[0]);
        if (from !== undefined) declaration.dynamic.push({ target: from, names: undefined });
      }
      ts.forEachChild(node, visit);
    };
    const node = nodes[index];
    if (node !== undefined) visit(node);
  });
  return module;
}

/**
 * Unreached product code as "file:<path>" (no shipped entry or build script imports the module) or
 * "export:<path>#<name>" (the module ships, this exported value does not).
 */
export function auditUnreachedModules(repo: ModuleRepo, entries: readonly string[] = SHIPPED_ENTRIES): string[] {
  const files = repo.files.filter(isGraphFile);
  const known = new Set(files);
  for (const entry of entries) if (!known.has(entry)) throw new Error("audit-unwired-seams: shipped entry " + entry + " is missing; update SHIPPED_ENTRIES in scripts/lib/unreached-modules.ts");
  const resolve = createResolver(repo, known);
  const modules = new Map<string, Module>();
  const parity = new Set<string>();
  for (const file of files) {
    const text = repo.read(file);
    if (text === undefined) continue;
    if (PARITY_PAIR.test(text)) parity.add(file);
    modules.set(file, parseModule(file, text, resolve));
  }

  const find = (file: string, name: string, seen = new Set<string>()): Declaration[] => {
    const key = file + "#" + name;
    const module = modules.get(file);
    if (module === undefined || seen.has(key)) return [];
    seen.add(key);
    if (name === "*") return [...[...module.exports.keys()].flatMap((exported) => find(file, exported, seen)), ...module.stars.flatMap((star) => find(star, "*", seen))];
    const exported = module.exports.get(name);
    if (exported === undefined) return module.stars.flatMap((star) => find(star, name, seen));
    if ("target" in exported) return find(exported.target, exported.name, seen);
    const own = module.byName.get(exported.local);
    if (own !== undefined) return own;
    const imported = module.imports.get(exported.local);
    return imported === undefined ? [] : find(imported.target, imported.name, seen);
  };

  // A const nobody reads whose value comes from a call exists for that call ("const registration = register()").
  for (const module of modules.values()) {
    const read = new Set([...module.exports.values()].flatMap((exported) => ("local" in exported ? [exported.local] : [])));
    for (const declaration of module.declarations) for (const local of declaration.locals) if (!declaration.names.includes(local)) read.add(local);
    for (const declaration of module.declarations) if (declaration.calls && !declaration.names.some((name) => read.has(name))) declaration.effect = true;
  }

  const roots = [...entries, ...files.filter((file) => TOOLING.test(file) || FEATURE_MANIFEST.test(file))];
  const reached = new Set<string>();
  const live = new Set<Declaration>();
  const keep = (declarations: readonly Declaration[]): void => { for (const declaration of declarations) live.add(declaration); };
  const reach = (root: string): void => {
    const pending = [root];
    for (let file = pending.pop(); file !== undefined; file = pending.pop()) {
      if (reached.has(file)) continue;
      reached.add(file);
      const module = modules.get(file);
      if (module === undefined) continue;
      keep(module.declarations.filter((declaration) => declaration.effect));
      pending.push(...module.loads);
    }
  };
  for (const root of roots) { reach(root); keep(find(root, "*")); }
  for (const declaration of live) {
    const module = modules.get(declaration.file);
    if (module === undefined) continue;
    for (const local of declaration.locals) keep(module.byName.get(local) ?? []);
    for (const { local, member } of declaration.imports) {
      const imported = module.imports.get(local);
      if (imported !== undefined) keep(find(imported.target, member ?? imported.name));
    }
    for (const { target, names } of declaration.dynamic) { reach(target); keep(names === undefined ? find(target, "*") : names.flatMap((name) => find(target, name))); }
  }

  const items: string[] = [];
  for (const [file, module] of modules) {
    if (!isReported(file) || parity.has(file)) continue;
    const ships = module.declarations.some((declaration) => !declaration.erased && !declaration.names.some((name) => TEST_SUPPORT_NAME.test(name)));
    if (!reached.has(file)) { if (ships) items.push("file:" + file); continue; }
    for (const [name, exported] of module.exports) {
      if (TEST_SUPPORT_NAME.test(name) || !("local" in exported)) continue;
      const own = module.byName.get(exported.local) ?? [];
      if (own.length > 0 && own.every((declaration) => !declaration.erased && !live.has(declaration))) items.push("export:" + file + "#" + name);
    }
  }
  return items;
}
