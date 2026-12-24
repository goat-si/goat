import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";
import * as NodeURL from "node:url";
import { checkTrace, KERNELS, parseTrace, toTlaModule } from "./formal-traces/check.ts";
import { kaniProblems, kaniSources } from "./formal-traces/kani.ts";
import { TraceFormatError, type Fields, type TraceEvent, type Value } from "./formal-traces/types.ts";

const ROOT = NodeURL.fileURLToPath(new URL("..", import.meta.url));
const trace = (kind: "positive" | "negative", kernel: string): string =>
  NodePath.join(ROOT, "formal", "traces", kind, `${kernel}.ndjson`);
const read = (path: string): string => NodeFS.readFileSync(path, "utf8");
const positive = (kernel: string): readonly TraceEvent[] => parseTrace(read(trace("positive", kernel)));
const EXPECTED = JSON.parse(read(NodePath.join(ROOT, "formal", "traces", "negative", "expected.json"))) as Record<
  string,
  { readonly line: number; readonly invariant: string }
>;

interface Change {
  readonly out?: string;
  readonly args?: Fields;
  readonly post?: Fields;
}

/** The positive trace with one line changed. */
function changed(kernel: string, line: number, change: Change): readonly TraceEvent[] {
  return positive(kernel).map((event) =>
    event.step !== line - 1
      ? event
      : {
          ...event,
          out: change.out ?? event.out,
          args: { ...event.args, ...change.args },
          post: { ...event.post, ...change.post },
        },
  );
}

NodeTest.test("every positive trace follows the rules", () => {
  for (const kernel of Object.keys(KERNELS)) NodeAssert.equal(checkTrace(positive(kernel)), undefined, kernel);
});

NodeTest.test("each negative trace is one changed line, caught there by the named invariant", () => {
  NodeAssert.deepEqual(Object.keys(EXPECTED).sort(), Object.keys(KERNELS).sort());
  for (const [kernel, { line, invariant }] of Object.entries(EXPECTED)) {
    const [good, bad] = [read(trace("positive", kernel)), read(trace("negative", kernel))].map((text) => text.split(/\r?\n/));
    NodeAssert.equal(good?.length, bad?.length, kernel);
    NodeAssert.deepEqual(good?.flatMap((text, i) => (text === bad?.[i] ? [] : [i + 1])), [line], kernel);
    const violation = checkTrace(parseTrace(read(trace("negative", kernel))));
    NodeAssert.deepEqual([violation?.line, violation?.invariant], [line, invariant], kernel);
  }
});

/** One lie per invariant. Several leave the state plausible, so only that invariant can say what is wrong. */
const LIES: readonly (readonly [kernel: string, line: number, invariant: string, change: Change])[] = [
  ["pen_liveness_preimage", 11, "StallIsNotDeath", { out: "dead" }],
  ["pen_liveness_preimage", 11, "StallIsNotDeath", { out: "alive", post: { unanswered: 1_000 } }],
  ["pen_liveness_preimage", 10, "DeadNeedsFullTimeout", { out: "dead" }],
  ["pen_liveness_preimage", 5, "AnchorIsKept", { post: { unanswered: 0, mono: 1_600, wall: 1_600 } }],
  ["pen_liveness_preimage", 14, "NoEvictionWithoutPreimage", { out: "replaced", post: { bound: "c2" } }],
  ["hub_lease", 4, "NoGrantWhileLive", { out: "granted", post: { holder: "b", seq: 2, fence: 2, expires: 1_110 } }],
  ["hub_lease", 8, "TakeoverWaits", { out: "granted", post: { holder: "b", seq: 2, fence: 5 } }],
  // A wait timed against the lease before this one.
  ["hub_lease", 10, "TakeoverWaits", { out: "granted", post: { holder: "b", seq: 3, fence: 7 } }],
  ["hub_lease", 25, "FenceGrows", { out: "granted", post: { seq: 5, expires: 5_300 } }],
  ["hub_lease", 5, "RenewalKeepsLease", { post: { expires: 1_099 } }],
  ["hub_lease", 22, "CheckNeedsLiveLease", { out: "live", args: { left: 1 } }],
  ["hub_lease", 20, "TimeLeftWithinWait", { post: { expires: 5_101 } }],
  ["worktree_path_guard", 7, "NoTraversal", { out: "accepted", post: { names: 2 } }],
  ["worktree_path_guard", 8, "NoTraversal", { out: "accepted", post: { names: 2 } }],
  ["worktree_path_guard", 15, "NoGitDirectory", { out: "accepted", post: { names: 2 } }],
  ["worktree_path_guard", 22, "ManagedIsTwoLevels", { out: "managed", post: { names: 2 } }],
  ["worktree_path_guard", 7, "ParsedFieldsMatch", { args: { kinds: ["name", "name", "name", "name"] } }],
  ["ws_z1_codec", 10, "OutputWithinDeclared", { out: "accepted", post: { phase: "decoding", produced: 1_001 } }],
  ["ws_z1_codec", 25, "DeclaredWithinCap", { out: "ok", post: { phase: "decoding", declared: 8_388_609 } }],
  ["ws_z1_codec", 24, "DeclaredWithinCap", { out: "ok", post: { phase: "decoding", declared: 101 } }],
  ["ws_z1_codec", 14, "CompleteIsExact", { out: "complete", post: { phase: "idle" } }],
  ["ws_z1_codec", 29, "NoForbiddenCompression", { out: "zstd_dict" }],
  ["ws_z1_codec", 24, "ParsedFieldsMatch", { args: { declared: 1 } }],
  ["ws_z1_codec", 2, "ParsedFieldsMatch", { args: { header: "5a310100000003e9" } }],
  ["replay_ring", 7, "WithinBounds", { post: { bytes: 53, costs: [12, 13, 14, 14] } }],
  ["replay_ring", 9, "NoSilentGap", { out: "resumed", post: { sent: [3, 4, 5] } }],
  ["replay_ring", 8, "NoSilentGap", { post: { sent: [3, 5] } }],
  ["replay_ring", 13, "SequenceIsConsecutive", { out: "kept", post: { last: 7 } }],
];

