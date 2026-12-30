import { item as makeItem, line as makeLine } from "../../host/fake-host/helpers.ts";
import type { LogLine } from "../../host/wire.ts";
import { type Goat2ThreadInput, type ProjectedThread, projectGoat2Lines, withStreaming } from "../projectThread.ts";

/** A whole thread as timelineProjection.ts composes it, without its caches: the lines, then the items still streaming. */
export function projectGoat2Thread(input: Goat2ThreadInput): ProjectedThread {
  return withStreaming(projectGoat2Lines(input.threadId, input.lines, input.childCards, undefined, input.isBotThread, input.botResultSeed), input);
}

export const ZERO_FILES = { count: 0, additions: 0, deletions: 0 };
export const makeTurn = (seq: number, threadId: string, n: number, prompt: string, reply: string, tsStart: string, tsEnd: string, extra: LogLine[] = []): LogLine[] => {
  const runId = `r-${n}`;
  const inputId = `u-${n}`;
  return [
    makeLine(seq, tsStart, { type: "input.accepted", inputId, text: prompt, from: { kind: "user" }, mode: "followup" } as never),
    makeLine(seq + 1, tsStart, { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null }),
    ...extra,
    makeLine(seq + 2 + extra.length, tsEnd, {
      type: "item.completed",
      runId,
      engineLocator: null,
      item: makeItem(threadId, runId, `a-${n}`, tsEnd, { type: "assistant_message", messageId: `a-${n}`, text: reply, streaming: false }),
    }),
    makeLine(seq + 3 + extra.length, tsEnd, { type: "run.finished", runId, outcome: "completed" }),
  ];
};

export const threeTurnLines = (threadId: string): LogLine[] => {
  const ts = (s: number) => `2026-12-01T00:00:${String(s).padStart(2, "0")}.000Z`;
  return [
    ...makeTurn(1, threadId, 1, "Explain architecture", "Architecture overview.", ts(0), ts(5)),
    ...makeTurn(5, threadId, 2, "Refactor app.ts", "Refactored app.ts.", ts(10), ts(15), [
      makeLine(7, ts(10), { type: "item.completed", runId: "r-2", engineLocator: null, item: makeItem(threadId, "r-2", "fc-2", ts(10), { type: "file_change", fileName: "/repo/src/app.ts", additions: 10, deletions: 4 }) }),
    ]),
    ...makeTurn(10, threadId, 3, "Add helper", "Added helper.", ts(20), ts(25)),
  ];
};

export const makeHostTurn = (turn: number, runId: string | null, capturedAt = "2026-12-01T00:00:00.000Z", files = ZERO_FILES) =>
  ({ turn, runId, status: "ready" as const, capturedAt, files });
