// PART_HOT W4 ratchets (docs/lanes/PART_HOT_W4.md §7): the shared Inner struct of goat2-host-core, its internal
// dependencies and production lines. The rules follow docs/lanes/PART_HOT_W4_measure.py (inner, deps, forge); host-core
// lines use this repo's Rust test-item rule. v1-seam-pkg-v1-imports (D-2026-12-10-B) freezes the seam's debt on the
// lifted v1 packages alongside them. The two v1 seam import ratchets (web-v1-inward-imports, web-v1-lift-outward-imports)
// retired when Stage 3 PR-6 flattened the lift into apps/web/src (devlog 2026-12-11-stage3-pr6-flatten-web-v1).
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import ts from "typescript";
import { countLines, isProductionRust, isTestCode, rustTestItemSpans, scriptKindFor } from "./ratchet-source.ts";
import type { RatchetFinding, RatchetId } from "./ratchets.ts";
import { SEAM_WEB_FILES } from "./web-lift-manifest.ts";

export const PART_HOT_W4_RATCHET_IDS = [
  "host-core-inner-fields",
  "host-core-inner-locks",
  "host-core-inner-pub-fields",
  "host-core-internal-deps",
  "host-core-src-lines",
  "v1-seam-pkg-v1-imports",
] as const;

export type PartHotW4RatchetId = (typeof PART_HOT_W4_RATCHET_IDS)[number];

export const PART_HOT_W4_DESCRIPTIONS: Readonly<Record<PartHotW4RatchetId, string>> = {
  "host-core-inner-fields": "Fields of struct Inner in crates/goat2-host-core/src/core/mod.rs (PART_HOT_W4.md §2: domain sub-structs)",
  "host-core-inner-locks": "Fields of struct Inner whose type names Mutex< or RwLock< (PART_HOT_W4.md §1.3)",
  "host-core-inner-pub-fields": "Fields of struct Inner declared pub (not pub(crate)): the facade reads Host methods (PART_HOT_W4.md A0)",
  "host-core-internal-deps": "goat2-* keys under [dependencies] of crates/goat2-host-core/Cargo.toml (PART_HOT_W4.md §3)",
  "host-core-src-lines":
    "Production lines in crates/goat2-host-core/src: test files and cfg(test) items excluded (PART_HOT_W4.md §4)",
  "v1-seam-pkg-v1-imports":
    "Non-test seam files (apps/web/v1-lift-manifest.json) importing @goat2/shared or @goat2/client-runtime by name or by a relative path into packages/ (lifted v1 package debt; D-2026-12-10-B freeze)",
};

const CORE_SRC = "crates/goat2-host-core/src";
const INNER_FILE = `${CORE_SRC}/core/mod.rs`;
const CORE_MANIFEST = "crates/goat2-host-core/Cargo.toml";
const WEB_SRC = "apps/web/src";

export interface InnerField {
  readonly line: number;
  readonly name: string;
  readonly declaration: string;
}

/** The fields of `struct Inner`, one per declaration; attributes, comments and blank lines are skipped. */
export function innerStructFields(text: string): InnerField[] {
  // Block comments become blanks of the same shape, so line numbers hold and they read as comment lines.
  const lines = text.replace(/\/\*[\s\S]*?\*\//gu, (comment) => comment.replace(/[^\n]/gu, " ")).split("\n");
  const start = lines.findIndex((line) => /^(?:pub(?:\([^)]*\))?\s+)?struct Inner\s*\{\s*$/u.test(line));
  if (start < 0) throw new Error("struct Inner not found");
  const fields: InnerField[] = [];
  let current: { line: number; text: string } | null = null;
  for (let index = start + 1; index < lines.length; index++) {
    const trimmed = (lines[index] ?? "").trim();
    if (current === null && trimmed === "}") return fields;
    if (trimmed === "" || trimmed.startsWith("//") || trimmed.startsWith("#[")) continue;
    current = current === null ? { line: index + 1, text: trimmed } : { line: current.line, text: `${current.text} ${trimmed}` };
    const generics = current.text.replaceAll("->", "");
    if (countChar(generics, "<") !== countChar(generics, ">") || !current.text.endsWith(",")) continue;
    const name = /^(?:pub(?:\([^)]*\))?\s+)?([A-Za-z_][A-Za-z_0-9]*)\s*:/u.exec(current.text)?.[1];
    if (!name) throw new Error(`unparsed Inner field at line ${current.line}: ${current.text}`);
    fields.push({ line: current.line, name, declaration: current.text });
    current = null;
  }
  throw new Error("struct Inner is not closed");
}

