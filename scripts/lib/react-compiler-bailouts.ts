// React Compiler bailout audit (owner 2026-12-08, P0 white screen from useDirectoryEntries): runs the compiler the app
// ships (apps/web vite.config.ts react({ compiler: true }) -> @vitejs/plugin-react -> oxc-transform-react) with
// reportDiagnostics on, and maps every diagnostic to the top-level component or hook the compiler then leaves
// uncompiled. A bailed-out hook returns fresh functions and objects on every render, so an effect that depends on them
// re-runs on every render; with a setState on error that is an infinite render loop.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodePath from "node:path";
import ts from "typescript";
import type { RatchetFinding } from "./ratchets.ts";

export interface CompilerDiagnostic {
  readonly severity: string;
  readonly message: string;
  readonly labels: ReadonlyArray<{ readonly start: number; readonly end: number }>;
}

export type CompilerTransform = (
  filename: string,
  source: string,
  options: { jsx: { runtime: "automatic" }; reactCompiler: { reportDiagnostics: true } },
) => { readonly errors: readonly CompilerDiagnostic[]; readonly fatal: boolean };

export interface ReactCompilerBailout {
  readonly file: string;
  /** 1-based line of the first diagnostic inside the function. */
  readonly line: number;
  /** Top-level component or hook name ("<module>" when no function encloses the diagnostic). */
  readonly fn: string;
  /** Distinct diagnostic messages for this function, in source order. */
  readonly reasons: readonly string[];
  /** True when one reason is a ref read or write during render (the useDirectoryEntries hazard). */
  readonly refDuringRender: boolean;
}

export const REF_DURING_RENDER = "Cannot access refs during render";

/** Loads the exact compiler package apps/web builds with (resolved from apps/web, as Vite resolves it). */
export function loadWebCompiler(repoRoot: string): CompilerTransform {
  const requireFromWeb = createRequire(NodePath.join(repoRoot, "apps/web/package.json"));
  const mod = requireFromWeb("oxc-transform-react") as { transformSync: CompilerTransform };
  return mod.transformSync;
}

/** Production sources the app compiles: apps/<web|mobile>/src .ts/.tsx without tests, fixtures and declarations. */
export function isCompiledReactSource(file: string, appDir: "apps/web/src" | "apps/mobile/src" = "apps/web/src"): boolean {
  if (!file.startsWith(appDir + "/") || !/\.tsx?$/u.test(file) || file.endsWith(".d.ts")) return false;
  return !/(\.test\.|\.spec\.|\.bench\.|\/__tests__\/|\/__mocks__\/|\/test-fixtures\/|\/test\/|\/testing\/)/u.test(file);
}

function nameOfFunctionLike(node: ts.Node): string | undefined {
  if ((ts.isFunctionDeclaration(node) || ts.isFunctionExpression(node)) && node.name) return node.name.text;
  let parent: ts.Node = node.parent;
  // memo(...) / forwardRef(...) wrappers around an arrow or anonymous function.
  while (parent && ts.isCallExpression(parent)) parent = parent.parent;
  while (parent && (ts.isAsExpression(parent) || ts.isSatisfiesExpression(parent) || ts.isParenthesizedExpression(parent))) {
    parent = parent.parent;
  }
  if (parent && ts.isVariableDeclaration(parent) && ts.isIdentifier(parent.name)) return parent.name.text;
  if (parent && ts.isExportAssignment(parent)) return "default";
  if (parent && ts.isPropertyAssignment(parent) && ts.isIdentifier(parent.name)) return parent.name.text;
  return undefined;
}

/** Outermost named function-like node enclosing pos (the unit the compiler compiles or skips). */
function enclosingFunctionName(sourceFile: ts.SourceFile, pos: number): string {
  let found: string | undefined;
  let anonymous = false;
  const visit = (node: ts.Node): void => {
    if (pos < node.getStart(sourceFile) || pos >= node.getEnd()) return;
    if (found === undefined && (ts.isFunctionDeclaration(node) || ts.isFunctionExpression(node) || ts.isArrowFunction(node) || ts.isMethodDeclaration(node))) {
      const name = ts.isMethodDeclaration(node) && ts.isIdentifier(node.name) ? node.name.text : nameOfFunctionLike(node);
      if (name !== undefined) {
        found = name;
        return;
      }
      anonymous = true;
    }
    ts.forEachChild(node, visit);
  };
  visit(sourceFile);
  return found ?? (anonymous ? "<anonymous>" : "<module>");
}

