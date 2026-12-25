// The export dialog registers these strings in the app.
import "../i18n/groups/botChatTools.ts";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { item, line } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { botChatExport, botChatFilename } from "./botChatExport.ts";

const at = (s: number) => new Date(Date.parse("2026-12-24T01:00:00.000Z") + s * 1000).toISOString();
type Ev = Parameters<typeof line>[2];
const input = (seq: number, id: string, text: string, extra: Record<string, unknown> = {}): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId: id, from: { kind: "user" }, mode: "followup", text, ...extra } as unknown as Ev);
const started = (seq: number, runId: string, inputIds: string[]) => line(seq, at(seq), { type: "run.started", runId, inputIds, generation: 1, engineRef: null });
const finished = (seq: number, runId: string) => line(seq, at(seq), { type: "run.finished", runId, outcome: "completed" });
const done = (seq: number, runId: string, id: string, body: Record<string, unknown>) =>
  line(seq, at(seq), { type: "item.completed", runId, engineLocator: null, item: item("t", runId, id, at(seq), body as never) });
const reply = (seq: number, runId: string, id: string, text: string, phase?: string) =>
  done(seq, runId, id, { type: "assistant_message", messageId: "m-" + id, text, streaming: false, ...(phase ? { phase } : {}) });

const markdown = (lines: LogLine[], peers: Record<string, string> = {}) => botChatExport({
  threadId: "t", lines, botName: "Reviewer", title: "Release plan", exportedAt: at(999), forked: false,
  peerBotName: (threadId) => peers[threadId] ?? null,
});

beforeEach(() => setWebLocaleForTest("en"));
afterEach(() => setWebLocaleForTest(null));

describe("bot chat export", () => {
  it("writes the conversation in order with who said it, keeping the answer's own Markdown", () => {
    const { text, messages } = markdown([
      input(1, "i1", "Ship it?"), started(2, "r1", ["i1"]),
      done(3, "r1", "c1", { type: "command_execution", input: "cat secrets.txt", exitCode: 0, output: "hunter2" }),
      reply(4, "r1", "a1", "| a | b |\n|---|---|\n| 1 | 2 |"), finished(5, "r1"),
    ]);
    expect(messages).toBe(2);
    expect(text).toContain("# Release plan");
    expect(text.indexOf("Ship it?")).toBeLessThan(text.indexOf("| a | b |\n|---|---|\n| 1 | 2 |"));
    expect(text).toMatch(/## You · [^\n]+\n\nShip it\?/);
    expect(text).toMatch(/## Reviewer · /);
    expect(text).not.toContain("hunter2");
    expect(text).not.toContain("secrets.txt");
  });

  it("never writes what the chat hides, even when the engine's echo claims the person wrote it", () => {
    const { text, messages } = markdown([
      input(1, "i1", "Status?"), started(2, "r1", ["i1"]), reply(3, "r1", "a1", "All green, nothing is waiting for you today."), finished(4, "r1"),
      input(5, "w1", "WORKER PRIVATE NOTE", { from: { kind: "system" }, createdBy: "agent", senderThreadId: "worker" }),
      started(6, "r2", ["w1"]),
      done(7, "r2", "echo", { type: "user_message", messageId: "w1", text: "WORKER PRIVATE NOTE", createdBy: "user", creationSource: "provider", attachments: [] }),
      input(8, "s1", "[GOAT watchdog: SILENT_DEATH] internal", { from: { kind: "system" }, createdBy: "system" }),
      input(9, "c1", "<remote_reports>CHILD REPORT</remote_reports>", { from: { kind: "child", childThreadId: "worker" }, createdBy: "agent" }),
      reply(10, "r2", "think", "COMMENTARY thinking out loud about the private note", "commentary"),
      reply(11, "r2", "a2", "The worker is done and the build passed on both machines.", "final_answer"), finished(12, "r2"),
    ]);
    for (const hidden of ["WORKER PRIVATE NOTE", "watchdog", "CHILD REPORT", "COMMENTARY"]) expect(text).not.toContain(hidden);
    expect(text).toContain("All green");
    expect(text).toContain("The worker is done");
    expect(messages).toBe(3);
  });

  it("names another bot that wrote here, without the note GOAT put in front of its words", () => {
    const { text } = markdown([
      input(1, "p1", "Can you review the notes?", { from: { kind: "system" }, createdBy: "agent", senderThreadId: "scout-thread" }), started(2, "r1", ["p1"]),
      reply(3, "r1", "a1", "Reviewed: they are ready to go out this afternoon."), finished(4, "r1"),
    ], { "scout-thread": "Scout" });
    expect(text).toMatch(/## Scout · [^\n]+\n\nCan you review the notes\?/);
  });

  it("writes a context reference as the label the chat shows", () => {
    const { text } = markdown([input(1, "p1", "Look at [Terminal 1](goat-context://v1/terminal/abc) please"), started(2, "r1", ["p1"]), finished(3, "r1")]);
    expect(text).toContain("Look at Terminal 1 please");
    expect(text).not.toContain("goat-context:");
  });

  it("says when earlier messages are missing, and reports an empty chat as empty", () => {
    const empty = botChatExport({ threadId: "t", lines: [], botName: "R", title: "R", exportedAt: at(1), forked: true, peerBotName: () => null });
    expect(empty.messages).toBe(0);
    expect(empty.text).toContain("before the copy");
  });

  it("makes a file name every system takes", () => {
    expect(botChatFilename("Release: plan / v2?", "2026-12-24T01:00:00Z")).toBe("Release plan v2 2026-12-24.md");
    expect(botChatFilename("출시 계획", "2026-12-24T01:00:00Z")).toBe("출시 계획 2026-12-24.md");
    expect(botChatFilename("../..", "2026-12-24T01:00:00Z")).toBe("chat 2026-12-24.md");
    expect(botChatFilename("x".repeat(300), "2026-12-24T01:00:00Z").length).toBeLessThan(100);
  });
});
