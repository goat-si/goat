#!/usr/bin/env node
// Manual timing probe for Rule 3 of the rich-content regex audit. It measures wall-clock time, so it is a discovery
// tool only: no CI job, test or check runs it, and no gate reads its numbers (scripts/check-regex-linear.ts is the
// static gate). It times a regex on prefix + pump repeated + tail, one pump copy more per step up to 64 characters
// (stopping past 200 ms, which is how an exponential shape shows), then at about 256, 1,000, 4,000 and 16,000
// characters (stopping past 1.5 s), and at 64,000 when 16,000 already grows quadratically under 5 ms. A regex counts
// as super-linear when a step passes its stop time, or t(16k) >= 5 ms and t(16k) / t(4k) >= 6 (the Phase 1 rule), or
// the same holds between 16k and 64k.
//
//   node scripts/regex-linear-probe.ts                     probe every regex the static check flags, with its pumps
//   node scripts/regex-linear-probe.ts --all               also probe the allowed ones (regex-linear-ok comments)
//   node scripts/regex-linear-probe.ts --manifest <file>   probe a manifest: {cases: [{file, line, source, flags,
//                                                          probes: [{prefix, repeat, tail}]}]} (the Phase 1 format)
//   node scripts/regex-linear-probe.ts --json              print the results as JSON
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import { analyzeRegexLinearityAll } from "./lib/regex-linear-analyze.ts";
import { scanRegexLinearRepo } from "./lib/regex-linear-scan.ts";

interface Probe {
  readonly prefix: string;
  readonly repeat: string;
  readonly tail: string;
}

interface Target {
  readonly site: string;
  readonly source: string;
  readonly flags: string;
  readonly probes: readonly Probe[];
}

const TAILS = ["", "\u0001", "\n", "!", " ", "x", "\nx\n", "\n!", "!\n", "\r", "\u2028", "\n\n", '"', ">", ")", "]", "-->", "\\", "'"];
const repoRoot = NodePath.resolve(fileURLToPath(new URL(".", import.meta.url)), "..");
const argv = process.argv.slice(2);
const manifestIndex = argv.indexOf("--manifest");

function pumpProbes(source: string, flags: string): Probe[] {
  const out: Probe[] = [];
  for (const finding of analyzeRegexLinearityAll(source, flags)) {
    if (finding.pump === "") continue;
    for (const prefix of new Set([finding.prefix, "", " ", "\n", "-", "a"])) for (const tail of TAILS) out.push({ prefix, repeat: finding.pump, tail });
  }
  return out;
}

function targets(): Target[] {
  if (manifestIndex >= 0) {
    const manifestPath = argv[manifestIndex + 1];
    if (manifestPath === undefined) throw new Error("regex-linear-probe: --manifest needs a file");
    const manifest = JSON.parse(NodeFS.readFileSync(manifestPath, "utf8")) as {
      cases: { file: string; line: number; source: string; flags: string; probes: Probe[] }[];
    };
    return manifest.cases.map((c) => ({ site: c.file + ":" + c.line, source: c.source, flags: c.flags, probes: c.probes }));
  }
  const report = scanRegexLinearRepo(repoRoot);
  const flagged = argv.includes("--all") ? [...report.violations, ...report.allowed] : report.violations;
  return flagged.map((v) => ({ site: v.file + ":" + v.line, source: v.source, flags: v.flags, probes: pumpProbes(v.source, v.flags) }));
}

function input(probe: Probe, length: number): string {
  const count = Math.max(1, Math.floor((length - probe.prefix.length) / Math.max(1, probe.repeat.length)));
  return probe.prefix + probe.repeat.repeat(count) + probe.tail;
}

function time(re: RegExp, text: string): number {
  re.lastIndex = 0;
  const start = performance.now();
  if (re.global) text.replace(re, "");
  else re.test(text);
  return performance.now() - start;
}

const LENGTHS = [256, 1000, 4000, 16000];
const STEP_STOP_MS = 200;
const STOP_MS = 1500;

interface Timing extends Probe {
  /** Milliseconds by input length; a length over the stop time ends the run. */
  readonly times: Readonly<Record<number, number>>;
  readonly blowup: boolean;
  readonly superLinear: boolean;
  readonly score: number;
}

function measure(re: RegExp, probe: Probe): Timing {
  const times: Record<number, number> = {};
  // Up to 64 characters, one more pump copy per step: an exponential shape at most doubles or so per step, so no
  // single call runs far past the stop time.
  for (let copies = 1; probe.prefix.length + copies * probe.repeat.length <= 64; copies++) {
    const text = probe.prefix + probe.repeat.repeat(copies) + probe.tail;
    const ms = time(re, text);
    times[text.length] = ms;
    if (ms > STEP_STOP_MS) return { ...probe, times, blowup: true, superLinear: true, score: Number.POSITIVE_INFINITY };
  }
  for (const length of LENGTHS) {
    const ms = time(re, input(probe, length));
    times[length] = ms;
    if (ms > STOP_MS) return { ...probe, times, blowup: true, superLinear: true, score: Number.POSITIVE_INFINITY };
  }
  const ms = (length: number) => times[length] ?? 0;
  const quadratic = (a: number, b: number) => ms(b) >= 5 && ms(b) / Math.max(ms(a), 0.001) >= 6;
  if (ms(16000) < 5 && ms(16000) / Math.max(ms(4000), 0.001) >= 6) times[64000] = time(re, input(probe, 64000));
  const superLinear = quadratic(4000, 16000) || (times[64000] !== undefined && quadratic(16000, 64000));
  return { ...probe, times, blowup: false, superLinear, score: times[64000] ?? ms(16000) };
}

function line(result: { site: string; source: string; flags: string; superLinear: boolean; worst: Timing | null }): string {
  const w = result.worst;
  const times = w ? Object.entries(w.times).map(([length, ms]) => length + "=" + ms.toFixed(2) + "ms").join(" ") : "no probe";
  const probe = w ? " probe=" + JSON.stringify(w.prefix) + "+" + JSON.stringify(w.repeat) + "*n+" + JSON.stringify(w.tail) : "";
  return (result.superLinear ? "SUPER-LINEAR " : "linear       ") + result.site + " /" + result.source.slice(0, 80) + "/" + result.flags + "  " + times + probe;
}

const json = argv.includes("--json");
const results = [];
for (const target of targets()) {
  const re = new RegExp(target.source, target.flags);
  let worst: Timing | null = null;
  for (const probe of target.probes) {
    const timing = measure(re, probe);
    if (worst === null || (timing.superLinear && !worst.superLinear) || (timing.superLinear === worst.superLinear && timing.score > worst.score)) worst = timing;
    // The first super-linear probe settles the regex.
    if (timing.superLinear) break;
  }
  const result = { ...target, probes: target.probes.length, superLinear: worst?.superLinear ?? false, worst };
  results.push(result);
  if (!json) console.log(line(result));
}
if (json) console.log(JSON.stringify(results, null, 1));
else console.log(results.filter((r) => r.superLinear).length + " of " + results.length + " probed regexes are super-linear on this engine (" + process.version + ")");
