// Part 3 client-core ratchets: the web host client only shrinks while its domains move into @goat2/client, and
// @goat2/client stays platform-neutral so the Web/Desktop UI and the phone can both run it. The package has two zones
// (Part 13 P13-M1): Zone A (src/, @goat2/client/<subpath>) imports only @goat2/contracts-rs and its own files; Zone B
// (runtime/, @goat2/client/runtime/*) adds effect, @goat2/contracts and @goat2/client/<subpath>. Neither has DOM, React,
// Electron or React Native, and Zone B has no barrels.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { countLines, normalizeRepoPath, scriptKindFor } from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

export const CLIENT_CORE_RATCHET_IDS = [
  "host-client-lines",
  "goat2-client-impure-imports",
  "goat2-client-runtime-zone-impure-imports",
] as const;

export type ClientCoreRatchetId = (typeof CLIENT_CORE_RATCHET_IDS)[number];

export const CLIENT_CORE_DESCRIPTIONS: Readonly<Record<ClientCoreRatchetId, string>> = {
  "host-client-lines":
    "Production lines in apps/web/src/host/client.ts and apps/web/src/host/client/: the web host client only shrinks while its domains move into @goat2/client (Part 3)",
  "goat2-client-impure-imports":
    "@goat2/client Zone A (src/) imports, lib/types references, declared globals, dependencies or tsconfig lib/types beyond @goat2/contracts-rs and its own src/ files (vitest and node: in tests; the manifest may also name Zone B's packages): no DOM, React, Electron or React Native (scripts/lib/ratchet-client-core.ts)",
  "goat2-client-runtime-zone-impure-imports":
    "@goat2/client Zone B (runtime/) imports beyond effect, @goat2/contracts, @goat2/contracts-rs, @goat2/client/<subpath> and its own runtime/ files (vitest and node: in tests), barrels, lib/types references, globals off its allowlist, a runtime/tsconfig.json lib or types beyond ESNext, or exports into runtime/ other than ./runtime/* (scripts/lib/ratchet-client-core.ts)",
};

const HOST_CLIENT_FACADE = "apps/web/src/host/client.ts";
const HOST_CLIENT_DIR = "apps/web/src/host/client/";
const GOAT2_CLIENT = "packages/goat2-client";
const GOAT2_CLIENT_SRC = `${GOAT2_CLIENT}/src/`;
const GOAT2_CLIENT_RUNTIME = `${GOAT2_CLIENT}/runtime/`;
/** The golden wire vectors, which either zone's tests may read. */
const GOAT2_CLIENT_FIXTURES = `${GOAT2_CLIENT}/fixtures/`;
/** Zone A imports only @goat2/contracts-rs; the manifest also carries the packages Zone B may import. */
const ALLOWED_DEPENDENCIES: ReadonlySet<string> = new Set(["@goat2/contracts-rs", "@goat2/contracts", "effect"]);
/**
 * The globals Zone B's program may declare (runtime/*.d.ts): WHATWG APIs every GOAT client runtime provides and
 * @goat2/contracts reads (browser, Electron, Node and the phone's Hermes); nothing DOM-only.
 */
