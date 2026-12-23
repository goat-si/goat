#!/usr/bin/env node
// Surface parity gates for GOAT 2's four runtimes (Rust host, Go Pen 2, Electron/Web, Expo Mobile). Devlog:
// docs/design/devlog/2026-12-11-surface-parity-gates.md. Manifest: scripts/surface-parity.json. Node built-ins only.
//
//   pnpm check:parity                              every gate; paired diff against the merge base with origin/goat2
//   node scripts/check-surface-parity.ts --base HEAD^1 --head HEAD    CI on a pull request merge commit
//   node scripts/check-surface-parity.ts --no-diff                     the four static gates only
//
// Gates: (1) shared-core symbols are declared once, in @goat2/client; (2) every ClientFrame and HostFrame operation is
// implemented or classified on desktop, web, hosted and mobile; (3) a change to one side of a paired domain changes a
// counterpart or carries "Parity-Waiver: <domain>: <reason>" (commit message, PR description via PARITY_PR_BODY, or an
// added line); (4) golden vector files are registered with the runtime tests that read them, and copies stay in sync;
// (5) switches marked "// parity:exhaustive <Union>" end in assertNever or exhaustiveDefault.
// Every run also holds the TypeScript and Rust client cores together: scripts/check-client-parity-pairs.ts.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { reportClientParityPairs } from "./check-client-parity-pairs.ts";
import {
  type CapabilityManifest,
  type ChangedFile,
  checkCapabilities,
  checkExhaustive,
  checkGolden,
  checkPairedDiff,
  checkSharedCore,
  codeOnly,
  type ExhaustiveManifest,
  type Finding,
  findWaivers,
  type GoldenManifest,
  indexSharedReach,
  isProductionSource,
  type PairedDomain,
  parseUnifiedDiff,
  reachedDeclarations,
  referencedNames,
  type SharedCoreManifest,
  type SourceFile,
  stringLiterals,
  TEST_PATH,
  unionMembers,
} from "./lib/surface-parity.ts";

export interface ParityManifest {
  readonly sharedCore: SharedCoreManifest;
  readonly capabilities: CapabilityManifest;
  readonly pairedDomains: readonly PairedDomain[];
  readonly golden: GoldenManifest;
  readonly exhaustive: ExhaustiveManifest;
}

export interface DiffInput {
  readonly label: string;
  readonly changed: readonly ChangedFile[];
  readonly waiverTexts: readonly string[];
  /** The new version of a changed file (scopes are measured on it). */
  readonly read: (path: string) => string | undefined;
  /** The base version of a changed file (removed lines are measured on it). */
  readonly readBase: (path: string) => string | undefined;
}

export interface ParityReport {
  readonly findings: Finding[];
  readonly notes: string[];
  readonly summary: string[];
}

const repoRoot = resolve(fileURLToPath(new URL(".", import.meta.url)), "..");

