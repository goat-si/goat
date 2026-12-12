#!/usr/bin/env node
// pnpm report:wire: run the 30-scenario wire-budget test (crates/goat2-host-ws/tests/wire_budget.rs), check its
// report against scripts/metrics/wire/budgets.json (the four assertions again, independently of the Rust test) and
// print the table.
//
//   node scripts/metrics/wire/run.ts                       run, check, print (exit 1 on any violation)
//   node scripts/metrics/wire/run.ts --out <path>          where the report goes (default target/wire-report/report.json)
//   node scripts/metrics/wire/run.ts --no-run --report <p> check a report written earlier
//   node scripts/metrics/wire/run.ts --tighten             lower ceilings to measurement + headroom (never raises)
//   node scripts/metrics/wire/run.ts --bless               set ceilings and floors from the measurement; raising one
//                                                          needs "Wire-Budget-Raise: <scenario>: <reason>" (diff.ts)
import { spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { type BudgetsFile, type Report, bless, table, tighten, violations } from "./lib.ts";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
const budgetsPath = resolve(repoRoot, "scripts/metrics/wire/budgets.json");
// pnpm passes a bare "--" through (pnpm report:wire -- --tighten): it separates nothing here.
const args = process.argv.slice(2).filter((a) => a !== "--");
const flag = (name: string) => args.includes(name);
const value = (name: string) => {
  const at = args.indexOf(name);
  return at >= 0 ? args[at + 1] : undefined;
};
const known = new Set(["--out", "--report", "--no-run", "--tighten", "--bless"]);
const unknown = args.filter((a, i) => (a.startsWith("--") ? !known.has(a) : !["--out", "--report"].includes(args[i - 1] ?? "")));
if (unknown.length > 0 || (flag("--tighten") && flag("--bless"))) {
  console.error("usage: node scripts/metrics/wire/run.ts [--out <path>] [--no-run --report <path>] [--tighten | --bless]");
  process.exit(2);
}

/** The parent environment without a GOAT host's runtime identity (AGENTS.md "Scrub before you spawn"). */
function scrubbedEnv(extra: Record<string, string>): NodeJS.ProcessEnv {
  const env: NodeJS.ProcessEnv = {};
  for (const [key, val] of Object.entries(process.env)) {
    if (/^(GOAT2_|GOAT_|T3CODE_|T3_ACP_MCP_)/.test(key) || key === "ELECTRON_RUN_AS_NODE") continue;
    env[key] = val;
  }
  return { ...env, ...extra };
}

const reportPath = resolve(repoRoot, value("--report") ?? value("--out") ?? "target/wire-report/report.json");
let testFailed = false;
if (!flag("--no-run")) {
  mkdirSync(dirname(reportPath), { recursive: true });
  rmSync(reportPath, { force: true });
  const cargo = spawnSync("cargo", ["test", "-p", "goat2-host-ws", "--test", "wire_budget", "--", "--nocapture"], {
    cwd: repoRoot,
    stdio: "inherit",
    env: scrubbedEnv({ WIRE_REPORT_JSON: reportPath }),
  });
  testFailed = cargo.status !== 0;
}
if (!existsSync(reportPath)) {
  console.error("report:wire: no report at " + reportPath + " (the test did not build or did not reach its report)");
  process.exit(1);
}

const report = JSON.parse(readFileSync(reportPath, "utf8")) as Report;
const file = JSON.parse(readFileSync(budgetsPath, "utf8")) as BudgetsFile;
const found = violations(report.rows, file.scenarios, process.platform);
const summary = table(report.rows, file.scenarios);
console.log("\n" + summary + "\n");
if (process.env.GITHUB_STEP_SUMMARY) {
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, "## Wire budget (" + report.rows.length + " scenarios)\n\n" + summary + "\n");
}

if (flag("--tighten") || flag("--bless")) {
  if (report.rows.some((r) => !r.integrity.ok)) {
    console.error("report:wire: an integrity check failed; budgets left as they are");
    process.exit(1);
  }
  let next = file.scenarios;
  if (flag("--bless")) {
    next = bless(file.scenarios, report.rows);
  } else {
    const t = tighten(file.scenarios, report.rows);
    next = t.budgets;
    for (const change of t.changes) console.log("tightened " + change);
  }
  writeFileSync(budgetsPath, JSON.stringify({ ...file, scenarios: next }, null, 2) + "\n");
  console.log("report:wire: wrote " + budgetsPath);
  process.exit(0);
}

for (const v of found) console.error("violation: " + v);
console.log("report:wire: " + report.rows.length + " scenarios, " + found.length + " violation(s); report " + reportPath);
if (found.length > 0 || testFailed) process.exit(1);