export const RUNTIME_ZONE_GLOBALS: ReadonlySet<string> = new Set([
  "URL", "URLSearchParams", "TextEncoder", "TextDecoder", "atob", "btoa", "AbortSignal", "File",
]);
/** The one file that may add them, and the members each may have (an interface's, then its constructor's). */
const RUNTIME_ZONE_GLOBALS_FILE = "packages/goat2-client/runtime/webGlobals.d.ts";
const CONSTRUCTOR_MEMBERS = ["prototype", "new"];
const RUNTIME_ZONE_GLOBAL_MEMBERS: Readonly<Record<string, readonly string[]>> = {
  URL: ["hash", "host", "hostname", "href", "origin", "password", "pathname", "port", "protocol", "search", "searchParams", "username", "toString", ...CONSTRUCTOR_MEMBERS],
  URLSearchParams: ["append", "get", "set", "toString", "[Symbol.iterator]", ...CONSTRUCTOR_MEMBERS],
  TextEncoder: ["encode", ...CONSTRUCTOR_MEMBERS],
  TextDecoder: ["decode", ...CONSTRUCTOR_MEMBERS],
  AbortSignal: ["aborted"],
  File: ["name"],
};
/** Options that remap an allowed specifier or inject an import no source file spells. */
const REMAPPING_OPTIONS = ["paths", "baseUrl", "typeRoots", "customConditions", "jsx", "jsxImportSource"] as const;
const GLOBALS_FILE_FORMS = "runtime/webGlobals.d.ts takes interfaces, var constructors and the atob and btoa functions";
const GLOBAL_FUNCTIONS: ReadonlySet<string> = new Set(["atob", "btoa"]);
const RUNTIME_EXPORT_KEY = "./runtime/*";
const RUNTIME_EXPORT_TARGET = "./runtime/*.ts";
const SOURCE_PATTERN = /\.(?:[cm]?[jt]sx?)$/u;
const DECLARATION_PATTERN = /\.d\.[cm]?ts$/u;
const TEST_PATTERN = /\.(?:test|spec)\.[cm]?[jt]sx?$|(?:^|\/)__tests__\/|\.test-utils\.[cm]?[jt]sx?$/u;
/** A specifier naming a test module, with or without its extension. */
const TEST_MODULE = /\.(?:test|spec)(?:\.[cm]?[jt]sx?)?$|\.test-utils(?:\.[cm]?[jt]sx?)?$/u;
const AMD_DIRECTIVE = /^[ \t]*\/\/\/[ \t]*<amd-(dependency|module)\b/gmu;
const REPO_ROOT = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");
/** Test helpers in the web host client; @goat2/client's own testing/ folder is a published entry and stays production. */
const HOST_CLIENT_TEST_DIR = /(?:^|\/)testing\//u;
/** tsconfig libs that declare no host globals: the ECMAScript ones and decorators (DOM, WebWorker and ScriptHost do). */
const PURE_LIB = /^(?:es\d+|esnext)(?:\.|$)|^decorators(?:\.|$)/iu;

/** The facade and the files it was split into, test files and test helpers excluded. */
export function isHostClientSource(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  if (!SOURCE_PATTERN.test(file) || TEST_PATTERN.test(file) || HOST_CLIENT_TEST_DIR.test(file)) return false;
  return file === HOST_CLIENT_FACADE || file.startsWith(HOST_CLIENT_DIR);
}

const isPackage = (specifier: string, name: string) => specifier === name || specifier.startsWith(`${name}/`);
const isTestSpecifier = (specifier: string) => isPackage(specifier, "vitest") || specifier.startsWith("node:");

interface Zone {
  readonly ratchet: "goat2-client-impure-imports" | "goat2-client-runtime-zone-impure-imports";
  readonly dir: string;
  readonly allowsPackage: (specifier: string) => boolean;
  /** Names a declaration file or a script (no imports or exports) may add to the zone's globals. */
  readonly globals: ReadonlySet<string>;
  readonly barrels: boolean;
  /** Production files may neither declare a global locally (declare const document) nor read globalThis. */
  readonly onlyListedGlobals: boolean;
}

const ZONE_A: Zone = {
  ratchet: "goat2-client-impure-imports",
  dir: GOAT2_CLIENT_SRC,
  allowsPackage: (specifier) => isPackage(specifier, "@goat2/contracts-rs"),
  globals: new Set(),
  barrels: true,
  onlyListedGlobals: false,
};

const ZONE_B: Zone = {
  ratchet: "goat2-client-runtime-zone-impure-imports",
  dir: GOAT2_CLIENT_RUNTIME,
  allowsPackage: (specifier) =>
    ["effect", "@goat2/contracts", "@goat2/contracts-rs"].some((name) => isPackage(specifier, name)) ||
    specifier.startsWith("@goat2/client/"),
  globals: RUNTIME_ZONE_GLOBALS,
  barrels: false,
  onlyListedGlobals: true,
};

function memberName(member: ts.TypeElement, source: ts.SourceFile): string {
  if (ts.isConstructSignatureDeclaration(member)) return "new";
  if (ts.isCallSignatureDeclaration(member)) return "call";
  if (ts.isIndexSignatureDeclaration(member)) return "[index]";
  if (member.name === undefined) return "?";
  return ts.isComputedPropertyName(member.name) ? `[${member.name.expression.getText(source)}]` : member.name.getText(source);
}