function git(args: readonly string[], cwd: string): string {
  return execFileSync("git", ["-c", "core.quotepath=false", ...args], { cwd, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
}

export function listFiles(root: string, paths: readonly string[]): string[] {
  if (paths.length === 0) return [];
  return git(["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", ...paths], root)
    .split("\0")
    .filter((file) => file.length > 0 && existsSync(join(root, file)));
}

/** Reads files under root once each (several gates and surfaces scan the same folders). */
function reader(root: string): (path: string) => string | undefined {
  const cache = new Map<string, string | undefined>();
  return (path) => {
    if (!cache.has(path)) {
      const full = join(root, path);
      cache.set(path, existsSync(full) ? readFileSync(full, "utf8") : undefined);
    }
    return cache.get(path);
  };
}

/** Runs every gate over the tree at root; diff is the paired-diff input, or null to skip that gate. */
export function runParity(root: string, manifest: ParityManifest, diff: DiffInput | null): ParityReport {
  const read = reader(root);
  const listed = new Map<string, string[]>();
  const sources = (paths: readonly string[], exclude: readonly string[] = []): SourceFile[] => {
    const out: SourceFile[] = [];
    for (const path of paths) {
      if (!listed.has(path)) listed.set(path, listFiles(root, [path]).filter(isProductionSource));
      for (const file of listed.get(path) ?? []) {
        if (!exclude.some((prefix) => file.startsWith(prefix))) out.push({ path: file, text: read(file) ?? "" });
      }
    }
    return out;
  };
  const codeCache = new Map<string, { readonly literals: Set<string>; readonly identifiers: Set<string> }>();
  const codeOf = (file: SourceFile) => {
    let entry = codeCache.get(file.path);
    if (!entry) {
      const code = codeOnly(file.text);
      codeCache.set(file.path, (entry = { literals: stringLiterals(code), identifiers: referencedNames(code) }));
    }
    return entry;
  };
  const findings: Finding[] = [];
  const notes: string[] = [];
  const summary: string[] = [];

  const owners = manifest.sharedCore.entries.flatMap((e) => (e.owner === null ? [] : [{ path: e.owner, text: read(e.owner) ?? "" }]));
  const shared = checkSharedCore(manifest.sharedCore, owners, sources(manifest.sharedCore.scanRoots));
  findings.push(...shared.findings);
  notes.push(...shared.notes);
  summary.push("shared-core: " + manifest.sharedCore.entries.length + " entries, " + manifest.sharedCore.baseline.length + " baseline forks");

  const caps = manifest.capabilities;
  const operations: string[] = [];
  for (const c of caps.contracts) {
    const { tags, untagged } = unionMembers(read(c.file) ?? "", c.typeName);
    operations.push(...tags.map((tag) => c.prefix + ":" + tag));
    if (tags.length === 0 || untagged > 0) {
      findings.push({
        gate: "capabilities",
        where: c.file,
        message: c.typeName + ": " + tags.length + " tagged and " + untagged + " untagged union members; every member needs a literal type tag (update capabilities.contracts or the parser)",
      });
    }
  }
  const reach = indexSharedReach(sources(caps.shared, caps.exclude));
  const bySurface: Record<string, Set<string>> = {};
  const sharedBySurface: Record<string, Set<string>> = {};
  for (const [surface, paths] of Object.entries(caps.surfaces)) {
    const literals = new Set<string>();
    const names = new Set<string>();
    for (const file of sources(paths, caps.exclude)) {
      const code = codeOf(file);
      for (const literal of code.literals) literals.add(literal);
      for (const name of code.identifiers) names.add(name);
    }
    bySurface[surface] = literals;
    const reached = reachedDeclarations(reach, names);
    const tags = new Set<string>();
    for (const [tag, owners] of reach.owners) if ([...owners].some((owner) => reached.has(owner))) tags.add(tag);
    sharedBySurface[surface] = tags;
  }
  const capResult = checkCapabilities(caps, operations, { shared: new Set(reach.owners.keys()), sharedBySurface, bySurface });
  findings.push(...capResult.findings);
  notes.push(...capResult.notes);
  summary.push("capabilities: " + operations.length + " operations x " + Object.keys(caps.surfaces).length + " surfaces, " + capResult.trackedBaseline + " tracked:baseline gaps");

  if (diff === null) {
    summary.push("paired-diff: skipped (no base)");
  } else {
    const paired = checkPairedDiff(manifest.pairedDomains, diff.changed, findWaivers(diff.waiverTexts), diff.read, diff.readBase);
    findings.push(...paired.findings);
    notes.push(...paired.notes);
    summary.push("paired-diff: " + manifest.pairedDomains.length + " domains over " + diff.changed.length + " changed files (" + diff.label + ")");
  }

  const present = listFiles(root, manifest.golden.dirs).filter((path) => path.endsWith(".json"));
  findings.push(...checkGolden(manifest.golden, present, read));
  summary.push("golden: " + Object.keys(manifest.golden.sets).length + " vector files");

  findings.push(...checkExhaustive(manifest.exhaustive, sources(manifest.exhaustive.roots)));
  summary.push("exhaustive: " + manifest.exhaustive.sites.length + " required sites");
  return { findings, notes, summary };
}

/** The paired-diff input between base and head (head omitted: the working tree), with waiver sources. */
export function readDiff(root: string, base: string, head: string | undefined, prBody: string): DiffInput {
  const range = head === undefined ? [base] : [base, head];
  // -M follows moved files; git drops rename detection past diff.renameLimit, so lift the limit (Stage 3 PR-6 moved 2400 files).
  const text = git(["-c", "diff.renameLimit=0", "diff", "-U0", "-w", "-M", "--no-ext-diff", "--no-color", ...range, "--"], root);
  const changed = parseUnifiedDiff(text);
  let messages = "";
  try {
    messages = git(["log", "--format=%B", base + ".." + (head ?? "HEAD")], root);
  } catch {
    messages = "";
  }
  return {
    label: base + ".." + (head ?? "working tree"),
    changed,
    waiverTexts: [messages, prBody, waiverComments(text)],
    read: diffReader(root, head),
    readBase: diffReader(root, base),
  };
}

/** Added comment lines of production source files: a waiver may sit next to the code it excuses (never in a test or doc). */
export function waiverComments(diff: string): string {
  const out: string[] = [];
  let path = "";
  for (const line of diff.split("\n")) {
    if (line.startsWith("+++ ")) path = line.startsWith("+++ b/") ? line.slice(6) : "";
    else if (line.startsWith("+") && path !== "" && !TEST_PATH.test(path) && !path.endsWith(".md") && /^\+\s*(?:\/\/|\/\*|\*|#)/.test(line)) {
      out.push(line.slice(1));
    }
  }
  return out.join("\n");
}

function diffReader(root: string, head: string | undefined): (path: string) => string | undefined {
  const working = reader(root);
  return (path: string): string | undefined => {
    if (head === undefined) return working(path);
    try {
      return git(["show", head + ":" + path], root);
    } catch {
      return undefined;
    }
  };
}

function defaultBase(root: string): string | undefined {
  try {
    return git(["merge-base", "HEAD", "origin/goat2"], root).trim() || undefined;
  } catch {
    return undefined;
  }
}

function main(): void {
  const args = process.argv.slice(2);
  const value = (flag: string): string | undefined => {
    const i = args.indexOf(flag);
    return i >= 0 ? args[i + 1] : undefined;
  };
  const started = performance.now();
  const manifest = JSON.parse(readFileSync(join(repoRoot, "scripts/surface-parity.json"), "utf8")) as ParityManifest;
  const base = args.includes("--no-diff") ? undefined : (value("--base") ?? process.env.PARITY_BASE ?? defaultBase(repoRoot));
  const diff = base === undefined ? null : readDiff(repoRoot, base, value("--head"), process.env.PARITY_PR_BODY ?? "");
  const report = runParity(repoRoot, manifest, diff);
  for (const note of report.notes) console.log("note: " + note);
  for (const finding of report.findings) console.error(finding.where + ": [" + finding.gate + "] " + finding.message);
  console.log("surface parity: " + report.summary.join("; "));
  console.log("surface parity: " + report.findings.length + " finding(s) in " + Math.round(performance.now() - started) + " ms");
  const pairsHold = reportClientParityPairs(repoRoot);
  if (report.findings.length > 0 || !pairsHold) process.exitCode = 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main();
  } catch (error) {
    console.error("surface parity check failed: " + (error instanceof Error ? error.message : String(error)));
    process.exitCode = 1;
  }
}