NodeTest.test("every invariant catches a lie of its own", () => {
  for (const [kernel, line, invariant, change] of LIES) {
    const violation = checkTrace(changed(kernel, line, change));
    NodeAssert.deepEqual([violation?.line, violation?.invariant], [line, invariant], `${kernel} line ${line}`);
  }
  const all = Object.entries(KERNELS).flatMap(([kernel, rules]) => Object.keys(rules.invariants).map((name) => `${kernel} ${name}`));
  NodeAssert.deepEqual([...new Set(LIES.map(([kernel, , invariant]) => `${kernel} ${invariant}`))].sort(), all.sort());
});

function other(value: Value): Value {
  if (typeof value === "number") return value + 1;
  if (typeof value === "string") return `${value}x`;
  if (typeof value === "boolean") return !value;
  return [...value, 1];
}

NodeTest.test("a change to any answer or any state field of any line is caught at that line", () => {
  let tried = 0;
  for (const kernel of Object.keys(KERNELS)) {
    for (const { step, out, post } of positive(kernel)) {
      const lies: Change[] = [{ out: `${out}x` }, ...Object.entries(post).map(([key, value]) => ({ post: { [key]: other(value) } }))];
      for (const lie of lies) {
        NodeAssert.equal(checkTrace(changed(kernel, step + 1, lie))?.line, step + 1, `${kernel} ${JSON.stringify(lie)}`);
        tried += 1;
      }
    }
  }
  NodeAssert.ok(tried > 500, String(tried));
});

NodeTest.test("a dropped or repeated step is caught", () => {
  const renumber = (events: readonly TraceEvent[]) => events.map((event, step) => ({ ...event, step }));
  const events = positive("replay_ring");
  NodeAssert.equal(checkTrace(renumber(events.toSpliced(4, 1)))?.line, 5);
  NodeAssert.equal(checkTrace(renumber(events.toSpliced(4, 0, ...events.slice(4, 5))))?.invariant, "SequenceIsConsecutive");
});

/** What TLC checks in each model beyond the invariants above. TLC says nothing about a check it was not given. */
const MODEL_ONLY: Readonly<Record<string, readonly string[]>> = {
  PenLivenessPreimage: ["CountIsRealTime"],
  HubLease: ["OneActsAtATime"],
  WorktreePathGuard: [],
  WsZ1Codec: ["FailureIsFinal"],
  ReplayRing: ["RunEndsAtLast"],
};