/** The global declarations runtime/webGlobals.d.ts makes: allowlisted names, each with its listed members only. */
function globalsFileFindings(statement: ts.Statement, source: ts.SourceFile, push: (detail: string) => void): void {
  const check = (name: string, members: readonly ts.TypeElement[]) => {
    const allowed = RUNTIME_ZONE_GLOBAL_MEMBERS[name] ?? [];
    for (const member of members) {
      const label = memberName(member, source);
      if (!allowed.includes(label)) push(`declares ${name}.${label}, not on the allowlist`);
    }
  };
  const form = ts.isClassDeclaration(statement) ? "a class" : ts.isModuleDeclaration(statement) ? "a namespace" : ts.isEnumDeclaration(statement)
    ? "an enum" : ts.isTypeAliasDeclaration(statement) ? "a type alias"
    : ts.isFunctionDeclaration(statement) && statement.name !== undefined && !GLOBAL_FUNCTIONS.has(statement.name.text) ? "a function" : null;
  if (form !== null) {
    for (const name of declaredNames(statement)) if (RUNTIME_ZONE_GLOBALS.has(name)) push(`declares ${name} as ${form}: ${GLOBALS_FILE_FORMS}`);
    return;
  }
  if (ts.isInterfaceDeclaration(statement)) {
    if (statement.heritageClauses !== undefined) push(`declares ${statement.name.text} extending another type`);
    check(statement.name.text, statement.members);
  } else if (ts.isVariableStatement(statement)) {
    for (const declaration of statement.declarationList.declarations) {
      if (!ts.isIdentifier(declaration.name) || !RUNTIME_ZONE_GLOBALS.has(declaration.name.text)) continue;
      if (declaration.type === undefined || !ts.isTypeLiteralNode(declaration.type)) push(`declares ${declaration.name.text} without a member list`);
      else check(declaration.name.text, declaration.type.members);
    }
  }
}

function declaredNames(statement: ts.Statement): string[] {
  if (ts.isVariableStatement(statement)) {
    return statement.declarationList.declarations.flatMap((declaration) => (ts.isIdentifier(declaration.name) ? [declaration.name.text] : []));
  }
  if (
    (ts.isFunctionDeclaration(statement) || ts.isClassDeclaration(statement) || ts.isInterfaceDeclaration(statement) ||
      ts.isTypeAliasDeclaration(statement) || ts.isEnumDeclaration(statement) || ts.isModuleDeclaration(statement)) &&
    statement.name !== undefined && ts.isIdentifier(statement.name)
  ) {
    return [statement.name.text];
  }
  return [];
}

/**
 * One finding per import of a module the zone may not depend on (TypeScript's pre-processor finds the specifiers:
 * static, type-only, re-export, side-effect, dynamic, require, import = require), per relative import that leaves the
 * zone, per triple-slash lib/types/path reference, per declare global or declare module, per global a declaration
 * file or script adds beyond the zone's list, and in Zone B per export * (no barrels).
 */
