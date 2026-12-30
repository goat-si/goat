#!/usr/bin/env node
// Runs GOAT 2's static quality ratchets against scripts/ratchets.json.
//
//   pnpm check:ratchets                          verify hard ceilings and report repo totals
//   node scripts/check-ratchets.ts --verbose     include sample locations when passing
//   node scripts/check-ratchets.ts --lower       lower ceilings where current < max (never raises)
//   node scripts/check-ratchets.ts --init        snapshot current counts as the initial ceiling
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";

import {
  evaluateRatchets,
  formatRatchetReport,
  listBudgetedRepoFiles,
  measureRepoRatchets,
  RATCHET_DESCRIPTIONS,
  RATCHET_IDS,
  type RatchetCeilingEntry,
  type RatchetConfig,
  type RatchetId,
} from "./lib/ratchets.ts";
import { checkDownwardOnlyCeilings, loadBaseRatchetConfig } from "./lib/ratchet-test-bloat.ts";

const scriptsDir = fileURLToPath(new URL(".", import.meta.url));
const repoRoot = NodePath.resolve(scriptsDir, "..");
const configPath = NodePath.join(scriptsDir, "ratchets.json");

const args = new Set(process.argv.slice(2));
const initMode = args.has("--init");
const lowerMode = args.has("--lower");
const verboseMode = args.has("--verbose");
if (initMode && NodeFS.existsSync(configPath)) throw Error("Refusing to overwrite existing ceilings. Use --lower.");

function currentHeadSha(): string {
  return NodeChildProcess.execFileSync("git", ["rev-parse", "--short=11", "HEAD"], {
    cwd: repoRoot,
    encoding: "utf8",
  }).trim();
}

interface SubCheckSpec {
  readonly args: readonly string[];
  readonly failureMessage: string;
}

interface SubCheckResult {
  readonly spec: SubCheckSpec;
  readonly status: number;
  readonly stdout: string;
  readonly stderr: string;
}

function startSubCheck(spec: SubCheckSpec): Promise<SubCheckResult> {
  return new Promise((resolve) => {
    const child = NodeChildProcess.spawn(process.execPath, [...spec.args], {
      cwd: repoRoot,
      stdio: ["ignore", "pipe", "pipe"],
    });
    const stdoutChunks: string[] = [];
    const stderrChunks: string[] = [];
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk: string) => {
      stdoutChunks.push(chunk);
    });
    child.stderr.on("data", (chunk: string) => {
      stderrChunks.push(chunk);
    });
    child.on("error", (err) => {
      stderrChunks.push(String(err), "\n");
      resolve({ spec, status: 1, stdout: stdoutChunks.join(""), stderr: stderrChunks.join("") });
    });
    child.on("close", (code) => {
      resolve({ spec, status: code ?? 1, stdout: stdoutChunks.join(""), stderr: stderrChunks.join("") });
    });
  });
}

// The script tests under scripts/lib (the ratchet analyzers' fixtures among them) and the companion static
// audits run concurrently on other cores while measureRepoRatchets scans the repo on the main thread, then
// their buffered outputs print in deterministic order.
const subChecks: readonly SubCheckSpec[] = initMode
  ? []
  : [
      {
        args: ["--test", "--test-reporter=dot", "scripts/lib/**/*.test.ts"],
        failureMessage: "check:ratchets: the scripts/lib tests failed (node --test scripts/lib/**/*.test.ts)",
      },
      // P5-16: the MCP catalog's generated allowlists, catalog.rs SOURCES and instructions_catalog_groups_tests.rs MCP_CATALOG_GROUPS must match the
      // catalog JSON (scripts/lib/mcp-catalog-codegen.ts); Repo Hygiene runs the same check on every push and PR.
      {
        args: ["scripts/mcp-catalog-codegen.ts", "--check"],
        failureMessage: "check:ratchets: MCP catalog drift (node scripts/mcp-catalog-codegen.ts --check); fix it with --write",
      },
      // P15-10: apps/web/src/feature-slots/featureIndex.gen.ts must match the feature manifests (scripts/lib/feature-index-codegen.ts).
      {
        args: ["scripts/generate-feature-index.ts", "--check"],
        failureMessage:
          "check:ratchets: feature index drift or an invalid manifest (node scripts/generate-feature-index.ts --check); fix it with --write",
      },
      // T0-1: the unwired seams (phone commands, built-in skill cores, device actions and frames, TS stubs and unreached TS
      // modules) only go down against scripts/unwired-seams-baseline.json (scripts/lib/unwired-seams.ts).
      {
        args: ["scripts/audit-unwired-seams.ts"],
        failureMessage: "check:ratchets: a seam gained unwired items (node scripts/audit-unwired-seams.ts --verbose lists them)",
      },
      {
        args: ["scripts/check-perf-guards.ts"],
        failureMessage:
          "check:ratchets: performance regression guard failed (node scripts/check-perf-guards.ts --verbose lists details)",
      },
      // Rule 3 of the rich-content regex audit: no new super-linear regex in rich-content text code, by file and pattern
      // against scripts/regex-linear-baseline.json (static only; scripts/regex-linear-probe.ts is the manual timing probe).
      {
        args: ["scripts/check-regex-linear.ts", ...(process.env.RATCHET_BASE ? ["--base-ref", process.env.RATCHET_BASE] : [])],
        failureMessage: "check:ratchets: a super-linear regex in rich-content text code (node scripts/check-regex-linear.ts lists it)",
      },
    ];