NodeTest.test("the TLA+ model of each kernel checks the same invariants and its own", () => {
  for (const { model, invariants } of Object.values(KERNELS)) {
    const text = read(NodePath.join(ROOT, "formal", "tla", `${model}.tla`));
    const checked = read(NodePath.join(ROOT, "formal", "tla", `${model}.cfg`))
      .split("\n")
      .flatMap((line) => (/^(?:INVARIANTS|PROPERTIES) /.test(line) ? line.split(" ").slice(1) : []));
    // The models take parsed fields; only the trace has the text they came from.
    const shared = Object.keys(invariants).filter((name) => name !== "ParsedFieldsMatch");
    const wanted = [...shared, ...(MODEL_ONLY[model] ?? [])].sort();
    NodeAssert.deepEqual(checked.sort(), wanted, `${model}.cfg`);
    for (const name of wanted) NodeAssert.ok(text.includes(`\n${name} ==`), `${model} defines ${name}`);
  }
});

NodeTest.test("text that is not a trace is refused, never passed", () => {
  const line = (step: number, action: string, args = "{}", kernel = "hub_lease") =>
    `{"kernel":"${kernel}","step":${step},"action":"${action}","args":${args},"out":"ok","post":{}}`;
  for (const text of [
    "",
    "not json",
    "null\n",
    line(0, "init"),
    `${line(0, "check")}\n${line(1, "check")}`,
    `${line(0, "init")}\n${line(2, "check")}`,
    `${line(0, "init")}\n${line(1, "check", "{}", "replay_ring")}`,
    `${line(0, "init")}\n${line(1, "check", '{"now":2147483648}')}`,
    `${line(0, "init")}\n${line(1, "check", '{"now":-1}')}`,
    `${line(0, "init")}\n${line(1, "check", '{"now":null}')}`,
  ]) {
    NodeAssert.throws(() => parseTrace(text), TraceFormatError, text);
  }
  for (const kernel of ["unknown", "constructor"]) {
    const text = `${line(0, "init", "{}", kernel)}\n${line(1, "check", "{}", kernel)}`;
    NodeAssert.throws(() => checkTrace(parseTrace(text)), TraceFormatError);
  }
});

NodeTest.test("the command answers 0, 1 and 2", () => {
  const run = (...files: string[]) => {
    const script = NodePath.join(ROOT, "scripts", "check-formal-traces.ts");
    return NodeChild.spawnSync(process.execPath, [script, ...files], { encoding: "utf8" });
  };
  NodeAssert.equal(run(trace("positive", "hub_lease")).status, 0);
  const bad = run(trace("positive", "hub_lease"), trace("negative", "hub_lease"));
  NodeAssert.equal(bad.status, 1);
  NodeAssert.match(bad.stderr, /negative.hub_lease\.ndjson:4: NoGrantWhileLive: /);
  NodeAssert.equal(run().status, 2);
  NodeAssert.equal(run(trace("positive", "missing")).status, 2);
  NodeAssert.equal(run(NodePath.join(ROOT, "formal", "traces", "negative", "expected.json")).status, 2);
});

NodeTest.test("a trace becomes a TLA+ module", () => {
  const [init, step] = positive("worktree_path_guard");
  const text = toTlaModule(init && step ? [init, step] : []);
  NodeAssert.ok(text.startsWith("---- MODULE TraceData ----\nTrace == <<\n"));
  NodeAssert.ok(text.includes('[action |-> "init", out |-> "ok", args |-> [none |-> 0], post |-> [names |-> 0]],'));
  NodeAssert.ok(text.includes('kinds |-> <<"name", "name", "name">>'));
});

NodeTest.test("a Kani run counts only when every harness held and reached its cover lines", () => {
  const sources = kaniSources([
    "#[kani::proof]\nfn one() {\n    kani::cover!(true);\n}\n#[kani::proof]\n#[kani::unwind(3)]\nfn two() {}\n",
  ]);
  NodeAssert.deepEqual(sources, { harnesses: ["one", "two"], covers: 1 });
  const log = (reached: number, failures: number, last = "two") =>
    `Thread 0: Checking harness a::proofs::one...\n ** ${reached} of 1 cover properties satisfied\n` +
    `Checking harness b::proofs::${last}...\nComplete - ${2 - failures} successfully verified harnesses, ${failures} failures, 2 total.\n`;
  NodeAssert.deepEqual(kaniProblems(log(1, 0), sources), []);
  NodeAssert.equal(kaniProblems(log(0, 0), sources).length, 1);
  NodeAssert.equal(kaniProblems(log(1, 1), sources).length, 1);
  NodeAssert.deepEqual(kaniProblems(log(1, 0, "three"), sources), ["two did not run"]);
  NodeAssert.ok(kaniProblems("", sources).includes("the run did not finish"));
});
