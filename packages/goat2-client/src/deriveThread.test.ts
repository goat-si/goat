// Thread derivation moved from apps/web/src/host/deriveThread.ts (Part 3 slice 5B): Web and phone read one transcript.
import { describe, expect, it } from "vitest";
import type { LogLine, ThreadCard } from "@goat2/contracts-rs";
import { askAnswer } from "./askAnswer.ts";
import { FENCED_TEXT, deriveThread, presentFenced, stoppedThread } from "./deriveThread.ts";
import { emptyThread } from "./hostStore.ts";
import type { LineOf } from "./wire.ts";

const line = (seq: number, body: Record<string, unknown>): LogLine =>
  ({ v: 1, seq, at: new Date(Date.UTC(2026, 11, 1, 0, 0, seq)).toISOString(), ...body }) as unknown as LogLine;
const view = (...lines: LogLine[]) => ({ ...emptyThread("t", "s1"), lines });

describe("deriveThread", () => {
  it("shows a user message once its run starts, then the bot answer", () => {
    const accepted = line(1, { type: "input.accepted", inputId: "i1", from: { kind: "user" }, mode: "followup", text: "hello", clientRequestId: "c-i1" });
    const started = line(2, { type: "run.started", runId: "r1", inputIds: ["i1"], generation: 1, engineRef: null });
    expect(deriveThread(view(accepted)).entries).toEqual([]);
    const d = deriveThread(view(accepted, started,
      line(3, { type: "item.completed", runId: "r1", engineLocator: null, item: { id: "a1", runId: "r1", type: "assistant_message", messageId: "m", text: "hi", streaming: false, status: "completed", startedAt: "t", completedAt: "t" } }),
      line(4, { type: "run.finished", runId: "r1", outcome: "completed" })));
    expect(d.entries.map((e) => e.kind)).toEqual(["user", "bot"]);
    expect(d.activeRunId).toBeNull();
    expect(d.acceptedClientRequestIds.has("c-i1")).toBe(true);
  });

  it("records an answered ask by its option label", () => {
    const opened = line(1, { type: "request.opened", requestId: "rq", runId: null, itemId: null, kind: "decision", summary: "Merge?", options: [{ id: "merge", label: "Merge", consequence: "Merges it" }] });
    expect(deriveThread(view(opened)).entries).toEqual([expect.objectContaining({ kind: "ask", answer: null })]);
    const d = deriveThread(view(opened, line(2, { type: "request.resolved", requestId: "rq", outcome: "decided", optionId: "merge" })));
    expect(d.openRequests).toEqual([]);
    expect(d.entries).toEqual([expect.objectContaining({ kind: "ask", summary: "Merge?", answer: "Answered: Merge" })]);
  });

  it("derives an empty transcript for a missing view", () => {
    expect(deriveThread(undefined).entries).toEqual([]);
  });
});

describe("askAnswer", () => {
  const resolved = (body: Record<string, unknown>) => ({ type: "request.resolved", requestId: "r", ...body }) as unknown as LineOf<"request.resolved">;
  it("names each outcome and never records an unknown one as approved", () => {
    expect(askAnswer(undefined, resolved({ outcome: "accept" }))).toBe("Approved");
    expect(askAnswer(undefined, resolved({ outcome: "answered", answers: { a: [" x ", ""], b: "y" } }))).toBe("Answered: x, y");
    expect(askAnswer(undefined, resolved({ outcome: "from_the_future" }))).toBe("Closed");
  });
});

describe("fenced threads", () => {
  it("presents a fenced card as stopped and closes its open transcript", () => {
    const fenced = { threadId: "t", status: "running", needsYou: "ask", openAsks: 1, fenced: { at: "x" } } as unknown as ThreadCard;
    expect(presentFenced(fenced)).toMatchObject({ status: "failed", needsYou: null });
    expect(presentFenced(fenced)).not.toHaveProperty("openAsks");
    const d = deriveThread(view(line(1, { type: "request.opened", requestId: "rq", runId: null, itemId: null, kind: "approval", summary: "OK?" })));
    const stopped = stoppedThread(d, "2026-12-01T00:00:09Z");
    expect(stopped.entries).toEqual([expect.objectContaining({ kind: "ask", answer: "not answered" })]);
    expect(stopped.openRequests).toEqual([]);
    expect(FENCED_TEXT).toContain("could not save its log");
  });
});
