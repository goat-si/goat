// Part 13 P13-0 lattice ratchets: the frontend layer check (scripts/check-frontend-layers.py), the structural countdowns
// later Part 13 slices lower (runtime-overrides, components, client-runtime), relative imports that reach into another
// package or app, and the frozen list of lifted GOAT 1 package files (scripts/lifted-v1-package-files.json).
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import ts from "typescript";
import { layersPython } from "./layers-python.ts";
import {
  CODE_FILE_PATTERN, DECLARATION_FILE_PATTERN, GENERATED_PATTERN, IGNORED_DIRS_PATTERN, LIFTED_V1_PACKAGE_FILES,
  LIFTED_V1_PACKAGE_FILES_JSON, countLines, isTestCode, normalizeRepoPath,
} from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

export const LATTICE_RATCHET_IDS = [
  "frontend-layer-violations",
  "frontend-layer-allowlist",
  "web-runtime-overrides",
  "web-components-dir-files",
  "client-runtime-nonshim-prod-files",
  "deep-relative-package",
  "lifted-v1-package-stale-files",
] as const;

export type LatticeRatchetId = (typeof LATTICE_RATCHET_IDS)[number];

export const LATTICE_DESCRIPTIONS: Readonly<Record<LatticeRatchetId, string>> = {
  "frontend-layer-violations":
    "Frontend layer violations not in scripts/frontend-layer-allowlist.json (or past its import sites), stale allowlist entries and workspace packages without a layer (scripts/check-frontend-layers.py)",
  "frontend-layer-allowlist":
    "Import sites behind the frozen frontend layer violations of scripts/frontend-layer-allowlist.json: the countdown only goes down",
  "web-runtime-overrides": "Production files in apps/web/src/runtime-overrides (tests, .d.ts and generated files excluded): Part 13 countdown",
  "web-components-dir-files": "Production files in apps/web/src/components (tests, .d.ts and generated files excluded): Part 13 countdown",
  "client-runtime-nonshim-prod-files":
    "Production files in packages/client-runtime that are not re-export shims (every statement export ... from another package): Part 13 countdown",
  "deep-relative-package":
    "Relative import sites in production app and package code whose path lands in another package or app (use the package name): Part 13 countdown",
  "lifted-v1-package-stale-files":
    "Entries of scripts/lifted-v1-package-files.json whose file is gone: prune them so a deleted path cannot come back outside the code budget",
};

/** Production TS/JS: code, no tests, declarations, generated files or build output. */
export function isProductionSource(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  return CODE_FILE_PATTERN.test(file) && !DECLARATION_FILE_PATTERN.test(file) && !isTestCode(file) && !GENERATED_PATTERN.test(file) && !IGNORED_DIRS_PATTERN.test(file);
}

/**
 * A file whose every statement re-exports another package (export ... from "<package>", type-only included); a
 * re-export of its own package (ownPackage or a subpath of it) does not make a shim.
 */
export function isReexportShim(text: string, ownPackage = "@goat2/client-runtime"): boolean {
  const source = ts.createSourceFile("shim.ts", text, ts.ScriptTarget.Latest, false, ts.ScriptKind.TS);
  return (
    source.statements.length > 0 &&
    source.statements.every(
      (statement) =>
        ts.isExportDeclaration(statement) &&
        statement.moduleSpecifier !== undefined &&
        ts.isStringLiteral(statement.moduleSpecifier) &&
        !statement.moduleSpecifier.text.startsWith(".") &&
        statement.moduleSpecifier.text !== ownPackage &&
        !statement.moduleSpecifier.text.startsWith(`${ownPackage}/`),
    )
  );
}