function zoneSourceFindings(zone: Zone, filePath: string, text: string): RatchetFinding[] {
  const file = normalizeRepoPath(filePath);
  const testFile = TEST_PATTERN.test(file);
  const findings: RatchetFinding[] = [];
  const push = (line: number, detail: string) => findings.push({ ratchet: zone.ratchet, file, line, detail });
  const lineAt = (pos: number) => countLines(text.slice(0, pos + 1));
  const { importedFiles, libReferenceDirectives, typeReferenceDirectives, referencedFiles } = ts.preProcessFile(text, true, true);
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  const specifiers = importedFiles.map(({ fileName, pos }) => ({ fileName, line: lineAt(pos) }));
  const seen = new Set(specifiers.map(({ fileName, line }) => `${line} ${fileName}`));
  for (const statement of source.statements) {
    // TypeScript's pre-processor skips export * as ns from "<module>" (scripts/lib/ratchet-lattice.ts says so too).
    if (!ts.isExportDeclaration(statement) || statement.moduleSpecifier === undefined || !ts.isStringLiteral(statement.moduleSpecifier)) continue;
    const entry = { fileName: statement.moduleSpecifier.text, line: lineAt(statement.moduleSpecifier.getStart(source)) };
    if (!seen.has(`${entry.line} ${entry.fileName}`)) specifiers.push(entry);
  }
  for (const { fileName, line } of specifiers) {
    if (!testFile && TEST_MODULE.test(fileName)) {
      push(line, `imports test module ${fileName}`);
      continue;
    }
    if (fileName.startsWith("./") || fileName.startsWith("../")) {
      const target = NodePath.posix.normalize(NodePath.posix.join(NodePath.posix.dirname(file), fileName));
      if (target.startsWith(zone.dir) || (testFile && target.startsWith(GOAT2_CLIENT_FIXTURES))) continue;
      push(line, `imports ${fileName}, outside ${zone.dir}`);
    } else if (
      fileName.split("/").some((segment) => segment === "." || segment === "..") ||
      (!zone.allowsPackage(fileName) && !(testFile && isTestSpecifier(fileName)))
    ) {
      push(line, `imports ${fileName}`);
    }
  }
  for (const [kind, references] of [["lib", libReferenceDirectives], ["types", typeReferenceDirectives], ["path", referencedFiles]] as const) {
    for (const { fileName, pos } of references) push(lineAt(pos), `references ${kind} ${fileName}`);
  }
  for (const match of text.matchAll(AMD_DIRECTIVE)) push(lineAt(match.index), `amd-${match[1]} directive`);
  // A declaration file, or a script with no import or export, puts its top-level names in the zone's global scope.
  const addsGlobals = !ts.isExternalModule(source);
  for (const statement of source.statements) {
    const line = source.getLineAndCharacterOfPosition(statement.getStart(source)).line + 1;
    if (
      !zone.barrels && ts.isExportDeclaration(statement) && statement.moduleSpecifier !== undefined &&
      ts.isStringLiteral(statement.moduleSpecifier) &&
      (statement.exportClause === undefined || ts.isNamespaceExport(statement.exportClause))
    ) {
      push(line, `export * from ${statement.moduleSpecifier.text}: Zone B has no barrels`);
      continue;
    }
    if (ts.isModuleDeclaration(statement) && (statement.flags & ts.NodeFlags.GlobalAugmentation) !== 0) {
      push(line, "declare global");
      continue;
    }
    if (ts.isModuleDeclaration(statement) && ts.isStringLiteral(statement.name)) {
      push(line, `declare module ${statement.name.text}`);
      continue;
    }
    if (!addsGlobals) {
      // A module-local declare const document (or a narrower URL) would reach a global past runtime/webGlobals.d.ts.
      const modifiers = ts.canHaveModifiers(statement) ? (ts.getModifiers(statement) ?? []) : [];
      const localDeclare = modifiers.some((m) => m.kind === ts.SyntaxKind.DeclareKeyword) && !modifiers.some((m) => m.kind === ts.SyntaxKind.ExportKeyword);
      if (zone.onlyListedGlobals && !testFile && localDeclare) {
        for (const name of declaredNames(statement)) push(line, `declares ${name}: Zone B reads only the globals of ${RUNTIME_ZONE_GLOBALS_FILE}`);
      }
      continue;
    }
    // Zone B takes globals from runtime/webGlobals.d.ts only, so no second file can merge members into an allowed name.
    const globalsFile = zone.globals.size > 0 && file === RUNTIME_ZONE_GLOBALS_FILE;
    for (const name of declaredNames(statement)) {
      if (zone.globals.size > 0 && !globalsFile) push(line, `declares global ${name} outside ${RUNTIME_ZONE_GLOBALS_FILE}`);
      else if (!zone.globals.has(name)) push(line, `declares global ${name}`);
    }
    if (globalsFile) globalsFileFindings(statement, source, (detail) => push(line, detail));
  }
  if (zone.onlyListedGlobals && !testFile) {
    const visit = (node: ts.Node): void => {
      const isName = ts.isPropertyAccessExpression(node.parent) && node.parent.name === node;
      if (ts.isIdentifier(node) && node.text === "globalThis" && !isName) {
        push(source.getLineAndCharacterOfPosition(node.getStart(source)).line + 1, `reads globalThis: Zone B reads only the globals of ${RUNTIME_ZONE_GLOBALS_FILE}`);
      }
      ts.forEachChild(node, visit);
    };
    ts.forEachChild(source, visit);
  }
  return findings.sort((a, b) => a.line - b.line);
}

/** Zone A (src/): only @goat2/contracts-rs and its own src/ files (vitest and node: in tests). */
export function goat2ClientImportFindings(filePath: string, text: string): RatchetFinding[] {
  return zoneSourceFindings(ZONE_A, filePath, text);
}

/** Zone B (runtime/): effect, @goat2/contracts, @goat2/contracts-rs, @goat2/client/<subpath> and its own files. */
export function runtimeZoneSourceFindings(filePath: string, text: string): RatchetFinding[] {
  return zoneSourceFindings(ZONE_B, filePath, text);
}

/**
 * A zone's tsconfig as TypeScript resolves it (extends included): ECMAScript libs only, no ambient types, none of the
 * options that remap a specifier or inject an import, and its own include/files set inside the zone. `virtualFiles`
 * stands in for files on disk (tests).
 */
