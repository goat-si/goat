#!/usr/bin/env node
// The size ratchet of the shipped host binaries (docs/RELEASE.md "Host binary size"). host-size-budget.json holds a
// ceiling in bytes per release target for goat2-host and goat2. Node built-ins only.
//
//   node scripts/release/host-size.ts check --target <target> --bin-dir <dir> [--report-only | --tighten]
//       the binaries in <dir> against their ceilings. --report-only warns and passes. --tighten lowers each ceiling to
//       the size plus 3% and never raises one.
//   node scripts/release/host-size.ts diff --base <git-ref> [--head <git-ref>]
//       fails on a raised or removed ceiling without a "Host-Size-Raise: <target>/<binary>: <reason>" line in a commit
//       message of <base>..<head> or in the pull request description (HOST_SIZE_PR_BODY).
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

/** Bytes by binary, by release target. */
export type SizeBudget = Record<string, Record<string, number>>;
export type Sizes = Record<string, number>;

const BUDGET = "scripts/release/host-size-budget.json";
const HEADROOM = 1.03;
const bytes = (size: number) => size.toLocaleString("en-US");

export function parseBudget(text: string): SizeBudget {
  const value = JSON.parse(text) as unknown;
  const isRecord = (item: unknown): item is Record<string, unknown> => typeof item === "object" && item !== null && !Array.isArray(item);
  const fine = isRecord(value) && Object.values(value).every((sizes) =>
    isRecord(sizes) && Object.values(sizes).every((size) => typeof size === "number" && Number.isSafeInteger(size) && size > 0));
  if (!fine) throw new Error("host-size-budget.json must hold a positive byte count per target and binary");
  return value as SizeBudget;
}

function ceilingsOf(budget: SizeBudget, target: string): Sizes {
  const ceilings = budget[target];
  if (ceilings === undefined) throw new Error("host-size-budget.json has no ceilings for " + target);
  return ceilings;
}

export function checkSizes(budget: SizeBudget, target: string, sizes: Sizes): { problems: string[]; lines: string[] } {
  const problems: string[] = [];
  const lines: string[] = [];
  for (const [binary, ceiling] of Object.entries(ceilingsOf(budget, target))) {
    const name = target + "/" + binary;
    const size = sizes[binary];
    if (size === undefined) {
      problems.push(name + ": " + binary + " was not built");
      continue;
    }
    lines.push(name + " is " + bytes(size) + " bytes (" + ((size / ceiling) * 100).toFixed(1) + "% of its ceiling)");
    if (size > ceiling) problems.push(name + " is " + bytes(size) + " bytes, " + bytes(size - ceiling) + " over its ceiling of " + bytes(ceiling));
  }
  return { problems, lines };
}

export function tightenSizes(budget: SizeBudget, target: string, sizes: Sizes): SizeBudget {
  const lowered = Object.entries(ceilingsOf(budget, target)).map(([binary, ceiling]) => {
    const size = sizes[binary];
    return [binary, size === undefined ? ceiling : Math.min(ceiling, Math.ceil(size * HEADROOM))] as const;
  });
  return { ...budget, [target]: Object.fromEntries(lowered) };
}

export function sizeWaivers(texts: readonly string[]): Set<string> {
  return new Set(texts.flatMap((text) =>
    [...text.matchAll(/^[ \t]*Host-Size-Raise:[ \t]*([a-z0-9-]+\/[a-z0-9-]+)[ \t]*:[ \t]*\S.*$/gm)].map((match) => match[1] as string)));
}

/** What the head budget loosens against the base one. A base without the file (null) has nothing to compare. */
export function ratchetSizes(base: SizeBudget | null, head: SizeBudget, waived: ReadonlySet<string>): string[] {
  return Object.entries(base ?? {}).flatMap(([target, ceilings]) =>
    Object.entries(ceilings).flatMap(([binary, before]) => {
      const name = target + "/" + binary;
      const after = head[target]?.[binary];
      if (waived.has(name) || (after !== undefined && after <= before)) return [];
      return [after === undefined ? name + ": ceiling removed" : name + ": ceiling raised from " + bytes(before) + " to " + bytes(after)];
    }));
}

