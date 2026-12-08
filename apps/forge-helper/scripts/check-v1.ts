// Checks the pinned lift without a v1 checkout or installed third-party packages.
import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { builtinModules } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { v1Aliases, v1TypeScriptPaths } from "../src/v1Aliases.ts";

const helper = fileURLToPath(new URL("..", import.meta.url));
const repo = path.resolve(helper, "../..");
const v1 = path.join(helper, "v1");
const pin = "25cd07b7ba54d311791dc9ecbb012c6f181357a0";
const errors: string[] = [];
const fail = (message: string) => { errors.push(message); };
const sha = (file: string) => createHash("sha256").update(readFileSync(file)).digest("hex");
const safePath = (root: string, relative: string) => {
  if (typeof relative !== "string" || !relative || path.isAbsolute(relative)) return undefined;
  const resolved = path.resolve(root, relative);
  return resolved.startsWith(`${root}${path.sep}`) ? resolved : undefined;
};
const filesUnder = (dir: string): string[] => readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
  const file = path.join(dir, entry.name);
  if (entry.isSymbolicLink()) { fail(`Unexpected symlink: ${file}`); return []; }
  return entry.isDirectory() ? filesUnder(file) : [file];
});

type Entry = { path: string; upstream: string; upstreamSha256: string; sha256: string; kind: string; target?: string; targetSha256?: string; adaptation?: string; testOnly?: boolean };
type Reference = { upstream: string; upstreamSha256: string; target: string; targetSha256: string; adaptation?: string };
type Evidence = { upstream: string; upstreamSha256: string; target?: string; targetSha256?: string; reason: string };
const manifest = JSON.parse(readFileSync(path.join(v1, "manifest.json"), "utf8")) as {
  version: number; upstream: string; pin: string; hash: string; entries: Entry[]; evidence: Evidence[]; references: Reference[];
};
if (manifest.version !== 1 || manifest.upstream !== "goat-si/goat" || manifest.pin !== pin || manifest.hash !== "sha256") fail("Manifest header or pin changed");
const validHash = (value: string | undefined) => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
// v1 contracts, shared, client-runtime, provider-* and source-control-* modules the web lift uses in place from their GOAT 2 workspace package
// (scripts/v1-lift.py WORKSPACE_PKG_RE): recorded at packages/v1/<pkg>/..., every other web reference under apps/web/src/v1.
const workspacePackage = /^packages\/((?:(?:provider|source-control)-[a-z-]+|contracts|shared|client-runtime)\/.*)$/;
const webTarget = (upstream: string) => {
  const inPackage = workspacePackage.exec(upstream)?.[1];
  return inPackage && existsSync(path.join(repo, "packages/v1", inPackage)) ? `packages/v1/${inPackage}` : `apps/web/src/v1/${upstream}`;
};
const tracked = new Set<string>();
for (const entry of manifest.entries) {
  const file = safePath(v1, entry.path);
  if (!file || tracked.has(file)) { fail(`Invalid or duplicate manifest path: ${entry.path}`); continue; }
  tracked.add(file);
  if (entry.upstream !== entry.path || !validHash(entry.upstreamSha256) || !validHash(entry.sha256)) fail(`Invalid source metadata: ${entry.path}`);
  if (!existsSync(file) || !statSync(file).isFile()) { fail(`Missing file: ${entry.path}`); continue; }
  if (sha(file) !== entry.sha256) fail(`Drifted file: ${entry.path}`);
  if (entry.kind === "verbatim") {
    if (entry.sha256 !== entry.upstreamSha256) fail(`Verbatim source hash mismatch: ${entry.path}`);
  } else if (entry.kind === "bridge" || entry.kind === "adapted") {
    if (!entry.adaptation) fail(`Missing adaptation description: ${entry.path}`);
    if (entry.kind === "bridge") {
      const target = entry.target && safePath(repo, entry.target);
      if (!target || !validHash(entry.targetSha256) || !existsSync(target)) fail(`Missing bridge target: ${entry.path}`);
      else if (sha(target) !== entry.targetSha256) fail(`Drifted bridge target: ${entry.target}`);
    }
  } else fail(`Unknown manifest kind: ${entry.path}`);
}
// Prevent a removed file from disappearing silently by deleting its manifest row too.
// This digest covers the pinned source inventory, not local adaptation hashes.
const inventory = manifest.entries.map((entry) => `${entry.upstream}\0${entry.upstreamSha256}\n`).sort().join("");
if (createHash("sha256").update(inventory).digest("hex") !== "b86863b29382f212acdf080ecdbdf487b684d66cc71799a6a86855e1758df471") fail("Pinned source inventory changed");
const references = new Set<string>();
for (const reference of manifest.references) {
  const target = safePath(repo, reference.target);
  if (!target || references.has(target) || !validHash(reference.upstreamSha256) || !validHash(reference.targetSha256)) { fail(`Invalid web reference: ${reference.target}`); continue; }
  references.add(target);
  if (reference.target !== webTarget(reference.upstream)) fail(`Web reference source path mismatch: ${reference.target}`);
  if (reference.upstreamSha256 !== reference.targetSha256 && !reference.adaptation) fail(`Undocumented web adaptation: ${reference.target}`);
  if (!existsSync(target)) fail(`Missing web reference: ${reference.target}`);
  else if (sha(target) !== reference.targetSha256) fail(`Drifted web reference: ${reference.target}`);
}
for (const file of filesUnder(v1)) if (file !== path.join(v1, "manifest.json") && !tracked.has(file)) fail(`Unrecorded file: ${path.relative(v1, file)}`);
for (const evidence of manifest.evidence) {
  if (!evidence.upstream || !validHash(evidence.upstreamSha256) || !evidence.reason) fail(`Invalid upstream evidence: ${evidence.upstream}`);
  if (evidence.target) {
    const target = safePath(repo, evidence.target);
    if (!target || !validHash(evidence.targetSha256) || !existsSync(target)) fail(`Missing evidence target: ${evidence.target}`);
    else if (sha(target) !== evidence.targetSha256) fail(`Drifted evidence target: ${evidence.target}`);
  }
}
const configPath = path.join(helper, "tsconfig.v1.json");
const config = JSON.parse(readFileSync(configPath, "utf8")) as { compilerOptions: { paths: Record<string, string[]> } };
if (process.argv.includes("--write-paths")) {
  config.compilerOptions.paths = v1TypeScriptPaths();
  writeFileSync(configPath, `${JSON.stringify(config, null, 2)}\n`);
}
if (JSON.stringify(config.compilerOptions.paths) !== JSON.stringify(v1TypeScriptPaths())) fail("tsconfig.v1.json paths differ from v1Aliases.ts");
for (const [name, target] of Object.entries(v1Aliases)) {
  if (!name.startsWith("@goat/") || name.includes("*") || !existsSync(path.resolve(helper, target))) fail(`Invalid alias: ${name} -> ${target}`);
}

