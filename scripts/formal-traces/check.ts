// Replays one kernel trace against the rules in this folder, and writes it as a TLA+ module for TLC.
import { hubLease } from "./hub-lease.ts";
import { penLivenessPreimage } from "./pen-liveness-preimage.ts";
import { replayRing } from "./replay-ring.ts";
import { canonical, TraceFormatError, type Fields, type KernelRules, type TraceEvent, type Value } from "./types.ts";
import { worktreePathGuard } from "./worktree-path-guard.ts";
import { wsZ1Codec } from "./ws-z1-codec.ts";

export const KERNELS: Readonly<Record<string, KernelRules>> = {
  pen_liveness_preimage: penLivenessPreimage,
  hub_lease: hubLease,
  worktree_path_guard: worktreePathGuard,
  ws_z1_codec: wsZ1Codec,
  replay_ring: replayRing,
};

/** A step that is allowed by no named invariant's words but differs from the only allowed answer. */
export const CONFORMANCE = "Conformance";
/** TLC integers have 32 bits. */
const MAX_NUMBER = 2 ** 31 - 1;

export interface Violation {
  /** 1-based line in the trace. */
  readonly line: number;
  readonly invariant: string;
  readonly detail: string;
}

function assertValue(value: unknown, where: string): asserts value is Value {
  if (typeof value === "boolean" || typeof value === "string") return;
  if (typeof value === "number") {
    if (Number.isInteger(value) && value >= 0 && value <= MAX_NUMBER) return;
    throw new TraceFormatError(`${where} must be a whole number from 0 to ${MAX_NUMBER}`);
  }
  if (!Array.isArray(value)) throw new TraceFormatError(`${where} has a type a trace cannot hold`);
  value.forEach((item, i) => assertValue(item, `${where}[${i}]`));
}

function fields(value: unknown, where: string): Fields {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new TraceFormatError(`${where} must be an object`);
  }
  const out: Record<string, Value> = {};
  for (const [key, item] of Object.entries(value)) {
    assertValue(item, `${where}.${key}`);
    out[key] = item;
  }
  return out;
}

export function parseTrace(text: string): readonly TraceEvent[] {
  const events = text
    .split(/\r?\n/)
    .filter((line) => line !== "")
    .map((line, i): TraceEvent => {
      let raw: unknown;
      try {
        raw = JSON.parse(line);
      } catch {
        throw new TraceFormatError(`line ${i + 1} is not JSON`);
      }
      if (typeof raw !== "object" || raw === null) throw new TraceFormatError(`line ${i + 1} is not an object`);
      const { kernel, step, action, args, out, post } = raw as Record<string, unknown>;
      if (typeof kernel !== "string" || typeof action !== "string" || typeof out !== "string") {
        throw new TraceFormatError(`line ${i + 1} needs kernel, action and out`);
      }
      if (step !== i) throw new TraceFormatError(`line ${i + 1} has step ${String(step)}, not ${i}`);
      return { kernel, step: i, action, out, args: fields(args, `line ${i + 1} args`), post: fields(post, `line ${i + 1} post`) };
    });
  const [first] = events;
  if (first === undefined || first.action !== "init") throw new TraceFormatError("a trace starts with an init line");
  if (events.length < 2) throw new TraceFormatError("a trace needs at least one step after init");
  if (events.some((event) => event.kernel !== first.kernel)) throw new TraceFormatError("a trace holds one kernel");
  return events;
}

export function rulesFor(events: readonly TraceEvent[]): KernelRules {
  const kernel = events[0]?.kernel ?? "";
  const rules = Object.hasOwn(KERNELS, kernel) ? KERNELS[kernel] : undefined;
  if (rules === undefined) throw new TraceFormatError(`unknown kernel ${kernel}`);
  return rules;
}

/** The first step that breaks a rule, or undefined when the whole trace follows them. */
export function checkTrace(events: readonly TraceEvent[]): Violation | undefined {
  const rules = rulesFor(events);
  const [init, ...steps] = events;
  if (init === undefined) throw new TraceFormatError("empty trace");
  const config = init.args;
  let prev = rules.initial(config);
  if (init.out !== "ok" || canonical(init.post) !== canonical(prev)) {
    return { line: 1, invariant: CONFORMANCE, detail: `init must be ${canonical(prev)}` };
  }
  for (const event of steps) {
    const line = event.step + 1;
    const transition = { config, prev, event };
    for (const [invariant, holds] of Object.entries(rules.invariants)) {
      if (!holds(transition)) return { line, invariant, detail: `${event.action} answered ${event.out}` };
    }
    const want = rules.step(transition);
    if (want === undefined) {
      return { line, invariant: CONFORMANCE, detail: `${event.action} is not possible here` };
    }
    if (want.out !== event.out || canonical(want.post) !== canonical(event.post)) {
      const detail = `${event.action} must answer ${want.out} with ${canonical(want.post)}`;
      return { line, invariant: CONFORMANCE, detail };
    }
    prev = event.post;
  }
  return undefined;
}

function tla(value: Value | Fields): string {
  if (typeof value === "string") return JSON.stringify(value);
  if (typeof value === "number") return String(value);
  if (typeof value === "boolean") return value ? "TRUE" : "FALSE";
  if (Array.isArray(value)) return `<<${value.map(tla).join(", ")}>>`;
  const entries = Object.entries(value as Fields);
  // TLA+ has no empty record.
  return entries.length === 0 ? "[none |-> 0]" : `[${entries.map(([key, item]) => `${key} |-> ${tla(item)}`).join(", ")}]`;
}

/** The trace as the module TraceData, which the *Trace.tla modules read. */
export function toTlaModule(events: readonly TraceEvent[]): string {
  const lines = events.map(
    ({ action, args, out, post }) =>
      `  [action |-> ${tla(action)}, out |-> ${tla(out)}, args |-> ${tla(args)}, post |-> ${tla(post)}]`,
  );
  return `---- MODULE TraceData ----\nTrace == <<\n${lines.join(",\n")}\n>>\n====\n`;
}
