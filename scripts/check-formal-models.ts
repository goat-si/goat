#!/usr/bin/env node
// Runs TLC on the state kernel models in formal/tla (formal/README.md):
//   1. every model against its invariants,
//   2. every positive trace against its model: TLC must finish without an error,
//   3. every negative trace: TLC must stop with a deadlock at the line before the mutated one.
//
//   node scripts/check-formal-models.ts <tla2tools.jar> [model...]
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";
import { KERNELS, parseTrace, toTlaModule } from "./formal-traces/check.ts";

const ROOT = NodeURL.fileURLToPath(new URL("..", import.meta.url));
const MODELS = NodePath.join(ROOT, "formal", "tla");
const TRACES = NodePath.join(ROOT, "formal", "traces");
/** TLC's exit code for a deadlock. Broken settings, evaluation errors and broken invariants have other codes. */
const DEADLOCK = 11;

const [jar, ...only] = process.argv.slice(2);
if (jar === undefined || !NodeFS.existsSync(jar)) {
  console.error("usage: node scripts/check-formal-models.ts <tla2tools.jar> [model...]");
  process.exit(2);
}
const jarPath = NodePath.resolve(jar);
const known = Object.values(KERNELS).map(({ model }) => model);
const unknown = only.filter((model) => !known.includes(model));
if (unknown.length > 0) {
  console.error(`unknown model ${unknown.join(", ")}; known: ${known.join(", ")}`);
  process.exit(2);
}
const scratch = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-tlc-"));
let failed = false;

function tlc(folder: string, model: string): { readonly status: number | null; readonly output: string } {
  const args = ["-XX:+UseParallelGC", "-cp", jarPath, "tlc2.TLC", "-workers", "auto", "-metadir", NodePath.join(folder, "states"), model];
  const run = NodeChild.spawnSync("java", args, { cwd: folder, encoding: "utf8", windowsHide: true, maxBuffer: 64 * 1024 * 1024 });
  if (run.error) throw run.error;
  return { status: run.status, output: run.stdout + run.stderr };
}

function report(ok: boolean, what: string, output: string): void {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) {
    console.log(output.split("\n").slice(-60).join("\n"));
    failed = true;
  }
}

/** The last line of the trace that TLC could replay. */
function lastLine(output: string): number {
  return Math.max(0, ...[...output.matchAll(/^(?:\/\\ )?line = (\d+)$/gm)].map((match) => Number(match[1])));
}

/** How many distinct states a finished run found. */
function distinctStates(output: string): number {
  return Number(/(\d+) distinct states found, 0 states left/.exec(output)?.[1] ?? 0);
}

function replay(kernel: string, model: string, kind: "positive" | "negative"): ReturnType<typeof tlc> & { readonly lines: number } {
  const folder = NodeFS.mkdtempSync(NodePath.join(scratch, `${kind}-`));
  for (const file of [`${model}.tla`, `${model}Trace.tla`, `${model}Trace.cfg`]) {
    NodeFS.copyFileSync(NodePath.join(MODELS, file), NodePath.join(folder, file));
  }
  const text = NodeFS.readFileSync(NodePath.join(TRACES, kind, `${kernel}.ndjson`), "utf8");
  const events = parseTrace(text);
  NodeFS.writeFileSync(NodePath.join(folder, "TraceData.tla"), toTlaModule(events));
  return { ...tlc(folder, `${model}Trace`), lines: events.length };
}

try {
  const expected = JSON.parse(NodeFS.readFileSync(NodePath.join(TRACES, "negative", "expected.json"), "utf8")) as Record<
    string,
    { readonly line: number }
  >;
  for (const [kernel, { model }] of Object.entries(KERNELS)) {
    if (only.length > 0 && !only.includes(model)) continue;
    const folder = NodeFS.mkdtempSync(NodePath.join(scratch, "model-"));
    for (const file of [`${model}.tla`, `${model}.cfg`]) {
      NodeFS.copyFileSync(NodePath.join(MODELS, file), NodePath.join(folder, file));
    }
    const checked = tlc(folder, model);
    const states = distinctStates(checked.output);
    report(checked.status === 0 && states > 1, `${model}: ${states} distinct states`, checked.output);

    const positive = replay(kernel, model, "positive");
    // One state per line. TLC also exits 0 when the first line fits no state at all, and then it finds none.
    const replayed = distinctStates(positive.output);
    const whole = positive.status === 0 && replayed === positive.lines;
    report(whole, `${model}: positive trace, ${replayed} of ${positive.lines} lines replayed`, positive.output);

    const line = expected[kernel]?.line ?? 0;
    const negative = replay(kernel, model, "negative");
    const stopped = lastLine(negative.output);
    const caught = negative.status === DEADLOCK && line > 1 && stopped === line - 1;
    report(caught, `${model}: negative trace refused at line ${stopped + 1} (exit ${negative.status})`, negative.output);
  }
} finally {
  NodeFS.rmSync(scratch, { recursive: true, force: true });
}
process.exitCode = failed ? 1 : 0;