/** One bailout per (file, top-level component/hook); reasons merged. Empty when the file compiles cleanly. */
export function analyzeReactCompilerBailouts(
  file: string,
  text: string,
  transform: CompilerTransform,
): ReactCompilerBailout[] {
  const result = transform(file, text, { jsx: { runtime: "automatic" }, reactCompiler: { reportDiagnostics: true } });
  if (result.errors.length === 0 && !result.fatal) return [];
  const sourceFile = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, file.endsWith(".tsx") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const byFn = new Map<string, { line: number; reasons: string[] }>();
  // Oxc reports UTF-8 byte offsets; the TypeScript tree counts UTF-16 code units.
  const bytes = Buffer.from(text, "utf8");
  for (const diagnostic of result.errors) {
    const start = bytes.subarray(0, diagnostic.labels[0]?.start ?? 0).toString("utf8").length;
    const fn = enclosingFunctionName(sourceFile, start);
    const line = sourceFile.getLineAndCharacterOfPosition(start).line + 1;
    const entry = byFn.get(fn) ?? { line, reasons: [] };
    entry.line = Math.min(entry.line, line);
    if (!entry.reasons.includes(diagnostic.message)) entry.reasons.push(diagnostic.message);
    byFn.set(fn, entry);
  }
  if (result.fatal && byFn.size === 0) byFn.set("<module>", { line: 1, reasons: ["fatal compiler error"] });
  return [...byFn.entries()]
    .map(([fn, entry]) => ({
      file,
      line: entry.line,
      fn,
      reasons: entry.reasons,
      refDuringRender: entry.reasons.includes(REF_DURING_RENDER),
    }))
    .sort((a, b) => a.line - b.line);
}

/** The plugin's own filter (@vitejs/plugin-react 6.3.0 defaultCodeFilter): files without a match are never compiled. */
const PLUGIN_CODE_FILTER = /forwardRef|memo|\b(?:[A-Z]|use[A-Z0-9])/u;

export interface ReactCompilerAllowlist {
  /** "<file>#<function>" -> why the bailout stays (triage note). */
  readonly bailouts: Readonly<Record<string, string>>;
}

export const REACT_COMPILER_ALLOWLIST_PATH = "scripts/react-compiler-bailouts.json";

export function bailoutKey(bailout: Pick<ReactCompilerBailout, "file" | "fn">): string {
  return bailout.file + "#" + bailout.fn;
}

export function formatBailout(bailout: ReactCompilerBailout): string {
  return bailout.fn + ": " + bailout.reasons.join("; ");
}

/** Every bailout in the app's compiled production sources, sorted by file and line. */
export function measureAppBailouts(
  repoRoot: string,
  files: readonly string[],
  appDir: "apps/web/src" | "apps/mobile/src" = "apps/web/src",
  read: (file: string) => string = (file) => NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8"),
  transform: CompilerTransform = loadWebCompiler(repoRoot),
): ReactCompilerBailout[] {
  const bailouts: ReactCompilerBailout[] = [];
  for (const file of files) {
    if (!isCompiledReactSource(file, appDir)) continue;
    const text = read(file);
    if (!PLUGIN_CODE_FILTER.test(text)) continue;
    bailouts.push(...analyzeReactCompilerBailouts(file, text, transform));
  }
  return bailouts.sort((a, b) => (a.file === b.file ? a.line - b.line : a.file < b.file ? -1 : 1));
}

/** Short tag for a compiler reason; an allowlist note names the tags it accepts, so a new kind of bailout in an
 * allowlisted function (a render-time ref write in a function listed for try/finally) is reported as unlisted. */
export function reasonTag(reason: string): string {
  if (reason === REF_DURING_RENDER) return "ref read/write in render";
  if (/try.?\/.?finally|finalizer|without a catch/u.test(reason)) return "try/finally";
  if (/ThrowStatement/u.test(reason)) return "throw in try/catch";
  if (/Existing memoization/u.test(reason)) return "manual memo not preservable";
  if (/suppression/u.test(reason)) return "react-hooks lint suppression";
  if (/cannot be modified/u.test(reason)) return "mutates a frozen value";
  if (/Logical assignment/u.test(reason)) return "logical assignment";
  if (/being initialized/u.test(reason)) return "use before init";
  if (/Hooks may not be referenced/u.test(reason)) return "hook used as a value";
  return reason.replace(/\(BuildHIR::\w+\) /u, "").slice(0, 60);
}