function countChar(text: string, char: string): number {
  return text.split(char).length - 1;
}

const LOCK_TYPE = /\b(?:Mutex|RwLock)</u;

export function isLockField(field: InnerField): boolean {
  return LOCK_TYPE.test(field.declaration.slice(field.declaration.indexOf(":") + 1));
}

export function isPubField(field: InnerField): boolean {
  return /^pub\s/u.test(field.declaration);
}

/** goat2-* keys of the plain [dependencies] table (target tables and dev-dependencies are not counted). */
export function internalDependencyKeys(manifest: string): Array<{ readonly line: number; readonly name: string }> {
  const keys: Array<{ line: number; name: string }> = [];
  let inDependencies = false;
  manifest.split("\n").forEach((raw, index) => {
    const line = raw.trim();
    const table = /^\[([^\]]+)\]\s*(?:#.*)?$/u.exec(line)?.[1]?.trim();
    if (table !== undefined) {
      inDependencies = table === "dependencies";
      const dotted = /^dependencies\.(goat2-[a-z0-9-]+)$/u.exec(table)?.[1];
      if (dotted) keys.push({ line: index + 1, name: dotted });
      return;
    }
    const key = inDependencies ? /^(goat2-[a-z0-9-]+)\s*[.=]/u.exec(line)?.[1] : undefined;
    if (key) keys.push({ line: index + 1, name: key });
  });
  return keys;
}

/** Lines of a production Rust file outside its #[cfg(test)] / #[test] items (a nested test item counts once). */
export function rustProductionLineCount(text: string): number {
  let testLines = 0;
  let covered = -1;
  for (const [start, end] of rustTestItemSpans(text).sort((a, b) => a[0] - b[0])) {
    if (end <= covered) continue;
    testLines += countChar(text.slice(Math.max(start, covered), end), "\n") + (start >= covered ? 1 : 0);
    covered = end;
  }
  return countLines(text) - testLines;
}

const PKG_V1_SPECIFIER = /^@goat2\/(?:shared|client-runtime)(?:\/|$)/u;
/** The same packages reached by a relative path (../../../packages/shared/src/x): the 30 seam files that evaded the count. */
const PKG_V1_DIR = /^packages\/(?:shared|client-runtime)(?:\/|$)/u;

/** Whether a specifier in a seam file names @goat2/shared or @goat2/client-runtime, by package name or by relative path. */
export function isPkgV1Specifier(file: string, specifier: string): boolean {
  if (PKG_V1_SPECIFIER.test(specifier)) return true;
  if (!specifier.startsWith("./") && !specifier.startsWith("../")) return false;
  return PKG_V1_DIR.test(NodePath.posix.normalize(NodePath.posix.join(NodePath.posix.dirname(file), specifier)));
}
/** Calls whose first string argument names a module: require, and the vi/jest module mocks and actual loaders. */
const MODULE_CALLS = new Set(["require", "mock", "doMock", "unmock", "importActual", "importMock", "requireActual", "requireMock"]);

/** A production seam source file v1-seam-pkg-v1-imports counts: a .ts/.tsx (or js) seam file of the manifest, tests excluded. */
export function isV1SeamSource(file: string): boolean {
  return SEAM_WEB_FILES.has(file) && /\.[cm]?[jt]sx?$/u.test(file) && !file.endsWith(".d.ts") && !isTestCode(file);
}

/**
 * The lifted v1 workspace packages (@goat2/shared, @goat2/client-runtime and their subpaths, by name or by a relative
 * path into packages/shared or packages/client-runtime) one seam file depends on:
 * imports and re-exports (type-only too), import x = require(...), import("..."), typeof import("..."), require(...)
 * and vi/jest module mocks. Parsed with TypeScript, so comments and string contents never count. One finding per file
 * at its first such line, or null (D-2026-12-10-B freeze).
 */