function options(args: readonly string[], values: readonly string[], flags: readonly string[]): Map<string, string> {
  const found = new Map<string, string>();
  for (let i = 0; i < args.length; i++) {
    const name = args[i] as string;
    const value = args[i + 1];
    if (flags.includes(name)) found.set(name, "true");
    else if (values.includes(name) && value !== undefined) {
      found.set(name, value);
      i++;
    } else throw new Error("unexpected argument " + name);
  }
  return found;
}

function check(args: readonly string[]): number {
  const given = options(args, ["--target", "--bin-dir"], ["--report-only", "--tighten"]);
  const target = given.get("--target");
  const binDir = given.get("--bin-dir");
  if (target === undefined || binDir === undefined) throw new Error("check needs --target and --bin-dir");
  const path = NodePath.join(import.meta.dirname, "host-size-budget.json");
  const budget = parseBudget(NodeFS.readFileSync(path, "utf8"));
  const sizes: Sizes = {};
  for (const binary of Object.keys(ceilingsOf(budget, target))) {
    const stat = [binary, binary + ".exe"].map((name) => NodeFS.statSync(NodePath.join(binDir, name), { throwIfNoEntry: false })).find((found) => found?.isFile());
    if (stat) sizes[binary] = stat.size;
  }
  const { problems, lines } = checkSizes(budget, target, sizes);
  for (const line of lines) console.log(line);
  if (process.env["GITHUB_STEP_SUMMARY"]) NodeFS.appendFileSync(process.env["GITHUB_STEP_SUMMARY"], lines.map((line) => "- " + line + "\n").join(""));
  const reportOnly = given.has("--report-only");
  for (const problem of problems) {
    console.log((reportOnly ? "::warning::" : "::error::") + problem + ". Make it smaller, or raise the ceiling in " + BUDGET + " with a Host-Size-Raise line (docs/RELEASE.md).");
  }
  if (given.has("--tighten")) NodeFS.writeFileSync(path, JSON.stringify(tightenSizes(budget, target, sizes), null, 2) + "\n");
  return problems.length > 0 && !reportOnly ? 1 : 0;
}

function diff(args: readonly string[]): number {
  const given = options(args, ["--base", "--head"], []);
  const base = given.get("--base");
  const head = given.get("--head") ?? "HEAD";
  if (base === undefined) throw new Error("diff needs --base");
  const git = (...gitArgs: string[]) => NodeChild.spawnSync("git", gitArgs, { encoding: "utf8" });
  const budgetAt = (ref: string): SizeBudget | null => {
    // A commit that is not here must never read as "the file is new", which would let every raise through.
    if (git("rev-parse", "--verify", "--quiet", ref + "^{commit}").status !== 0) throw new Error(ref + " is not a commit in this checkout");
    if (git("cat-file", "-e", ref + ":" + BUDGET).status !== 0) return null;
    return parseBudget(git("show", ref + ":" + BUDGET).stdout);
  };
  const messages = git("log", "--format=%B", base + ".." + head).stdout;
  const problems = ratchetSizes(budgetAt(base), budgetAt(head) ?? {}, sizeWaivers([messages, process.env["HOST_SIZE_PR_BODY"] ?? ""]));
  for (const problem of problems) console.log("::error::" + problem + ". Ceilings only go down without a line 'Host-Size-Raise: <target>/<binary>: <reason>' in a commit or the pull request text.");
  console.log("host size ratchet: " + problems.length + " problem(s) against " + base);
  return problems.length > 0 ? 1 : 0;
}

if (import.meta.main) {
  const [command, ...args] = process.argv.slice(2);
  try {
    if (command === "check") process.exitCode = check(args);
    else if (command === "diff") process.exitCode = diff(args);
    else throw new Error("usage: host-size.ts check|diff (see the top of this file)");
  } catch (error) {
    console.error("host-size: " + (error instanceof Error ? error.message : String(error)));
    process.exitCode = command === "diff" ? 1 : 2;
  }
}