function zoneTsconfigFindings(zone: Zone, tsconfigFile: string, tsconfigJson: string, virtualFiles?: ReadonlyMap<string, string>, repoRoot = REPO_ROOT): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  const push = (detail: string) => findings.push({ ratchet: zone.ratchet, file: tsconfigFile, line: 1, detail });
  const raw = JSON.parse(tsconfigJson) as { include?: string[]; files?: string[] };
  const absolute = NodePath.join(repoRoot, tsconfigFile);
  const host: ts.ParseConfigHost = {
    useCaseSensitiveFileNames: ts.sys.useCaseSensitiveFileNames,
    readDirectory: () => [],
    fileExists: (path) => virtualFiles?.has(path) === true || ts.sys.fileExists(path),
    readFile: (path) => virtualFiles?.get(path) ?? ts.sys.readFile(path),
  };
  const parsed = ts.parseJsonConfigFileContent(raw, host, NodePath.dirname(absolute), undefined, absolute);
  // 18003 is "no inputs were found": this parse lists no directories.
  for (const error of parsed.errors.filter((diagnostic) => diagnostic.code !== 18003)) {
    push(`tsconfig error: ${ts.flattenDiagnosticMessageText(error.messageText, " ")}`);
  }
  const options = parsed.options;
  // With no lib, tsc picks the target's default set, which includes DOM.
  if (options.lib === undefined) push("tsconfig lib is not set");
  else {
    for (const lib of options.lib.map((entry) => entry.replace(/^lib\./u, "").replace(/\.d\.ts$/u, ""))) {
      if (!PURE_LIB.test(lib)) push(`tsconfig lib includes ${lib}`);
    }
  }
  if (options.types === undefined || options.types.length > 0) push("tsconfig types is not empty");
  for (const option of REMAPPING_OPTIONS) if (options[option] !== undefined) push(`tsconfig sets ${option}`);
  if (raw.include === undefined && raw.files === undefined) push("tsconfig include is not set");
  const configDir = NodePath.posix.dirname(tsconfigFile);
  for (const field of ["include", "files"] as const) {
    for (const entry of raw[field] ?? []) {
      const target = `${NodePath.posix.normalize(NodePath.posix.join(configDir, entry))}/`;
      if (!target.startsWith(zone.dir)) push(`tsconfig ${field} ${entry} leaves ${zone.dir}`);
    }
  }
  return findings;
}

/** Zone A's manifest names only @goat2/contracts-rs and Zone B's packages at runtime; its tsconfig is ECMAScript only. */
export function goat2ClientManifestFindings(packageJson: string, tsconfigJson: string, virtualFiles?: ReadonlyMap<string, string>, repoRoot = REPO_ROOT): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  const manifest = JSON.parse(packageJson) as Record<string, Record<string, string> | undefined>;
  for (const field of ["dependencies", "peerDependencies", "optionalDependencies"] as const) {
    for (const name of Object.keys(manifest[field] ?? {})) {
      if (ALLOWED_DEPENDENCIES.has(name)) continue;
      findings.push({ ratchet: "goat2-client-impure-imports", file: `${GOAT2_CLIENT}/package.json`, line: 1, detail: `${field} names ${name}` });
    }
  }
  const exportsMap = manifest.exports !== null && typeof manifest.exports === "object" ? (manifest.exports as Record<string, unknown>) : {};
  for (const [key, value] of Object.entries(exportsMap)) {
    for (const target of new Set(exportTargets(value))) {
      const segments = target.split("/").slice(1);
      if ((segments[0] === "src" || segments[0] === "runtime") && !segments.some((segment) => segment === "." || segment === "..")) continue;
      findings.push({
        ratchet: "goat2-client-impure-imports",
        file: `${GOAT2_CLIENT}/package.json`,
        line: 1,
        detail: `export ${key} targets ${target}: exports reach only ./src/ and ./runtime/`,
      });
    }
  }
  return [...findings, ...zoneTsconfigFindings(ZONE_A, `${GOAT2_CLIENT}/tsconfig.json`, tsconfigJson, virtualFiles, repoRoot)];
}

function exportTargets(value: unknown): string[] {
  if (typeof value === "string") return [value];
  if (value === null || typeof value !== "object") return [];
  return Object.values(value as Record<string, unknown>).flatMap(exportTargets);
}

/**
 * Zone B is reachable only through "./runtime/*" -> "./runtime/*.ts" (one module per subpath, never a barrel), and once
 * runtime/ holds code it has its own tsconfig with ECMAScript libs and no ambient types.
 */
