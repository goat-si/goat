import { COMMAND_OUTPUT_TAIL_UTF16, type LogLine, type TurnItem } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  applyTextAppendUpdate,
  finishToolOutputMap,
  keepTail,
  mergeLines,
  newestRunId,
  outputPersisted,
  type ToolOutput,
} from "./threadSync.ts";
import { apply, emptyState, emptyThread } from "./hostStore.ts";

const runStarted = (seq: number, runId: string): LogLine =>
  ({ v: 1, seq, at: "2026-12-08T00:00:00Z", type: "run.started", runId, inputIds: [] }) as unknown as LogLine;

describe("keepTail", () => {
  it("trims tails without splitting UTF-16 surrogate pairs and preserves reference when within max", () => {
    const short = { base: 0, text: "abc" };
    expect(keepTail(short, 3)).toBe(short);

    // "a" (1) + "😀" (2 UTF-16 units: high 0xD83D, low 0xDE00) + "bc" (2) => length 5.
    // Cutting to max 3 lands at index 2 (low surrogate) -> advances cut to 3 ("bc", base 3).
    const trimmed = keepTail({ base: 0, text: "a😀bc" }, 3);
    expect(trimmed).toEqual({ base: 3, text: "bc" });
  });
});

// ---- Shared golden vectors with crates/goat2-client-core (P12-6) ----
// crates/goat2-client-core/tests/fixtures/thread-stream.json is replayed here through threadSync.ts and in Rust by
// crates/goat2-client-core/tests/differential_replay.rs: every step's decision and the state after it must match in
// both runtimes. The driver applies decisions as the former React Native runtime did: the
// newest run is read before a line is merged, lines are capped to the window, a tool output is written with a spread.

type GoldenText = string | ReadonlyArray<string | { readonly repeat: string; readonly times: number }>;
interface GoldenStep {
  readonly op: "epoch" | "reset" | "run_started" | "item_completed" | "run_finished" | "finish" | "append";
  readonly seq?: number;
  readonly runId?: string;
  readonly item?: string;
  readonly persisted?: boolean;
  readonly epoch?: string;
  readonly offset?: number;
  readonly text?: GoldenText;
  readonly replace?: boolean;
  readonly kind?: string;
  readonly expect?: string;
  readonly state?: {
    readonly streaming: Record<string, GoldenText>;
    readonly streamKinds: Record<string, string>;
    readonly toolOutput: ReadonlyArray<readonly [string, ToolOutput & { readonly text: GoldenText }]>;
  };
}
interface ThreadStreamGolden {
  readonly schema: string;
  readonly domain: string;
  readonly commandOutputTailUtf16: number;
  readonly lineWindow: number;
  readonly vectors: ReadonlyArray<{ readonly name: string; readonly steps: ReadonlyArray<GoldenStep> }>;
}
type SyncState = Parameters<typeof applyTextAppendUpdate>[0];

async function threadStreamGolden(): Promise<ThreadStreamGolden> {
  // This package builds without Node or DOM types; the test runs under Node (vitest.config.ts environment "node").
  const fs = (await import("node:fs" as string)) as { readFileSync(path: object, encoding: "utf8"): string };
  const { URL } = globalThis as unknown as { URL: new (input: string, base: string) => object };
  const url = new URL(
    "../../../crates/goat2-client-core/tests/fixtures/thread-stream.json",
    (import.meta as unknown as { url: string }).url,
  );
  return JSON.parse(fs.readFileSync(url, "utf8")) as ThreadStreamGolden;
}

const goldenText = (value: GoldenText): string =>
  typeof value === "string" ? value : value.map((p) => (typeof p === "string" ? p : p.repeat.repeat(p.times))).join("");

function goldenLine(step: GoldenStep): LogLine {
  const at = "2026-12-12T00:00:00Z";
  if (step.op === "run_started") {
    return { v: 1, seq: step.seq, at, type: "run.started", runId: step.runId, inputIds: [] } as unknown as LogLine;
  }
  if (step.op === "item_completed") {
    const item = { type: "command_execution", id: step.item, ...(step.persisted === true ? { output: "" } : {}) };
    return { v: 1, seq: step.seq, at, type: "item.completed", runId: step.runId, item } as unknown as LogLine;
  }
  return { v: 1, seq: step.seq, at, type: "run.finished", runId: step.runId } as unknown as LogLine;
}

