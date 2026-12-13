// Post-result live status: once the run's session sent the person its result, the footer stops saying Thinking.
import { describe, expect, it } from "vitest";
import { item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import type { LogLine, TurnItem } from "../host/wire.ts";
import { botDeliveredResultAt, deriveBotLiveStatus, hasActiveBotTool, hasStreamedBotAssistantText } from "./BotLiveStatusFooter.tsx";

const at = (s: number) => new Date(Date.parse("2026-12-06T00:22:00.000Z") + s * 1000).toISOString();
const started = (seq: number, runId: string): LogLine => makeLine(seq, at(seq), { type: "run.started", runId, inputIds: ["i-" + runId], generation: 1, engineRef: null });
const finished = (seq: number, runId: string): LogLine => makeLine(seq, at(seq), { type: "run.finished", runId, outcome: "completed" });
const notified = (seq: number, runId: string, kind: "ack" | "result", source = "session"): LogLine =>
  makeLine(seq, at(seq), { type: "user.notified", runId, kind, source, text: kind + " text" } as never);
const tool = (runId: string, id: string, startedSec: number): TurnItem =>
  makeItem("t", runId, id, at(startedSec), { type: "command_execution", input: "ls", exitCode: null, output: null }) as TurnItem;
const toolDone = (seq: number, runId: string, id: string, startedSec: number): LogLine =>
  makeLine(seq, at(seq), { type: "item.completed", runId, engineLocator: null, item: { ...tool(runId, id, startedSec), startedAt: at(startedSec) } });

describe("botDeliveredResultAt", () => {
  it("names the result time once the live run delivered its result", () => {
    expect(botDeliveredResultAt([started(1, "r"), notified(2, "r", "result")])).toBe(at(2));
  });

  it("is null for an ack, a host fallback, a finished run and another run's result", () => {
    expect(botDeliveredResultAt([started(1, "r"), notified(2, "r", "ack")])).toBeNull();
    expect(botDeliveredResultAt([started(1, "r"), notified(2, "r", "result", "fallback")])).toBeNull();
    expect(botDeliveredResultAt([started(1, "r"), notified(2, "r", "result"), finished(3, "r")])).toBeNull();
    expect(botDeliveredResultAt([started(1, "a"), notified(2, "a", "result"), finished(3, "a"), started(4, "b")])).toBeNull();
  });

  it("waits for a result for every message the run carries, steered in before the first result too", () => {
    const steer = makeLine(2, at(2), { type: "input.delivered", inputId: "i-2", runId: "r", as: "steer", outcome: "accepted" });
    expect(botDeliveredResultAt([started(1, "r"), steer, notified(3, "r", "result")])).toBeNull();
    expect(botDeliveredResultAt([started(1, "r"), steer, notified(3, "r", "result"), notified(4, "r", "result")])).toBe(at(4));
    // A child's report steered in is owed nothing.
    const child = makeLine(2, at(2), { type: "input.accepted", inputId: "c-1", from: { kind: "child", threadId: "t-child" }, mode: "followup", text: "done", clientRequestId: "k-c" } as never);
    const childSteer = makeLine(3, at(3), { type: "input.delivered", inputId: "c-1", runId: "r", as: "steer", outcome: "accepted" });
    expect(botDeliveredResultAt([started(1, "r"), child, childSteer, notified(4, "r", "result")])).toBe(at(4));
  });

  it("reopens after a steered message or a tool that started after the result", () => {
    const head = [started(1, "r"), notified(3, "r", "result")];
    expect(botDeliveredResultAt([...head, makeLine(4, at(4), { type: "input.delivered", inputId: "i-2", runId: "r", as: "steer", outcome: "accepted" })])).toBeNull();
    expect(botDeliveredResultAt([...head, toolDone(6, "r", "c-2", 5)])).toBeNull();
    // The goat_send_to_user call itself started before its result and completes after it.
    expect(botDeliveredResultAt([...head, toolDone(4, "r", "send", 2)])).toBe(at(3));
  });
});

describe("post-result footer", () => {
  const base = { awaitingUser: false, running: true, hasStreamedAssistantText: false };
  it("stays quiet after the delivered result instead of Thinking or Wrapping up", () => {
    expect(deriveBotLiveStatus({ ...base, hasActiveTool: false, resultDelivered: true })).toEqual({ kind: "quiet" });
    expect(deriveBotLiveStatus({ ...base, hasActiveTool: false, hasStreamedAssistantText: true, resultDelivered: true })).toEqual({ kind: "quiet" });
    expect(deriveBotLiveStatus({ ...base, hasActiveTool: false })).toEqual({ kind: "thinking" });
  });

  it("still says Working for a tool started after the result, never for the send call itself", () => {
    expect(deriveBotLiveStatus({ ...base, hasActiveTool: true, resultDelivered: true })).toEqual({ kind: "working" });
    const running = { send: tool("r", "send", 2), later: tool("r", "later", 5) };
    expect(hasActiveBotTool({ send: running.send }, at(3))).toBe(false);
    expect(hasActiveBotTool(running, at(3))).toBe(true);
    expect(hasActiveBotTool({ send: running.send })).toBe(true);
  });

  it("does not treat a streaming NO_REPLY placeholder prefix as streamed assistant text", () => {
    expect(hasStreamedBotAssistantText({ a1: "NO" })).toBe(false);
    expect(hasStreamedBotAssistantText({ a1: "NO_REPLY" })).toBe(false);
    expect(hasStreamedBotAssistantText({ a1: "  \nNo response." })).toBe(false);
    expect(hasStreamedBotAssistantText({ a1: "NO_PROBLEM!" })).toBe(true);
    expect(hasStreamedBotAssistantText({ a1: "NO_REPLY: actually" })).toBe(true);
  });
});
