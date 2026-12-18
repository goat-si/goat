#!/usr/bin/env node
// Runs shrink-only static performance, WAL & memory-leak regression guards against
// scripts/perf-guards-allowlist.json.
//
//   node scripts/check-perf-guards.ts             verify zero new violations and zero stale entries
//   node scripts/check-perf-guards.ts --verbose   show extra summary details
//   node scripts/check-perf-guards.ts --shrink    shrink allowlist counts / remove fixed entries (never raises)
//   node scripts/check-perf-guards.ts --init      generate initial allowlist from current repo state
//
// pnpm check:ratchets runs this automatically alongside scripts/audit-unwired-seams.ts.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import {
  allowlistFromMeasured,
  evaluatePerfGuards,
  formatPerfGuardReport,
  listPerfGuardRepoFiles,
  measurePerfGuards,
  PERF_GUARDS_ALLOWLIST_FILE,
  shrinkPerfGuardAllowlist,
  type PerfGuardAllowlist,
  type PerfGuardFinding,
  type PerfGuardId,
  type PerfGuardRepo,
} from "./lib/perf-guards.ts";

const scriptsDir = fileURLToPath(new URL(".", import.meta.url));
const repoRoot = NodePath.resolve(scriptsDir, "..");
const allowlistPath = NodePath.join(repoRoot, PERF_GUARDS_ALLOWLIST_FILE);

const args = new Set(process.argv.slice(2));
const initMode = args.has("--init");
const shrinkMode = args.has("--shrink");
const verboseMode = args.has("--verbose");

function currentHeadSha(): string {
  return NodeChildProcess.execFileSync("git", ["rev-parse", "--short=11", "HEAD"], {
    cwd: repoRoot,
    encoding: "utf8",
  }).trim();
}

const startedAt = Date.now();
const files = listPerfGuardRepoFiles(repoRoot);
const fileSet = new Set(files);
const repo: PerfGuardRepo = {
  files,
  read(file: string): string | undefined {
    const abs = NodePath.join(repoRoot, file);
    try {
      return NodeFS.readFileSync(abs, "utf8");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
      throw error;
    }
  },
};

const measured = measurePerfGuards(repo);
const elapsedMs = Date.now() - startedAt;

if (initMode) {
  const describeSite = (_id: PerfGuardId, _file: string, list: readonly PerfGuardFinding[]): string => {
    const details = [...new Set(list.map((f) => f.detail))];
    return `Pre-existing baseline (${details.join("; ")})`;
  };
  const next = allowlistFromMeasured(measured, currentHeadSha(), describeSite);
  NodeFS.writeFileSync(allowlistPath, `${JSON.stringify(next, null, 2)}\n`);
  const evaluations = evaluatePerfGuards(measured, next, (f) => fileSet.has(f));
  console.log(formatPerfGuardReport(evaluations, elapsedMs, verboseMode));
  process.exit(0);
}

const allowlist = JSON.parse(NodeFS.readFileSync(allowlistPath, "utf8")) as PerfGuardAllowlist;

if (shrinkMode) {
  const shrunk = shrinkPerfGuardAllowlist(measured, allowlist, (f) => fileSet.has(f));
  NodeFS.writeFileSync(allowlistPath, `${JSON.stringify(shrunk, null, 2)}\n`);
  const evaluations = evaluatePerfGuards(measured, shrunk, (f) => fileSet.has(f));
  console.log(formatPerfGuardReport(evaluations, elapsedMs, verboseMode));
  console.log(`Shrank ${PERF_GUARDS_ALLOWLIST_FILE} to match current baseline.`);
  process.exit(0);
}

const evaluations = evaluatePerfGuards(measured, allowlist, (f) => fileSet.has(f));
console.log(formatPerfGuardReport(evaluations, elapsedMs, verboseMode));
if (evaluations.some((e) => e.status === "fail")) {
  process.exit(1);
}
