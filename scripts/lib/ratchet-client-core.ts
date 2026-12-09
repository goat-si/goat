// Part 3 client-core ratchets: the web host client only shrinks while its domains move into @goat2/client, and
// @goat2/client stays platform-neutral (only @goat2/contracts-rs and its own files; no DOM, React, Electron or React
// Native), so the Web/Desktop UI and the phone can both run it.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import ts from "typescript";
import { countLines, normalizeRepoPath } from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

export const CLIENT_CORE_RATCHET_IDS = ["host-client-lines", "goat2-client-impure-imports"] as const;

export type ClientCoreRatchetId = (typeof CLIENT_CORE_RATCHET_IDS)[number];

export const CLIENT_CORE_DESCRIPTIONS: Readonly<Record<ClientCoreRatchetId, string>> = {
  "host-client-lines":
    "Production lines in apps/web/src/host/client.ts and apps/web/src/host/client/: the web host client only shrinks while its domains move into @goat2/client (Part 3)",
  "goat2-client-impure-imports":
    "@goat2/client imports, dependencies or tsconfig lib/types beyond @goat2/contracts-rs and its own files (vitest and node: in tests): no DOM, React, Electron or React Native (scripts/lib/ratchet-client-core.ts)",
};

const HOST_CLIENT_FACADE = "apps/web/src/host/client.ts";
const HOST_CLIENT_DIR = "apps/web/src/host/client/";
const GOAT2_CLIENT = "packages/goat2-client";
const GOAT2_CLIENT_SRC = `${GOAT2_CLIENT}/src/`;
const ALLOWED_DEPENDENCIES: ReadonlySet<string> = new Set(["@goat2/contracts-rs"]);
const SOURCE_PATTERN = /\.(?:[cm]?[jt]sx?)$/u;
const TEST_PATTERN = /\.(?:test|spec)\.[cm]?[jt]sx?$|(?:^|\/)__tests__\/|\.test-utils\.[cm]?[jt]sx?$/u;
/** Test helpers in the web host client; @goat2/client's own testing/ folder is a published entry and stays production. */
const HOST_CLIENT_TEST_DIR = /(?:^|\/)testing\//u;

/** The facade and the files it was split into, test files and test helpers excluded. */
export function isHostClientSource(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  if (!SOURCE_PATTERN.test(file) || TEST_PATTERN.test(file) || HOST_CLIENT_TEST_DIR.test(file)) return false;
  return file === HOST_CLIENT_FACADE || file.startsWith(HOST_CLIENT_DIR);
}

function allowedSpecifier(specifier: string, testFile: boolean): boolean {
  if (specifier.startsWith("./") || specifier.startsWith("../")) return true;
  if (specifier === "@goat2/contracts-rs" || specifier.startsWith("@goat2/contracts-rs/")) return true;
  return testFile && (specifier === "vitest" || specifier.startsWith("vitest/") || specifier.startsWith("node:"));
}

/**
 * One finding per import of a module @goat2/client may not depend on. TypeScript's own pre-processor finds the
 * specifiers (static, type-only, re-export, side-effect, dynamic with or without options, require, import = require),
 * so strings and comments that only look like imports are never read as one.
 */
export function goat2ClientImportFindings(filePath: string, text: string): RatchetFinding[] {
  const file = normalizeRepoPath(filePath);
  const testFile = TEST_PATTERN.test(file);
  const { importedFiles } = ts.preProcessFile(text, true, true);
  const findings: RatchetFinding[] = [];
  for (const { fileName, pos } of importedFiles) {
    if (allowedSpecifier(fileName, testFile)) continue;
    const line = countLines(text.slice(0, pos + 1));
    findings.push({ ratchet: "goat2-client-impure-imports", file, line, detail: `imports ${fileName}` });
  }
  return findings.sort((a, b) => a.line - b.line);
}

/** The manifest names only @goat2/contracts-rs at runtime, and the tsconfig gives the code no DOM or ambient types. */
export function goat2ClientManifestFindings(packageJson: string, tsconfigJson: string): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  const manifest = JSON.parse(packageJson) as Record<string, Record<string, string> | undefined>;
  for (const field of ["dependencies", "peerDependencies", "optionalDependencies"] as const) {
    for (const name of Object.keys(manifest[field] ?? {})) {
      if (ALLOWED_DEPENDENCIES.has(name)) continue;
      findings.push({
        ratchet: "goat2-client-impure-imports",
        file: `${GOAT2_CLIENT}/package.json`,
        line: 1,
        detail: `${field} names ${name}`,
      });
    }
  }
  const tsconfig = JSON.parse(tsconfigJson) as { compilerOptions?: { lib?: string[]; types?: string[] } };
  const options = tsconfig.compilerOptions ?? {};
  const tsconfigFile = `${GOAT2_CLIENT}/tsconfig.json`;
  // With no lib, tsc picks the target's default set, which includes DOM.
  if (!Array.isArray(options.lib)) {
    findings.push({ ratchet: "goat2-client-impure-imports", file: tsconfigFile, line: 1, detail: "tsconfig lib is not set" });
  } else if (options.lib.some((lib) => lib.toLowerCase().startsWith("dom"))) {
    findings.push({ ratchet: "goat2-client-impure-imports", file: tsconfigFile, line: 1, detail: "tsconfig lib includes DOM" });
  }
  if (!Array.isArray(options.types) || options.types.length > 0) {
    findings.push({ ratchet: "goat2-client-impure-imports", file: tsconfigFile, line: 1, detail: "tsconfig types is not empty" });
  }
  return findings;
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

export function measureClientCoreRatchets(repoRoot: string): Record<ClientCoreRatchetId, RatchetFinding[]> {
  const hostClient: RatchetFinding[] = [];
  for (const file of listFiles(repoRoot, [HOST_CLIENT_FACADE, HOST_CLIENT_DIR])) {
    if (!isHostClientSource(file)) continue;
    const text = readIfPresent(repoRoot, file);
    if (text === null) continue;
    const lines = countLines(text);
    hostClient.push({ ratchet: "host-client-lines", file, line: lines, detail: `${lines} lines`, weight: lines });
  }

  const impure: RatchetFinding[] = [];
  for (const file of listFiles(repoRoot, [GOAT2_CLIENT_SRC])) {
    if (!SOURCE_PATTERN.test(file)) continue;
    const text = readIfPresent(repoRoot, file);
    if (text !== null) impure.push(...goat2ClientImportFindings(file, text));
  }
  const manifest = readIfPresent(repoRoot, `${GOAT2_CLIENT}/package.json`);
  const tsconfig = readIfPresent(repoRoot, `${GOAT2_CLIENT}/tsconfig.json`);
  if (manifest !== null && tsconfig !== null) impure.push(...goat2ClientManifestFindings(manifest, tsconfig));

  return {
    "host-client-lines": hostClient.sort((a, b) => b.line - a.line),
    "goat2-client-impure-imports": impure,
  };
}