export function v1SeamPkgV1ImportFinding(file: string, text: string): RatchetFinding | null {
  if (!isV1SeamSource(file) || !/shared|client-runtime/u.test(text)) return null;
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, scriptKindFor(file));
  let first = Number.POSITIVE_INFINITY;
  const specifiers = new Set<string>();
  const note = (node: ts.Node | undefined) => {
    if (!node || !ts.isStringLiteralLike(node) || !isPkgV1Specifier(file, node.text)) return;
    first = Math.min(first, node.getStart(source));
    specifiers.add(node.text);
  };
  const visit = (node: ts.Node): void => {
    if (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) note(node.moduleSpecifier);
    else if (ts.isExternalModuleReference(node)) note(node.expression);
    else if (ts.isImportTypeNode(node) && ts.isLiteralTypeNode(node.argument)) note(node.argument.literal);
    else if (ts.isCallExpression(node)) {
      const callee = node.expression;
      const name = ts.isIdentifier(callee) ? callee.text : ts.isPropertyAccessExpression(callee) ? callee.name.text : "";
      if (callee.kind === ts.SyntaxKind.ImportKeyword || MODULE_CALLS.has(name)) note(node.arguments[0]);
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  if (specifiers.size === 0) return null;
  const line = source.getLineAndCharacterOfPosition(first).line + 1;
  return finding("v1-seam-pkg-v1-imports", file, line, [...specifiers].join(", "));
}

function listFiles(repoRoot: string, ...paths: string[]): string[] {
  const raw = NodeChildProcess.execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", ...paths], {
    cwd: repoRoot,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  // A tracked deletion is not part of the working tree.
  const entries = raw.split("\0").filter((entry) => entry.length > 0 && NodeFS.existsSync(NodePath.join(repoRoot, entry)));
  return [...new Set(entries)].sort();
}

function read(repoRoot: string, file: string): string {
  return NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
}

function finding(ratchet: RatchetId, file: string, line: number, detail: string, weight?: number): RatchetFinding {
  return weight === undefined ? { ratchet, file, line, detail } : { ratchet, file, line, detail, weight };
}

export function measurePartHotW4(repoRoot: string): Record<PartHotW4RatchetId, RatchetFinding[]> {
  const fields = innerStructFields(read(repoRoot, INNER_FILE));
  const fieldFindings = (ratchet: RatchetId, keep: (field: InnerField) => boolean) =>
    fields.filter(keep).map((field) => finding(ratchet, INNER_FILE, field.line, field.name));

  // test_* files are cfg(test) or test-support helpers (lib.rs test_store, extra_dispatch/test_support), as in the measure script.
  const coreLines = listFiles(repoRoot, CORE_SRC)
    .filter((file) => file.endsWith(".rs") && isProductionRust(file) && !/(?:^|\/)test_/u.test(file))
    .map((file) => {
      const lines = rustProductionLineCount(read(repoRoot, file));
      return finding("host-core-src-lines", file, lines, `${lines} production lines`, lines);
    })
    .sort((a, b) => b.line - a.line);

  const seamPkgV1 = listFiles(repoRoot, WEB_SRC)
    .filter(isV1SeamSource)
    .map((file) => v1SeamPkgV1ImportFinding(file, read(repoRoot, file)))
    .filter((item): item is RatchetFinding => item !== null);

  return {
    "host-core-inner-fields": fieldFindings("host-core-inner-fields", () => true),
    "host-core-inner-locks": fieldFindings("host-core-inner-locks", isLockField),
    "host-core-inner-pub-fields": fieldFindings("host-core-inner-pub-fields", isPubField),
    "host-core-internal-deps": internalDependencyKeys(read(repoRoot, CORE_MANIFEST)).map((key) =>
      finding("host-core-internal-deps", CORE_MANIFEST, key.line, key.name),
    ),
    "host-core-src-lines": coreLines,
    "v1-seam-pkg-v1-imports": seamPkgV1,
  };
}