const pendingSubChecks = subChecks.map(startSubCheck);

const files = listBudgetedRepoFiles(repoRoot);
const measured = measureRepoRatchets(repoRoot, files);

if (pendingSubChecks.length > 0) {
  const results = await Promise.all(pendingSubChecks);
  for (const result of results) {
    if (result.stdout) process.stdout.write(result.stdout);
    if (result.stderr) process.stderr.write(result.stderr);
    if (result.status !== 0) {
      console.error(result.spec.failureMessage);
      process.exit(1);
    }
  }
}

if (initMode) {
  const ratchets = {} as Record<RatchetId, RatchetCeilingEntry>;
  for (const id of RATCHET_IDS) {
    ratchets[id] = {
      max: measured[id].reduce((sum, finding) => sum + (finding.weight ?? 1), 0),
      description: RATCHET_DESCRIPTIONS[id],
    };
  }
  const next: RatchetConfig = {
    baselineCommit: currentHeadSha(),
    ratchets,
  };
  NodeFS.writeFileSync(configPath, `${JSON.stringify(next, null, 2)}\n`);
  console.log(formatRatchetReport(evaluateRatchets(measured, next), files.length));
  process.exit(0);
}

const config = JSON.parse(NodeFS.readFileSync(configPath, "utf8")) as RatchetConfig;
const base = loadBaseRatchetConfig(repoRoot);
const monotonicErrors = checkDownwardOnlyCeilings(base.config, config);
for (const [id, previous] of Object.entries(base.measured)) {
  const count = measured[id as RatchetId].reduce((n, finding) => n + (finding.weight ?? 1), 0);
  if (count > previous) monotonicErrors.push(`${id} grew from ${previous} to ${count} since the base commit`);
}
for (const err of monotonicErrors) {
  console.error(`  [FAIL     ] ${err}`);
}
const evaluations = evaluateRatchets(measured, config);
console.log(formatRatchetReport(evaluations, files.length, { verbose: verboseMode }));

const failed = monotonicErrors.length > 0 || evaluations.some((item) => item.status === "fail");
if (failed) {
  process.exit(1);
}

if (lowerMode) {
  const ratchets = {} as Record<RatchetId, RatchetCeilingEntry>;
  let loweredCount = 0;
  for (const item of evaluations) {
    const nextMax = item.status === "lowerable" ? item.current : item.max;
    if (nextMax < item.max) loweredCount++;
    ratchets[item.id] = {
      max: nextMax,
      description: item.description,
    };
  }
  const next: RatchetConfig = {
    baselineCommit: config.baselineCommit,
    ratchets,
  };
  NodeFS.writeFileSync(configPath, `${JSON.stringify(next, null, 2)}\n`);
  console.log(
    loweredCount > 0
      ? `Lowered ${loweredCount} ratchet ceiling(s) in scripts/ratchets.json.`
      : "No ratchet ceilings to lower.",
  );
}
