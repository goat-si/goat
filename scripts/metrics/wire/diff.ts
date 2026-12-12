#!/usr/bin/env node
// The downward-only ratchet of scripts/metrics/wire/budgets.json, and a before/after table of two reports.
//
//   node scripts/metrics/wire/diff.ts --base <git-ref> [--head <git-ref>]
//       budgets.json at <base> against <head> (default: the working tree): a raised ceiling, a lowered floor, a
//       removed or renumbered scenario fails unless a "Wire-Budget-Raise: <scenario>: <reason>" line names it in a
//       commit message of <base>..<head> or in the pull request description (WIRE_BUDGET_PR_BODY).
//   node scripts/metrics/wire/diff.ts --reports <before.json> <after.json>
//       wire bytes per scenario between two reports (for example before and after P14-3).
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { type BudgetsFile, type Report, compareReports, ratchet, waivers } from "./lib.ts";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
const BUDGETS = "scripts/metrics/wire/budgets.json";
const args = process.argv.slice(2);
const value = (name: string) => {
  const at = args.indexOf(name);
  return at >= 0 ? args[at + 1] : undefined;
};
const git = (gitArgs: string[]) => execFileSync("git", gitArgs, { cwd: repoRoot, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });

if (args[0] === "--reports" && args.length === 3) {
  const read = (p: string) => (JSON.parse(readFileSync(resolve(p), "utf8")) as Report).rows;
  console.log(compareReports(read(args[1]), read(args[2])));
  process.exit(0);
}
const base = value("--base");
if (base === undefined) {
  console.error("usage: node scripts/metrics/wire/diff.ts --base <git-ref> [--head <git-ref>] | --reports <before.json> <after.json>");
  process.exit(2);
}
const head = value("--head");

/** budgets.json at `ref` (the working tree when undefined); null only when that commit has no such file.
 *  An unknown ref or any other git failure ends the run: it must never read as "new", which waives every raise. */
function budgetsAt(ref: string | undefined): BudgetsFile | null {
  if (ref === undefined) {
    const path = resolve(repoRoot, BUDGETS);
    return existsSync(path) ? (JSON.parse(readFileSync(path, "utf8")) as BudgetsFile) : null;
  }
  try {
    git(["rev-parse", "--verify", "--quiet", ref + "^{commit}"]);
  } catch {
    console.error("wire-budget ratchet: " + ref + " is not a commit in this checkout (fetch it first)");
    process.exit(1);
  }
  try {
    git(["cat-file", "-e", ref + ":" + BUDGETS]);
  } catch {
    return null;
  }
  return JSON.parse(git(["show", ref + ":" + BUDGETS])) as BudgetsFile;
}

const baseFile = budgetsAt(base);
const headFile = budgetsAt(head);
if (headFile === null) {
  console.error("wire-budget ratchet: " + BUDGETS + " is missing at " + (head ?? "the working tree"));
  process.exit(1);
}
let messages = "";
try {
  messages = git(["log", "--format=%B", base + ".." + (head ?? "HEAD")]);
} catch {
  messages = "";
}
const excused = waivers([messages, process.env.WIRE_BUDGET_PR_BODY ?? ""]);
const { problems, notes } = ratchet(baseFile === null ? null : baseFile.scenarios, headFile.scenarios, excused);
for (const note of notes) console.log("wire-budget ratchet: " + note);
for (const problem of problems) {
  console.error("wire-budget ratchet: " + problem + " (ceilings only go down; add 'Wire-Budget-Raise: <scenario>: <reason>' to a commit or the PR description)");
}
console.log("wire-budget ratchet: " + problems.length + " problem(s) against " + base);
if (problems.length > 0) process.exit(1);
