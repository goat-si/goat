#!/usr/bin/env node
// Static audit of four unwired seams with a downward-only baseline (scripts/lib/unwired-seams.ts has the rules).
//
//   node scripts/audit-unwired-seams.ts                    fail when a seam gains an unwired item or its count rises
//   node scripts/audit-unwired-seams.ts --verbose          also list every current item
//   node scripts/audit-unwired-seams.ts --json             print the measured items as JSON (no baseline check)
//   node scripts/audit-unwired-seams.ts --update-baseline  rewrite the baseline; refuses when any count is above it
//   node scripts/audit-unwired-seams.ts --init             write the first baseline; refuses when one exists
//
// pnpm check:ratchets runs it after the scripts/lib tests.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";

import {
  auditUnwiredSeams,
  baselineFrom,
  evaluateSeams,
  formatSeamReport,
  type SeamBaseline,
  updateBaseline,
} from "./lib/unwired-seams.ts";

const scriptsDir = fileURLToPath(new URL(".", import.meta.url));
const repoRoot = NodePath.resolve(scriptsDir, "..");
const baselinePath = NodePath.join(scriptsDir, "unwired-seams-baseline.json");
const args = new Set(process.argv.slice(2));
for (const arg of args) {
  if (!["--init", "--update-baseline", "--verbose", "--json"].includes(arg)) {
    console.error("audit-unwired-seams: unknown option " + arg);
    process.exit(2);
  }
}

const git = (gitArgs: string[]): string =>
  NodeChildProcess.execFileSync("git", gitArgs, { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });

const started = performance.now();
const files = git(["ls-files", "-z", "--cached", "--others", "--exclude-standard"]).split("\0").filter(Boolean).sort();
const results = auditUnwiredSeams({
  files,
  read(file) {
    try {
      return NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
      throw error;
    }
  },
});
const elapsedMs = Math.round(performance.now() - started);

if (args.has("--json")) {
  console.log(JSON.stringify({ elapsedMs, seams: results }, null, 2));
  process.exit(0);
}

const headSha = () => git(["rev-parse", "--short=11", "HEAD"]).trim();
const write = (baseline: SeamBaseline) => NodeFS.writeFileSync(baselinePath, JSON.stringify(baseline, null, 2) + "\n");

if (args.has("--init")) {
  if (NodeFS.existsSync(baselinePath)) {
    console.error("audit-unwired-seams: scripts/unwired-seams-baseline.json exists; --init only writes the first baseline (use --update-baseline to lower it)");
    process.exit(1);
  }
  const first = baselineFrom(results, headSha());
  write(first);
  console.log(formatSeamReport(evaluateSeams(results, first), elapsedMs));
  process.exit(0);
}

const baseline = JSON.parse(NodeFS.readFileSync(baselinePath, "utf8")) as SeamBaseline;
const evaluations = evaluateSeams(results, baseline);
console.log(formatSeamReport(evaluations, elapsedMs, args.has("--verbose")));
if (args.has("--verbose")) {
  for (const { id, items } of results) for (const item of items) console.log("  " + id + "  " + item);
}

if (args.has("--update-baseline")) {
  try {
    write(updateBaseline(results, baseline));
  } catch (error) {
    console.error("audit-unwired-seams: " + (error as Error).message);
    process.exit(1);
  }
  console.log("Updated scripts/unwired-seams-baseline.json (counts never rise).");
  process.exit(0);
}

if (evaluations.some((e) => e.status === "fail")) process.exit(1);

