// Reads the release workflows' YAML as text for their structure tests (signpath-workflows.test.ts, windows-pen-parallel.test.ts):
// jobs, steps, matrix legs, and the values of their own expressions.
import * as NodeAssert from "node:assert/strict";

// These helpers evaluate the workflows' own if/runs-on/env expressions (the small subset they use).
export type ReleaseVars = { LIDGE_RUNNERS: string; GOAT2_SIGNPATH_ENABLED: string; GOAT2_WINDOWS_HOSTED_XBUILD?: string; GOAT2_WINDOWS_PARALLEL_PEN?: string };
export type MatrixLeg = Record<string, string | boolean>;
export type ExpressionContext = {
  vars: ReleaseVars;
  matrix?: MatrixLeg;
  outputs?: Record<string, string>;
  results?: Record<string, string>;
  env?: Record<string, string>;
  runnerEnvironment?: string;
};

export const RELEASE_YML_URL = new URL("../../.github/workflows/goat2-release.yml", import.meta.url);
export const WINDOWS_YML_URL = new URL("../../.github/workflows/goat2-windows-release.yml", import.meta.url);
export const SIGNPATH_SUBMIT_ACTION = "signpath/github-action-submit-signing-request@a2c5b60d9c75f073142b653c354b632eedce097b";

export const CI_YML_URL = new URL("../../.github/workflows/ci.yml", import.meta.url);
// A cross-build leg is one job (part all) or two parallel ones (part host: goat2-host; part aux: the other three).
export const XBUILD_PART_SETS = [["all"], ["host", "aux"]];
export const CLI_BINARIES = ["goat2-host", "goat2", "goat2-acp-mcp-bridge", "goat2-screen-cell"];
// Swatinem/rust-cache v2.9.3 hashes the env vars with these prefixes (and every installed toolchain) into its key.
export const RUST_CACHE_ENV_PREFIXES = ["CARGO", "CC", "CFLAGS", "CXX", "CMAKE", "RUST"];

/** A job's own env: block (not a step's). */
export function jobEnv(block: string): Map<string, string> {
  const env = new Map<string, string>();
  const body = /\n    env:\n((?:      .*\n)+)/.exec(block)?.[1] ?? "";
  for (const line of body.split("\n")) {
    const entry = /^      ([A-Z0-9_]+): (.*)$/.exec(line);
    if (entry) env.set(entry[1] as string, entry[2] as string);
  }
  return env;
}

export function stepUses(step: string): string {
  return /\n        uses: (\S+)/.exec(step)?.[1] ?? "";
}

/** A step's with: inputs, in order. */
export function stepWith(step: string): Map<string, string> {
  const inputs = new Map<string, string>();
  const start = step.indexOf("\n        with:\n");
  if (start < 0) return inputs;
  for (const line of step.slice(start + "\n        with:\n".length).split("\n")) {
    const entry = /^          ([a-z-]+): (.*)$/.exec(line);
    if (!entry) break;
    inputs.set(entry[1] as string, entry[2] as string);
  }
  return inputs;
}

/** A step's run: | script, unindented. */
export function stepScript(step: string): string {
  const run = /\n        run: \|\n((?:          .*\n?|\n)+)$/.exec(step + "\n")?.[1];
  NodeAssert.ok(run, "missing run block");
  return run.split("\n").map((line) => line.replace(/^          /, "")).join("\n");
}

export function workflowJobs(yml: string): Map<string, string> {
  const jobs = yml.slice(yml.indexOf("\njobs:\n"));
  const blocks = new Map<string, string>();
  for (const block of jobs.split(/\n(?=  [a-z0-9_-]+:\n)/).slice(1)) {
    const id = /^  ([a-z0-9_-]+):\n/.exec(block)?.[1];
    if (id) blocks.set(id, block);
  }
  return blocks;
}

export function releaseJobBlock(yml: string, id: string): string {
  const block = workflowJobs(yml).get(id);
  NodeAssert.ok(block, "workflow has no job " + id);
  return block;
}