/** Bailouts the allowlist does not name (or names without one of their reason tags), then stale entries. */
export function unlistedBailouts(
  bailouts: readonly ReactCompilerBailout[],
  allowlist: ReactCompilerAllowlist,
): { readonly unlisted: ReactCompilerBailout[]; readonly stale: string[] } {
  const found = new Set(bailouts.map(bailoutKey));
  return {
    unlisted: bailouts.filter((bailout) => {
      const key = bailoutKey(bailout);
      const note = Object.hasOwn(allowlist.bailouts, key) ? allowlist.bailouts[key] : undefined;
      return note === undefined || bailout.reasons.some((reason) => !note.includes(reasonTag(reason)));
    }),
    stale: Object.keys(allowlist.bailouts).filter((key) => !found.has(key)).sort(),
  };
}

export function readAllowlist(repoRoot: string): ReactCompilerAllowlist {
  return JSON.parse(NodeFS.readFileSync(NodePath.join(repoRoot, REACT_COMPILER_ALLOWLIST_PATH), "utf8")) as ReactCompilerAllowlist;
}

/** Tracked and untracked (not ignored) files under dir, as check-ratchets lists them. */
export function listAppFiles(repoRoot: string, dir: string): string[] {
  const raw = NodeChildProcess.execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", dir], {
    cwd: repoRoot,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  return [...new Set(raw.split("\0").filter((file) => file.length > 0 && NodeFS.existsSync(NodePath.join(repoRoot, file))))].sort();
}

/**
 * React Compiler bailouts in apps/web/src (owner 2026-12-08: a render-time `ref.current =` made the compiler skip
 * useDirectoryEntries and its fresh values looped FileBrowserPanel into a renderer OOM). Runs the compiler the app ships
 * (oxc-transform-react, resolved from apps/web) on every production source. A bailout the allowlist does not name is
 * reported first, as file:line (function: reasons); an allowlist entry that compiles now is reported as stale.
 */
export function measureReactCompilerRatchets(
  repoRoot: string,
  options: {
    readonly files?: readonly string[];
    readonly read?: (file: string) => string;
    readonly allowlist?: ReactCompilerAllowlist;
    readonly transform?: CompilerTransform;
  } = {},
): { bailouts: RatchetFinding[]; unlisted: RatchetFinding[] } {
  const bailouts = measureAppBailouts(
    repoRoot,
    options.files ?? listAppFiles(repoRoot, "apps/web/src"),
    "apps/web/src",
    options.read,
    options.transform ?? loadWebCompiler(repoRoot),
  );
  const { unlisted, stale } = unlistedBailouts(bailouts, options.allowlist ?? readAllowlist(repoRoot));
  const unlistedKeys = new Set(unlisted.map(bailoutKey));
  const ordered = [...unlisted, ...bailouts.filter((bailout) => !unlistedKeys.has(bailoutKey(bailout)))];
  return {
    bailouts: ordered.map((bailout) => ({
      ratchet: "react-compiler-bailouts",
      file: bailout.file,
      line: bailout.line,
      detail: (unlistedKeys.has(bailoutKey(bailout)) ? "NEW " : "") + formatBailout(bailout),
    })),
    unlisted: [
      ...unlisted.map((bailout): RatchetFinding => ({
        ratchet: "react-compiler-unlisted-bailouts",
        file: bailout.file,
        line: bailout.line,
        detail: `${formatBailout(bailout)}; make it compile (node scripts/react-compiler-bailouts.ts ${bailout.file}) or allowlist "${bailoutKey(bailout)}" in ${REACT_COMPILER_ALLOWLIST_PATH} with the reason`,
      })),
      ...stale.map((key): RatchetFinding => ({
        ratchet: "react-compiler-unlisted-bailouts",
        file: key.slice(0, key.indexOf("#")),
        line: 1,
        detail: `"${key}" compiles now: remove it from ${REACT_COMPILER_ALLOWLIST_PATH}`,
      })),
    ],
  };
}
