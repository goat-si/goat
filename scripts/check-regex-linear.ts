#!/usr/bin/env node
// Rule 3 of the rich-content regex audit: no regex in rich-content text code (assistant replies, forge bodies, file
// and attachment previews, channel messages, paths) may take super-linear backtracking time
// (scripts/lib/regex-linear-analyze.ts has the static check; scripts/lib/regex-linear-scan.ts the scope).
// Open findings live in scripts/regex-linear-baseline.json, by file and pattern, and only go down. This check measures
// no time; scripts/regex-linear-probe.ts is the manual timing probe.
//
//   pnpm check:regex-linear                              fail on any finding above the baseline or a bad allow comment
//   node scripts/check-regex-linear.ts --verbose         also list the RegExp(...) calls it cannot resolve
//   node scripts/check-regex-linear.ts --json            print every finding as JSON (no baseline check)
//   node scripts/check-regex-linear.ts --update-baseline lower the baseline; refuses when any count is above it
//   node scripts/check-regex-linear.ts --init            write the first baseline; refuses when one exists
//
// pnpm check:ratchets runs this, and its regex-linear-allow-comments ratchet caps the allow comments.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import {
  baselineFrom,
  evaluateRegexLinear,
  formatRegexLinearReport,
  lowerBaseline,
  REGEX_LINEAR_BASELINE_FILE,
  scanRegexLinearRepo,
  type RegexLinearBaseline,
} from "./lib/regex-linear-scan.ts";

const repoRoot = NodePath.resolve(fileURLToPath(new URL(".", import.meta.url)), "..");
const baselinePath = NodePath.join(repoRoot, REGEX_LINEAR_BASELINE_FILE);
const args = new Set(process.argv.slice(2));
for (const arg of args) {
  if (!["--init", "--update-baseline", "--verbose", "--json"].includes(arg)) {
    console.error("check-regex-linear: unknown argument " + arg);
    process.exit(2);
  }
}

const report = scanRegexLinearRepo(repoRoot);
const write = (baseline: RegexLinearBaseline) => NodeFS.writeFileSync(baselinePath, JSON.stringify(baseline, null, 2) + "\n");
const headSha = () => NodeChildProcess.execFileSync("git", ["rev-parse", "--short=11", "HEAD"], { cwd: repoRoot, encoding: "utf8" }).trim();

if (args.has("--json")) {
  console.log(JSON.stringify({ files: report.files, regexes: report.sites.length, dynamic: report.dynamic, violations: report.violations, allowed: report.allowed }, null, 2));
  process.exit(0);
}
if (args.has("--init")) {
  if (NodeFS.existsSync(baselinePath)) {
    console.error("check-regex-linear: " + REGEX_LINEAR_BASELINE_FILE + " exists; --init only writes the first baseline (use --update-baseline to lower it)");
    process.exit(1);
  }
  write(baselineFrom(report.violations, headSha()));
  console.log("Wrote " + REGEX_LINEAR_BASELINE_FILE + " with " + report.violations.length + " open findings.");
  process.exit(0);
}

const baseline = JSON.parse(NodeFS.readFileSync(baselinePath, "utf8")) as RegexLinearBaseline;
const evaluation = evaluateRegexLinear(report.violations, baseline);
console.log(formatRegexLinearReport(report, evaluation, args.has("--verbose")));
if (evaluation.status === "fail" || report.badAllowComments.length > 0) process.exit(1);
if (args.has("--update-baseline")) {
  write(lowerBaseline(report.violations, baseline));
  console.log("Updated " + REGEX_LINEAR_BASELINE_FILE + " (counts never rise).");
}
