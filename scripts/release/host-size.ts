#!/usr/bin/env node
// The size ratchet of the shipped host binaries (docs/RELEASE.md "Host binary size"). host-size-budget.json holds a
// ceiling in bytes per release target for goat2-host and goat2. A name that ends in -eh-frame is the size of that
// binary's __eh_frame section, which grows back when a macOS build loses its unwind flags (unwind-flags.sh). A name that
// ends in -fat is the ceiling of that binary when it was built with fat LTO. The plain name is then for the thin build,
// which a Nightly announces when memory is short (build-mac-host.sh, build-linux-host.sh). <dir>/<binary>.form says which one was built. Node
// built-ins only.
//
//   node scripts/release/host-size.ts check --target <target> --bin-dir <dir> [--form fat|thin] [--report-only | --tighten]
//       the binaries in <dir> against their ceilings. --report-only warns and passes. --tighten lowers each ceiling to
//       the size plus 3% and never raises one. --form names the form for a folder without a .form file, such as an
//       unpacked server archive.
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
const EH_FRAME = "-eh-frame";
const FAT = "-fat";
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

/** The budget with one ceiling per binary: the -fat one for a binary built with fat LTO, else the plain one. */
export function budgetForForms(budget: SizeBudget, target: string, isFat: (binary: string) => boolean): SizeBudget {
  const ceilings = ceilingsOf(budget, target);
  const kept = Object.entries(ceilings).filter(([name]) =>
    name.endsWith(FAT) ? isFat(name.slice(0, -FAT.length)) : ceilings[name + FAT] === undefined || !isFat(name));
  return { ...budget, [target]: Object.fromEntries(kept) };
}

/** What build-mac-host.sh or build-linux-host.sh wrote beside the binary, or null without the file. It must describe this very binary. */
export function builtForm(binDir: string, binary: string): "fat" | "thin" | "thin-fallback" | null {
  const path = NodePath.join(binDir, binary);
  if (!NodeFS.existsSync(path + ".form")) return null;
  const [, form, size] = /^(fat|thin|thin-fallback) (\d+)\n$/.exec(NodeFS.readFileSync(path + ".form", "utf8")) ?? [];
  if (form === undefined) throw new Error(path + ".form is not readable");
  const actual = NodeFS.statSync(path, { throwIfNoEntry: false })?.size;
  if (actual !== Number(size)) throw new Error(path + ".form describes a binary of " + size + " bytes, and this one has " + actual);
  return form as "fat" | "thin" | "thin-fallback";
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

/** Bytes of __TEXT,__eh_frame in a thin 64-bit Mach-O file, 0 when it has none. */
export function machoEhFrameSize(path: string): number {
  const fd = NodeFS.openSync(path, "r");
  try {
    const read = (length: number, position: number): Buffer => {
      const buffer = Buffer.alloc(length);
      if (NodeFS.readSync(fd, buffer, 0, length, position) !== length) throw new Error(path + " is cut short");
      return buffer;
    };
    const header = read(32, 0);
    if (header.readUInt32LE(0) !== 0xfeedfacf) throw new Error(path + " is not a thin 64-bit Mach-O file");
    const commands = read(header.readUInt32LE(20), 32);
    const name = (at: number) => commands.toString("latin1", at, at + 16).replace(/\0+$/, "");
    for (let at = 0, left = header.readUInt32LE(16); left > 0; left--, at += commands.readUInt32LE(at + 4)) {
      if (commands.readUInt32LE(at) !== 0x19) continue; // LC_SEGMENT_64
      for (let section = at + 72, more = commands.readUInt32LE(at + 64); more > 0; more--, section += 80) {
        if (name(section) === "__eh_frame" && name(section + 16) === "__TEXT") return Number(commands.readBigUInt64LE(section + 40));
      }
    }
    return 0;
  } finally {
    NodeFS.closeSync(fd);
  }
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
  const given = options(args, ["--target", "--bin-dir", "--form"], ["--report-only", "--tighten"]);
  const target = given.get("--target");
  const binDir = given.get("--bin-dir");
  if (target === undefined || binDir === undefined) throw new Error("check needs --target and --bin-dir");
  const path = NodePath.join(import.meta.dirname, "host-size-budget.json");
  const budget = parseBudget(NodeFS.readFileSync(path, "utf8"));
  const named = given.get("--form");
  if (named !== undefined && named !== "fat" && named !== "thin") throw new Error("--form must be fat or thin");
  const forms = new Map<string, "fat" | "thin" | "thin-fallback">();
  for (const name of Object.keys(ceilingsOf(budget, target)).filter((name) => name.endsWith(FAT))) {
    const binary = name.slice(0, -FAT.length);
    const form = builtForm(binDir, binary) ?? named;
    // Without this, --tighten on the archive of a fat build would lower the ceiling the thin fallback needs.
    if (form === undefined && given.has("--tighten")) throw new Error("--tighten needs --form fat or --form thin: nothing in " + binDir + " says how " + binary + " was built");
    forms.set(binary, form ?? "thin");
  }
  const checked = budgetForForms(budget, target, (binary) => forms.get(binary) === "fat");
  const sizes: Sizes = {};
  for (const binary of Object.keys(ceilingsOf(checked, target))) {
    if (binary.endsWith(EH_FRAME)) {
      const path = NodePath.join(binDir, binary.slice(0, -EH_FRAME.length));
      if (NodeFS.existsSync(path)) sizes[binary] = machoEhFrameSize(path);
      continue;
    }
    const file = binary.endsWith(FAT) ? binary.slice(0, -FAT.length) : binary;
    const stat = [file, file + ".exe"].map((name) => NodeFS.statSync(NodePath.join(binDir, name), { throwIfNoEntry: false })).find((found) => found?.isFile());
    if (stat) sizes[binary] = stat.size;
  }
  const { problems, lines } = checkSizes(checked, target, sizes);
  for (const [binary, form] of forms) {
    const words = { fat: "fat LTO", thin: "thin LTO", "thin-fallback": "the announced fallback of a build without enough memory for fat LTO" }[form];
    lines.unshift(target + "/" + binary + " was built with " + words);
  }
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
