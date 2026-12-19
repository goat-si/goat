#!/usr/bin/env node
// Rule 3 of the rich-content regex audit: no regex in rich-content text code (assistant replies, forge bodies, file
// and attachment previews, channel messages, paths) may take super-linear backtracking time
// (scripts/lib/regex-linear-analyze.ts has the static check; scripts/lib/regex-linear-scan.ts the scope).
// Open findings live in scripts/regex-linear-baseline.json, by file and pattern. The baseline must match the open
// findings exactly, and against the base branch's baseline it may only lose entries or lower counts. This check
// measures no time; scripts/regex-linear-probe.ts is the manual timing probe.
//
//   pnpm check:regex-linear                              fail on a new finding, a stale entry, a bad allow comment,
//                                                        or a baseline entry added or raised against the base branch
//   node scripts/check-regex-linear.ts --base-ref <ref>  compare the baseline with <ref>'s (default: origin/$GITHUB_BASE_REF
//                                                        in a pull request, else origin/goat2 when this clone has it)
//   node scripts/check-regex-linear.ts --verbose         also list the RegExp(...) calls it cannot resolve
//   node scripts/check-regex-linear.ts --json            print every finding as JSON (no baseline check)
//   node scripts/check-regex-linear.ts --update-baseline remove fixed entries and lower counts; never adds or raises
//   node scripts/check-regex-linear.ts --init            write the first baseline; refuses when one exists
//
// pnpm check:ratchets runs this, and its regex-linear-allow-comments ratchet caps the allow comments.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import {
  baselineFrom,
  compareBaselineToTrustedBase,
  evaluateRegexLinear,
  formatRegexLinearReport,
  formatTrustedBaseComparison,
  lowerBaseline,
  REGEX_LINEAR_BASELINE_FILE,
  scanRegexLinearRepo,
  type RegexLinearBaseline,
} from "./lib/regex-linear-scan.ts";

const repoRoot = NodePath.resolve(fileURLToPath(new URL(".", import.meta.url)), "..");
const baselinePath = NodePath.join(repoRoot, REGEX_LINEAR_BASELINE_FILE);
const argv = process.argv.slice(2);
const args = new Set<string>();
let baseRefArg: string | undefined;
for (let i = 0; i < argv.length; i += 1) {
  const arg = argv[i] ?? "";
  if (arg === "--base-ref") {
    baseRefArg = argv[i + 1];
    i += 1;
    if (!baseRefArg) {
      console.error("check-regex-linear: --base-ref needs a ref");
      process.exit(2);
    }
  } else if (["--init", "--update-baseline", "--verbose", "--json"].includes(arg)) args.add(arg);
  else {
    console.error("check-regex-linear: unknown argument " + arg);
    process.exit(2);
  }
}

function git(gitArgs: readonly string[]): { ok: boolean; out: string } {
  const result = NodeChildProcess.spawnSync("git", gitArgs, { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  return { ok: result.status === 0, out: (result.stdout ?? "").trim() };
}

const resolves = (ref: string) => git(["rev-parse", "--verify", "--quiet", ref + "^{commit}"]).ok;

/**
 * The base branch's baseline: null when this clone has no base to compare with (only outside a pull request), the
 * text "absent" when the base predates the baseline file. Exits 1 when a pull request's base cannot be read.
 */
function trustedBaseBaseline(): { ref: string; baseline: RegexLinearBaseline | "absent" } | null {
  const prBase = process.env.GITHUB_BASE_REF;
  const strict = baseRefArg !== undefined || Boolean(prBase);
  const ref = baseRefArg ?? (prBase ? "origin/" + prBase : resolves("origin/goat2") ? "origin/goat2" : null);
  if (ref === null) return null;
  // A pull request checkout is a shallow merge commit without the base branch; fetch its tip.
  if (!resolves(ref) && prBase && ref === "origin/" + prBase) {
    git(["fetch", "--no-tags", "--quiet", "--depth=1", "origin", "+refs/heads/" + prBase + ":refs/remotes/origin/" + prBase]);
  }
  if (!resolves(ref)) {
    if (!strict) return null;
    console.error("check-regex-linear: cannot resolve the base ref " + ref + " to compare the baseline with");
    process.exit(1);
  }
  // The merge base when history has it; a shallow checkout (a pull request's merge commit) compares with the tip,
  // which is that merge commit's first parent.
  const mergeBase = git(["merge-base", "HEAD", ref]);
  const commit = mergeBase.ok && mergeBase.out ? mergeBase.out : git(["rev-parse", ref]).out;
  const object = commit + ":" + REGEX_LINEAR_BASELINE_FILE;
  if (!git(["cat-file", "-e", object]).ok) return { ref: ref + " (" + commit.slice(0, 11) + ")", baseline: "absent" };
  const text = git(["show", object]);
  if (!text.ok) {
    console.error("check-regex-linear: cannot read " + object);
    process.exit(1);
  }
  return { ref: ref + " (" + commit.slice(0, 11) + ")", baseline: JSON.parse(text.out) as RegexLinearBaseline };
}

const report = scanRegexLinearRepo(repoRoot);
const write = (baseline: RegexLinearBaseline) => NodeFS.writeFileSync(baselinePath, JSON.stringify(baseline, null, 2) + "\n");
const headSha = () => git(["rev-parse", "--short=11", "HEAD"]).out;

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

let baseline = JSON.parse(NodeFS.readFileSync(baselinePath, "utf8")) as RegexLinearBaseline;
if (args.has("--update-baseline")) {
  const added = evaluateRegexLinear(report.violations, baseline).added.length;
  if (added > 0 || report.badAllowComments.length > 0) {
    console.log(formatRegexLinearReport(report, evaluateRegexLinear(report.violations, baseline), args.has("--verbose")));
    console.error("check-regex-linear: --update-baseline only removes and lowers entries; fix the findings above first");
    process.exit(1);
  }
  baseline = lowerBaseline(report.violations, baseline);
  write(baseline);
  console.log("Updated " + REGEX_LINEAR_BASELINE_FILE + " (entries only removed or lowered).");
}

const evaluation = evaluateRegexLinear(report.violations, baseline);
console.log(formatRegexLinearReport(report, evaluation, args.has("--verbose")));
let failed = evaluation.status === "fail" || report.badAllowComments.length > 0;

const base = trustedBaseBaseline();
if (base === null) console.log("check:regex-linear: base baseline: no base ref in this clone (skipped)");
else if (base.baseline === "absent") console.log("check:regex-linear: base baseline: absent on " + base.ref + " (initial adoption)");
else {
  const comparison = compareBaselineToTrustedBase(base.baseline, baseline);
  console.log(formatTrustedBaseComparison(comparison, base.ref));
  failed ||= comparison.status === "fail";
}
if (failed) process.exit(1);
