import { describe, expect, it } from "vitest";
import { line, item } from "../host/fakeHost.ts";
import type { LogLine } from "../host/wire.ts";
import { projectGoat2Thread } from "./testing/projectGoat2Thread.ts";

const at = (s: number) => new Date(Date.parse("2026-12-25T02:53:00.000Z") + s * 1000).toISOString();
const accepted = (seq: number, id: string, text: string): LogLine =>
  line(seq, at(seq), { type: "input.accepted", inputId: id, from: { kind: "user" }, mode: "followup", text, clientRequestId: "c-" + id });
const started = (seq: number, runId: string, inputIds: string[]): LogLine =>
  line(seq, at(seq), { type: "run.started", runId, inputIds, generation: 1, engineRef: null });
const finished = (seq: number, runId: string): LogLine => line(seq, at(seq), { type: "run.finished", runId, outcome: "completed" });
const answer = (seq: number, runId: string, id: string, text: string): LogLine =>
  line(seq, at(seq), { type: "item.completed", runId, engineLocator: null, item: item("t", runId, id, at(seq), { type: "assistant_message", messageId: "m-" + id, text, streaming: false }) });

// Production run_56738d69 (2026-12-25): a bot's working notes and raw engine directives showed as its messages.
describe("bot working notes and leaked directives", () => {
  const LEAK = '::browser-complete{title="Checked browser availability only"}';
  const said = (seq: number, id: string, text: string, phase?: string): LogLine =>
    line(seq, at(seq), { type: "item.completed", runId: "r-1", engineLocator: null, item: item("t", "r-1", id, at(seq), { type: "assistant_message", messageId: id, text, streaming: false, ...(phase ? { phase } : {}) } as never) });
  const texts = (lines: LogLine[], streaming: Record<string, string> = {}, isBotThread = true) =>
    projectGoat2Thread({ threadId: "t", lines, streaming, isBotThread })
      .visibleTurnItems.flatMap((r) => (r.item.type === "assistant_message" ? [r.item.text] : []));
  const head: LogLine[] = [accepted(1, "i-1", "Is the browser free?"), started(2, "r-1", ["i-1"])];

  it("shows no bubble for commentary, a partial answer or a directive", () => {
    expect(texts([...head, said(3, "a", LEAK, "commentary"), said(4, "b", "Looking.", "commentary"), said(5, "c", "It is", "partial_answer"), said(6, "d", LEAK)])).toEqual([]);
  });

  // Owner report 2026-12-26: files such as docx and hwp did not show under the bot's message.
  it("keeps the files of a reply whose words are hidden, and only its files", () => {
    const hwp = { type: "file", id: "att-1", name: "3. 팀 서약서_작성본.hwp", mimeType: "application/octet-stream", sizeBytes: 112_640 };
    const withFile = (seq: number, id: string, text: string, phase?: string): LogLine =>
      line(seq, at(seq), { type: "item.completed", runId: "r-1", engineLocator: null, item: item("t", "r-1", id, at(seq), { type: "assistant_message", messageId: id, text, streaming: false, attachments: [hwp], ...(phase ? { phase } : {}) } as never) });
    const shown = (lines: LogLine[]) =>
      projectGoat2Thread({ threadId: "t", lines, streaming: {}, isBotThread: true })
        .visibleTurnItems.flatMap((r) => (r.item.type === "assistant_message" ? [[r.item.text.trimEnd(), (r.item.attachments ?? []).map((file) => file.name)]] : []));
    const told = line(3, at(3), { type: "user.notified", runId: "r-1", kind: "result", text: "Here it is.", source: "session" } as never);
    expect(shown([...head, withFile(3, "a", "Here it is.")])).toEqual([["Here it is.", [hwp.name]]]);
    expect(shown([...head, told, withFile(4, "a", "Sent.")])).toEqual([["Here it is.", []], ["", [hwp.name]]]);
    expect(shown([started(2, "r-1", []), withFile(3, "a", "NO_REPLY", "final_answer")])).toEqual([["", [hwp.name]]]);
  });

  it("stays empty for a heartbeat that ends with NO_REPLY", () => {
    expect(texts([started(2, "r-1", []), said(3, "a", "Reading the readable journal for the remaining window.", "commentary"), said(4, "b", "NO_REPLY", "final_answer"), finished(5, "r-1")])).toEqual([]);
  });

  it("keeps answers with and without a phase, artifact templates and fenced code", () => {
    const template = '::artifact-template{skill_name="artifact-template-x"}';
    const fenced = "```\n" + LEAK + "\n```";
    expect(texts([...head, said(3, "a", "Yes.", "final_answer"), said(4, "b", "It is free."), said(5, "c", template), said(6, "d", fenced), said(7, "e", "Done.\n" + LEAK)]).map((t) => t.trimEnd()))
      .toEqual(["Yes.", "It is free.", template, fenced, "Done."]);
  });

  it("shows the ack the host made from a hidden first message", () => {
    const ack = line(4, at(4), { type: "user.notified", runId: "r-1", kind: "ack", text: "Let me look.", source: "session" } as never);
    expect(texts([...head, said(3, "a", "Let me look.", "commentary"), ack])).toEqual(["Let me look."]);
  });

  it("holds a directive while it streams and leaves coding threads alone", () => {
    expect(texts(head, { a: "::browser-comp" })).toEqual([]);
    expect(texts(head, { a: "It is free.\n::brow" }).map((t) => t.trimEnd())).toEqual(["It is free."]);
    expect(texts([...head, said(3, "a", "Looking.", "commentary")], {}, false)).toEqual(["Looking."]);
  });
});

describe("one result for a burst of messages", () => {
  const steer = (seq: number, inputId: string): LogLine => line(seq, at(seq), { type: "input.delivered", inputId, runId: "r-1", as: "steer", outcome: "accepted" });
  const read = (seq: number, inputId: string): LogLine => line(seq, at(seq), { type: "input.steer_read", inputId, runId: "r-1" });
  const result = (seq: number, text: string): LogLine => line(seq, at(seq), { type: "user.notified", runId: "r-1", kind: "result", text, source: "session" } as never);
  const texts = (lines: LogLine[]) =>
    projectGoat2Thread({ threadId: "t", lines, streaming: {}, isBotThread: true })
      .visibleTurnItems.flatMap((r) => (r.item.type === "assistant_message" ? [r.item.text] : []));
  const burst: LogLine[] = [
    accepted(1, "i-1", "Find a cafe"), started(2, "r-1", ["i-1"]), accepted(3, "i-2", "By car"), steer(4, "i-2"),
    accepted(5, "i-3", "ok"), steer(6, "i-3"), read(7, "i-2"), read(8, "i-3"), result(9, "Three cafes with parking."),
  ];

  // GOAT tells the bot to answer a steer first and then finish the earlier work: that work's final message must show.
  it("keeps the final answer to earlier work after a result that answered a steer", () => {
    expect(texts([...burst, answer(10, "r-1", "a-1", "The report is ready.")])).toEqual(["Three cafes with parking.", "The report is ready."]);
  });

  it("still shows the reply to a message steered in after it", () => {
    expect(texts([...burst, accepted(10, "i-4", "And tea?"), steer(11, "i-4"), read(12, "i-4"), answer(13, "r-1", "a-1", "Two of them.")]))
      .toEqual(["Three cafes with parking.", "Two of them."]);
  });
});