export function matrixInclude(block: string): MatrixLeg[] {
  const lines = block.slice(block.indexOf("\n        include:\n") + 1).split("\n").slice(1);
  const legs: MatrixLeg[] = [];
  for (const line of lines) {
    if (/^\s*#/.test(line) || line.trim() === "") continue;
    const entry = /^          (- |  )([a-z_]+): (.*)$/.exec(line);
    if (!entry) break;
    if (entry[1] === "- ") legs.push({});
    const raw = (entry[3] ?? "").trim();
    const value = raw === "true" ? true : raw === "false" ? false : raw.replace(/^"(.*)"$/, "$1");
    (legs[legs.length - 1] as MatrixLeg)[entry[2] as string] = value;
  }
  NodeAssert.ok(legs.length > 0, "no matrix include list");
  return legs;
}

export function evalWorkflowExpression(
  source: string,
  context: ExpressionContext,
  // An if: is always an expression, with or without the ${{ }} wrapper.
  isCondition = false,
): unknown {
  const expression = /^\$\{\{ (.+) \}\}$/.exec(source.trim())?.[1] ?? (isCondition ? source.trim() : undefined);
  if (expression === undefined) {
    // A literal: a YAML flow list of labels, or a plain string.
    const list = /^\[(.*)\]$/.exec(source.trim())?.[1];
    return list === undefined ? source.trim() : list.split(",").map((item) => item.trim());
  }
  const js = expression
    .replace(/!cancelled\(\)/g, "true")
    .replace(/fromJSON\(/g, "JSON.parse(")
    .replace(/ == /g, " === ")
    .replace(/ != /g, " !== ")
    .replace(/\bneeds\.prepare\.outputs\.([a-z_]+)/g, (_, name: string) => JSON.stringify(context.outputs?.[name] ?? ""))
    .replace(/\bneeds\.([a-z_]+)\.result\b/g, (_, job: string) => JSON.stringify(context.results?.[job] ?? "success"))
    .replace(/\bvars\.([A-Z0-9_]+)/g, (_, name: string) => JSON.stringify((context.vars as Record<string, string>)[name] ?? ""))
    .replace(/\bmatrix\.([a-z_]+)/g, (_, name: string) => JSON.stringify(context.matrix?.[name] ?? ""))
    .replace(/\brunner\.environment\b/g, () => JSON.stringify(context.runnerEnvironment ?? "github-hosted"))
    .replace(/\benv\.([A-Z0-9_]+)/g, (_, name: string) => JSON.stringify(context.env?.[name] ?? ""));
  NodeAssert.doesNotMatch(js, /\b(?:env|github|secrets|steps|runner|inputs|needs)\./, "unsupported context in " + source);
  return new Function("return (" + js + ");")();
}

export function jobField(block: string, indent: string, field: string): string {
  const value = new RegExp("\\n" + indent + field + ": (.+)\\n").exec(block)?.[1];
  NodeAssert.ok(value, "missing " + field);
  return value;
}

/** The steps of a job by name: each step's text from its "- name:" line, without the comments that follow it. */
export function jobSteps(block: string): Map<string, string> {
  const steps = new Map<string, string>();
  const body = block.slice(block.indexOf("\n    steps:\n") + "\n    steps:\n".length);
  for (const chunk of body.split(/\n(?=      - name: )/)) {
    const name = /^      - name: (.+)$/m.exec(chunk)?.[1];
    if (!name || !chunk.startsWith("      - name: ")) continue;
    const lines = chunk.split("\n");
    while (lines.length > 0 && /^\s*(#.*)?$/.test(lines[lines.length - 1] ?? "")) lines.pop();
    NodeAssert.ok(!steps.has(name), "duplicate step name " + name);
    steps.set(name, lines.join("\n"));
  }
  return steps;
}

export const GITHUB_HOSTED_LABELS = new Set(["ubuntu-24.04", "ubuntu-24.04-arm", "windows-2025", "windows-11-arm"]);

export function isGithubHosted(runsOn: unknown): boolean {
  return typeof runsOn === "string" && GITHUB_HOSTED_LABELS.has(runsOn);
}