function replayGoldenStep(
  s: { epoch: string | null; lines: LogLine[]; streaming: SyncState["streaming"]; streamKinds: SyncState["streamKinds"]; toolOutput: Readonly<Record<string, ToolOutput>> },
  step: GoldenStep,
  lineWindow: number,
): string | undefined {
  const clear = (): void => {
    s.lines = [];
    s.streaming = {};
    s.streamKinds = {};
    s.toolOutput = {};
  };
  const runId = step.runId ?? "";
  const item = step.item ?? "";
  switch (step.op) {
    case "epoch":
      if (s.epoch !== null && s.epoch !== step.epoch) clear();
      s.epoch = step.epoch ?? null;
      return undefined;
    case "reset":
      clear();
      return undefined;
    case "run_started":
      s.lines = mergeLines(s.lines, [goldenLine(step)]).slice(-lineWindow);
      return undefined;
    case "item_completed": {
      const newest = newestRunId(s.lines);
      const line = goldenLine(step);
      s.lines = mergeLines(s.lines, [line]).slice(-lineWindow);
      if (newest === null || newest === runId) {
        if (s.streaming[item] !== undefined) {
          const { [item]: _text, ...streaming } = s.streaming;
          const { [item]: _kind, ...streamKinds } = s.streamKinds;
          s.streaming = streaming;
          s.streamKinds = streamKinds;
        }
        if (s.toolOutput[item] !== undefined) {
          if (outputPersisted(line as unknown as { item: TurnItem })) {
            const { [item]: _output, ...rest } = s.toolOutput;
            s.toolOutput = rest;
          } else {
            s.toolOutput = finishToolOutputMap(s.toolOutput, runId, item);
          }
        }
      }
      return undefined;
    }
    case "run_finished": {
      const newest = newestRunId(s.lines);
      s.lines = mergeLines(s.lines, [goldenLine(step)]).slice(-lineWindow);
      if ((newest ?? runId) === runId) {
        s.streaming = {};
        s.streamKinds = {};
        s.toolOutput = finishToolOutputMap(s.toolOutput, runId);
      }
      return undefined;
    }
    case "finish":
      s.toolOutput = finishToolOutputMap(s.toolOutput, runId, step.item);
      return undefined;
    case "append": {
      const update = applyTextAppendUpdate(s, {
        itemId: item,
        offset: step.offset ?? 0,
        text: goldenText(step.text ?? ""),
        ...(step.replace === true ? { replace: true } : {}),
        ...(step.kind !== undefined ? { streamKind: step.kind as SyncState["streamKinds"][string] } : {}),
      });
      if (update.kind === "tool_output") s.toolOutput = { ...s.toolOutput, [update.itemId]: update.value };
      if (update.kind === "streaming") {
        s.streaming = { ...s.streaming, [update.itemId]: update.text };
        s.streamKinds = { ...s.streamKinds, [update.itemId]: update.streamKind };
      }
      return update.kind;
    }
  }
}

describe("thread-stream golden vectors (shared with crates/goat2-client-core)", () => {
  it("replays every vector with the decisions and states the Rust core produces", async () => {
    const golden = await threadStreamGolden();
    expect(golden.schema).toBe("goat2-golden/1");
    expect(golden.domain).toBe("thread-stream");
    expect(golden.commandOutputTailUtf16).toBe(COMMAND_OUTPUT_TAIL_UTF16);
    expect(golden.vectors.length).toBeGreaterThan(0);
    expect(new Set(golden.vectors.map((v) => v.name)).size).toBe(golden.vectors.length);
    let states = 0;
    for (const vector of golden.vectors) {
      const s = { epoch: null as string | null, lines: [] as LogLine[], streaming: {}, streamKinds: {}, toolOutput: {} };
      vector.steps.forEach((step, i) => {
        const where = vector.name + " step " + i;
        expect(replayGoldenStep(s, step, golden.lineWindow), where).toBe(step.expect);
        if (step.state === undefined) return;
        states++;
        expect(
          {
            streaming: s.streaming,
            streamKinds: s.streamKinds,
            toolOutput: Object.entries(s.toolOutput),
          },
          where,
        ).toEqual({
          streaming: Object.fromEntries(Object.entries(step.state.streaming).map(([id, t]) => [id, goldenText(t)])),
          streamKinds: step.state.streamKinds,
          toolOutput: step.state.toolOutput.map(([id, v]) => [id, { ...v, text: goldenText(v.text) }]),
        });
      });
    }
    expect(states).toBeGreaterThan(100);
  });
});

describe("replayGap helpers and hostStore page clearing", () => {
  it("clears replayGap on hostStore read_page scroll-back so subsequent reconnects do not resurrect hasOlder", () => {
    let state = emptyState();
    state = {
      ...state,
      threads: {
        t1: {
          ...emptyThread("t1", "sub-1"),
          lines: [runStarted(10, "r1")],
          hasOlder: true,
          childHasOlder: true,
          pageReqId: "p-1",
          pageBeforeSeq: 10,
          replayGap: { fromSeq: 1, toSeq: 9, omittedCount: 9, cursor: { epoch: "ep-1", seq: 9 } },
        },
      },
    };
    const paged = apply(state, {
      type: "page",
      reqId: "p-1",
      threadId: "t1",
      lines: [runStarted(1, "r0"), runStarted(9, "r0")],
      hasMore: false,
    }).state;
    expect(paged.threads.t1?.replayGap).toBeNull();
    expect(paged.threads.t1?.hasOlder).toBe(false);

    const caughtUp = apply(paged, {
      type: "thread_caught_up",
      subId: "sub-1",
      threadId: "t1",
      cursor: { epoch: "ep-1", seq: 10 },
    }).state;
    expect(caughtUp.threads.t1?.replayGap).toBeNull();
    expect(caughtUp.threads.t1?.hasOlder).toBe(false);
  });
});