export function structuralCountFindings(files: readonly string[], read: (file: string) => string): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  for (const file of files) {
    if (!isProductionSource(file)) continue;
    if (file.startsWith("apps/web/src/runtime-overrides/")) findings.push({ ratchet: "web-runtime-overrides", file, line: 1, detail: "production file" });
    if (file.startsWith("apps/web/src/components/")) findings.push({ ratchet: "web-components-dir-files", file, line: 1, detail: "production file" });
    if (file.startsWith("packages/client-runtime/") && !isReexportShim(read(file))) {
      findings.push({ ratchet: "client-runtime-nonshim-prod-files", file, line: 1, detail: "not a re-export shim" });
    }
  }
  return findings;
}

const OWN_ROOT = /^(?:apps|packages)\/[^/]+/u;

/** One finding per relative import site whose normalized path lands in another package or app than its importer's. */
export function deepRelativePackageFindings(filePath: string, text: string): RatchetFinding[] {
  const file = normalizeRepoPath(filePath);
  const own = OWN_ROOT.exec(file)?.[0];
  if (own === undefined || !isProductionSource(file)) return [];
  const findings: RatchetFinding[] = [];
  for (const { fileName, pos } of ts.preProcessFile(text, true, true).importedFiles) {
    if (!fileName.startsWith("./") && !fileName.startsWith("../")) continue;
    const target = OWN_ROOT.exec(NodePath.posix.normalize(NodePath.posix.join(NodePath.posix.dirname(file), fileName)))?.[0];
    if (target === undefined || target === own) continue;
    findings.push({ ratchet: "deep-relative-package", file, line: countLines(text.slice(0, pos + 1)), detail: target });
  }
  return findings;
}

export function liftedPackageStaleFindings(listed: ReadonlySet<string>, exists: (file: string) => boolean): RatchetFinding[] {
  return [...listed]
    .filter((file) => !exists(file))
    .sort()
    .map((file) => ({ ratchet: "lifted-v1-package-stale-files" as const, file, line: 1, detail: `listed in ${LIFTED_V1_PACKAGE_FILES_JSON} but gone: remove the entry` }));
}

interface FrontendLayerReport {
  readonly imports: Readonly<Record<string, readonly string[]>>;
  readonly added: readonly string[];
  readonly loosened: readonly string[];
  readonly grown: readonly string[];
  readonly missing: readonly string[];
  readonly allowlist: ReadonlyArray<{ readonly entry: string; readonly sites: number }>;
  readonly new: ReadonlyArray<{ readonly entry: string; readonly detail: string }>;
  readonly more: ReadonlyArray<{ readonly entry: string; readonly sites: number; readonly allowed: number }>;
  readonly stale: readonly string[];
}

const entryFile = (entry: string) => entry.split(" ")[1] ?? entry;

/** Workspace module specifiers the layer check resolves: relative paths, the web ~/ alias and @goat2/ and @goat/ packages. */
const WORKSPACE_SPECIFIER = /^(?:\.\.?\/|~\/|@goat2\/|@goat\/)/u;

/**
 * Workspace specifiers TypeScript's own pre-processor (a real tokenizer for comments, strings and template literals)
 * reads in a file and the Python import reader does not: an edge the layer check would never see. The other direction
 * is not checked: preProcessFile skips export * as ns from "m" and require() inside a function, which the reader does
 * see.
 */
export function importReaderMisses(
  dumped: Readonly<Record<string, readonly string[]>>,
  read: (file: string) => string,
): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  for (const [file, python] of Object.entries(dumped)) {
    const seen = new Set(python);
    const missed = new Set<string>();
    for (const { fileName } of ts.preProcessFile(read(file), true, true).importedFiles) {
      if (WORKSPACE_SPECIFIER.test(fileName) && !seen.has(fileName)) missed.add(fileName);
    }
    for (const spec of missed) {
      findings.push({ ratchet: "frontend-layer-violations", file, line: 1, detail: `scripts/check-frontend-layers.py read_imports missed ${spec}, which TypeScript reads` });
    }
  }
  return findings;
}