// A small dependency-free lexer. It handles static imports/exports, literal import() and
// require(); interpolated imports are reported because they cannot be resolved statically.
// Template literals are skipped (upstream GraphQL documents contain source-like text).
type Token = { kind: "word" | "string" | "punct"; text: string };
function tokens(source: string): Token[] {
  const result: Token[] = [];
  let i = 0;
  while (i < source.length) {
    const ch = source[i]!;
    if (/\s/.test(ch)) { i++; continue; }
    if (ch === "/" && source[i + 1] === "/") { i = source.indexOf("\n", i + 2); if (i < 0) break; continue; }
    if (ch === "/" && source[i + 1] === "*") { const end = source.indexOf("*/", i + 2); i = end < 0 ? source.length : end + 2; continue; }
    // Regex literals may contain quote or comment characters. Skip them where an
    // expression can start, while leaving division operators as punctuation.
    const previous = result.at(-1)?.text;
    if (ch === "/" && (previous === undefined || ["=", "(", "[", "{", ":", ",", ";", "!", "?", "&", "|", "return", "case"].includes(previous))) {
      let end = i + 1; let inClass = false;
      while (end < source.length && source[end] !== "\n") {
        if (source[end] === "\\") { end += 2; continue; }
        if (source[end] === "[") inClass = true;
        else if (source[end] === "]") inClass = false;
        else if (source[end] === "/" && !inClass) break;
        end++;
      }
      if (end < source.length && source[end] === "/") {
        i = end + 1; while (i < source.length && /[a-z]/i.test(source[i]!)) i++;
        result.push({ kind: "punct", text: "regex" }); continue;
      }
    }
    if (ch === "'" || ch === '"' || ch === "`") {
      const quote = ch; let value = ""; i++;
      while (i < source.length && source[i] !== quote) {
        if (source[i] === "\\") { value += source[i + 1] ?? ""; i += 2; }
        else { value += source[i]; i++; }
      }
      i++;
      if (quote !== "`") result.push({ kind: "string", text: value });
      continue;
    }
    if (/[A-Za-z_$]/.test(ch)) {
      const start = i++; while (i < source.length && /[\w$]/.test(source[i]!)) i++;
      result.push({ kind: "word", text: source.slice(start, i) }); continue;
    }
    result.push({ kind: "punct", text: ch }); i++;
  }
  return result;
}
export function imports(source: string, file: string): { specifier: string; typeOnly: boolean }[] {
  const ts = tokens(source); const found: { specifier: string; typeOnly: boolean }[] = [];
  for (let i = 0; i < ts.length; i++) {
    const token = ts[i]!;
    if (token.kind !== "word") continue;
    const next = ts[i + 1];
    if ((token.text === "import" || token.text === "require") && next?.text === "(") {
      if (ts[i + 2]?.kind === "string") found.push({ specifier: ts[i + 2]!.text, typeOnly: false });
      else fail(`Non-literal ${token.text}() in ${path.relative(repo, file)}`);
    } else if (token.text === "import" && next?.kind === "string") found.push({ specifier: next.text, typeOnly: false });
    else if ((token.text === "import" && next?.text !== ".") ||
      (token.text === "export" && (next?.text === "{" || next?.text === "*" || (next?.text === "type" && ["{", "*"].includes(ts[i + 2]?.text ?? ""))))) {
      for (let j = i + 1; j < ts.length && j < i + 300; j++) {
        if (ts[j]?.text === ";") break;
        if (ts[j]?.text === "from" && ts[j + 1]?.kind === "string") { found.push({ specifier: ts[j + 1]!.text, typeOnly: next?.text === "type" }); break; }
      }
    }
  }
  return found;
}
const isTestOnly = (file: string) => {
  const normalized = file.replaceAll("\\", "/");
  return /(?:^|\/)source-control-testing\//.test(normalized) || /(?:^|\/)shared\/src\/testing\//.test(normalized) || /\.(?:test|testkit|spec)\.[cm]?[jt]sx?$/.test(normalized) || normalized === path.join(helper, "src/fake.ts").replaceAll("\\", "/");
};
const builtins = new Set(builtinModules.flatMap((name) => [name, `node:${name}`]));
const external = new Set<string>();
function resolveImport(specifier: string, from: string): string | undefined {
  if (specifier.startsWith(".")) {
    const base = path.resolve(path.dirname(from), specifier);
    const candidate = [base, `${base}.ts`, `${base}.tsx`, path.join(base, "index.ts")].find((file) => existsSync(file) && statSync(file).isFile());
    if (!candidate) fail(`Unresolved relative import ${specifier} in ${path.relative(repo, from)}`);
    return candidate;
  }
  if (specifier.startsWith("@goat/")) {
    const target = v1Aliases[specifier];
    if (!target) { fail(`Unmapped v1 import ${specifier} in ${path.relative(repo, from)}`); return undefined; }
    return path.resolve(helper, target);
  }
  if (!builtins.has(specifier)) external.add(specifier);
  return undefined;
}
function walkImports(seeds: string[], production: boolean): Set<string> {
  const pending = [...seeds]; const seen = new Set<string>();
  while (pending.length) {
    const file = pending.pop()!;
    if (seen.has(file) || !/\.[cm]?[jt]sx?$/.test(file)) continue;
    seen.add(file);
    if (!existsSync(file)) { fail(`Missing import target: ${path.relative(repo, file)}`); continue; }
    if (production && isTestOnly(file)) { fail(`Test-only module reached from production entry: ${path.relative(repo, file)}`); continue; }
    for (const dependency of imports(readFileSync(file, "utf8"), file)) {
      if (production && dependency.typeOnly) continue;
      const target = resolveImport(dependency.specifier, file);
      if (target) pending.push(target);
    }
  }
  return seen;
}
const seeds = [...tracked].filter((file) => /\.ts$/.test(file));
seeds.push(path.join(repo, "packages/v1/source-control-definitions/src/registry.ts"));
const scanned = walkImports(seeds, false);
const production = walkImports([path.join(helper, "src/main.ts")], true);
const webRoot = path.join(repo, "apps/web/src/v1") + path.sep;
const workspaceRoot = /^packages\/v1\/(?:(?:provider|source-control)-[a-z-]+|contracts|shared)\//;
const isWebReference = (file: string) =>
  file.startsWith(webRoot) || workspaceRoot.test(path.relative(repo, file).split(path.sep).join("/"));
for (const file of new Set([...scanned, ...production])) {
  if (isWebReference(file) && !references.has(file)) fail(`Unrecorded reachable web reference: ${path.relative(repo, file)}`);
}
for (const file of references) if (!scanned.has(file)) fail(`Unreachable recorded web reference: ${path.relative(repo, file)}`);
if (errors.length) {
  for (const error of errors) console.error(`check-v1: ${error}`);
  console.error(`check-v1: ${errors.length} error(s)`);
  process.exitCode = 1;
} else {
  console.log(`check-v1: OK; ${tracked.size} recorded files, ${manifest.evidence.length} evidence records, ${references.size} web references, ${Object.keys(v1Aliases).length} aliases, ${scanned.size} source files scanned (${production.size} from production entry)`);
  console.log(`check-v1: external imports are not resolved without dependencies: ${[...external].sort().join(", ")}`);
}