export function runtimeZoneManifestFindings(
  packageJson: string,
  runtimeTsconfigJson: string | null,
  hasRuntimeFiles: boolean,
  virtualFiles?: ReadonlyMap<string, string>,
  repoRoot = REPO_ROOT,
): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  const file = `${GOAT2_CLIENT}/package.json`;
  const manifest = JSON.parse(packageJson) as { exports?: unknown };
  const exportsMap = manifest.exports !== null && typeof manifest.exports === "object" ? (manifest.exports as Record<string, unknown>) : {};
  for (const [key, value] of Object.entries(exportsMap)) {
    for (const target of new Set(exportTargets(value))) {
      if (target !== "./runtime" && !target.startsWith("./runtime/")) continue;
      if (key === RUNTIME_EXPORT_KEY && target === RUNTIME_EXPORT_TARGET) continue;
      findings.push({
        ratchet: "goat2-client-runtime-zone-impure-imports",
        file,
        line: 1,
        detail: `export ${key} targets ${target}: Zone B is reachable only through ${RUNTIME_EXPORT_KEY}`,
      });
    }
  }
  const tsconfigFile = `${GOAT2_CLIENT_RUNTIME}tsconfig.json`;
  if (runtimeTsconfigJson === null) {
    if (hasRuntimeFiles) findings.push({ ratchet: "goat2-client-runtime-zone-impure-imports", file: tsconfigFile, line: 1, detail: "runtime/tsconfig.json is missing" });
    return findings;
  }
  return [...findings, ...zoneTsconfigFindings(ZONE_B, tsconfigFile, runtimeTsconfigJson, virtualFiles, repoRoot)];
}

function listFiles(repoRoot: string, paths: readonly string[]): string[] {
  const raw = NodeChildProcess.execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", ...paths],
    { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  return raw.split("\0").filter((entry) => entry.length > 0);
}

function readIfPresent(repoRoot: string, file: string): string | null {
  try {
    return NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return null; // a tracked deletion
    throw error;
  }
}

/** The source files each zone's scan reads (tracked and untracked, deletions skipped). */
export function clientZoneSources(repoRoot: string): { readonly zoneA: string[]; readonly zoneB: string[] } {
  const sources = (dir: string) =>
    listFiles(repoRoot, [dir]).filter((file) => SOURCE_PATTERN.test(file) && NodeFS.existsSync(NodePath.join(repoRoot, file)));
  return { zoneA: sources(GOAT2_CLIENT_SRC), zoneB: sources(GOAT2_CLIENT_RUNTIME) };
}

export function measureClientCoreRatchets(repoRoot: string): Record<ClientCoreRatchetId, RatchetFinding[]> {
  const hostClient: RatchetFinding[] = [];
  for (const file of listFiles(repoRoot, [HOST_CLIENT_FACADE, HOST_CLIENT_DIR])) {
    if (!isHostClientSource(file)) continue;
    const text = readIfPresent(repoRoot, file);
    if (text === null) continue;
    const lines = countLines(text);
    hostClient.push({ ratchet: "host-client-lines", file, line: lines, detail: `${lines} lines`, weight: lines });
  }

  const scanned = clientZoneSources(repoRoot);
  const scan = (files: readonly string[], check: (file: string, text: string) => RatchetFinding[]) =>
    files.flatMap((file) => check(file, NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8")));
  const zoneA = { findings: scan(scanned.zoneA, goat2ClientImportFindings), sources: scanned.zoneA.length };
  const zoneB = { findings: scan(scanned.zoneB, runtimeZoneSourceFindings), sources: scanned.zoneB.length };
  const manifest = readIfPresent(repoRoot, `${GOAT2_CLIENT}/package.json`);
  const tsconfig = readIfPresent(repoRoot, `${GOAT2_CLIENT}/tsconfig.json`);
  if (manifest !== null && tsconfig !== null) zoneA.findings.push(...goat2ClientManifestFindings(manifest, tsconfig, undefined, repoRoot));
  if (manifest !== null) {
    zoneB.findings.push(...runtimeZoneManifestFindings(manifest, readIfPresent(repoRoot, `${GOAT2_CLIENT_RUNTIME}tsconfig.json`), zoneB.sources > 0, undefined, repoRoot));
  }

  return {
    "host-client-lines": hostClient.sort((a, b) => b.line - a.line),
    "goat2-client-impure-imports": zoneA.findings,
    "goat2-client-runtime-zone-impure-imports": zoneB.findings,
  };
}