/** The base the shrink-only comparison runs against inside pnpm check:ratchets, when this clone has it. */
function changedBase(repoRoot: string): string | null {
  const merged = NodeChildProcess.spawnSync("git", ["merge-base", "origin/goat2", "HEAD"], { cwd: repoRoot, stdio: "ignore" });
  return merged.status === 0 ? "origin/goat2" : null;
}

/**
 * scripts/check-frontend-layers.py --json (full scan, plus --changed origin/goat2 when the clone has that ref: Repo
 * Hygiene runs the same against the PR base); it exits 1 when it finds anything.
 */
export function measureFrontendLayers(repoRoot: string): { violations: RatchetFinding[]; allowlist: RatchetFinding[] } {
  let stdout: string;
  const base = changedBase(repoRoot);
  const args = ["scripts/check-frontend-layers.py", "--json", "--dump-imports", ...(base ? ["--changed", base] : [])];
  try {
    stdout = NodeChildProcess.execFileSync(layersPython(), args, { cwd: repoRoot, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
  } catch (error) {
    const failed = error as { status?: number; stdout?: string };
    if (failed.status !== 1 || !failed.stdout) throw error;
    stdout = failed.stdout;
  }
  const report = JSON.parse(stdout) as FrontendLayerReport;
  const violation = (file: string, detail: string): RatchetFinding => ({ ratchet: "frontend-layer-violations", file, line: 1, detail });
  return {
    violations: [
      ...report.missing.map((name) => violation("scripts/frontend-layers.json", `${name} has no layer`)),
      ...report.new.map((item) => violation(entryFile(item.entry), `new: ${item.entry}`)),
      ...report.more.map((item) => violation(entryFile(item.entry), `${item.sites} import sites, allowlist allows ${item.allowed}: ${item.entry}`)),
      ...report.stale.map((entry) => violation(entryFile(entry), `stale allowlist entry: ${entry}`)),
      ...report.added.map((entry) => violation(entryFile(entry), `allowlist grew against ${base}: ${entry}`)),
      ...report.loosened.map((item) => violation("scripts/frontend-layers.json", `config loosened against ${base}: ${item}`)),
      ...report.grown.map((item) => violation(item.split(":")[0] ?? item, `exemption list grew against ${base}: ${item}`)),
      ...importReaderMisses(report.imports, (file) => NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8")),
    ],
    allowlist: report.allowlist.map((item) => ({ ratchet: "frontend-layer-allowlist" as const, file: entryFile(item.entry), line: 1, detail: item.entry, weight: item.sites })),
  };
}

function trackedFiles(repoRoot: string): string[] {
  const raw = NodeChildProcess.execFileSync("git", ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "apps", "packages"], {
    cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024,
  });
  // A tracked deletion is not part of the working tree.
  return [...new Set(raw.split("\0").filter((entry) => entry.length > 0 && NodeFS.existsSync(NodePath.join(repoRoot, entry))))].sort();
}

export function measureLatticeRatchets(repoRoot: string): Record<LatticeRatchetId, RatchetFinding[]> {
  const files = trackedFiles(repoRoot);
  const read = (file: string) => NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
  const present = new Set(files);
  const layers = measureFrontendLayers(repoRoot);
  const structural = structuralCountFindings(files, read);
  const byRatchet = (id: LatticeRatchetId) => structural.filter((finding) => finding.ratchet === id);
  return {
    "frontend-layer-violations": layers.violations,
    "frontend-layer-allowlist": layers.allowlist,
    "web-runtime-overrides": byRatchet("web-runtime-overrides"),
    "web-components-dir-files": byRatchet("web-components-dir-files"),
    "client-runtime-nonshim-prod-files": byRatchet("client-runtime-nonshim-prod-files"),
    "deep-relative-package": files.filter((file) => OWN_ROOT.test(file) && isProductionSource(file)).flatMap((file) => deepRelativePackageFindings(file, read(file))),
    "lifted-v1-package-stale-files": liftedPackageStaleFindings(LIFTED_V1_PACKAGE_FILES, (file) => present.has(file)),
  };
}
