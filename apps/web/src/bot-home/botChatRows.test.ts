import { describe, expect, it } from "vitest";
import { botChatRows } from "./botChatRows.ts";

const row = (kind: string, id: string, extra: Record<string, unknown> = {}) => ({ kind, id, ...extra });
const work = (id: string, ...entries: Record<string, unknown>[]) => row("work", id, { groupedEntries: entries });
const event = (id: string, type: string) => row("event", id, { projectedItem: { item: { type } } });

describe("botChatRows (owner: the bot chat shows messages and decision items only)", () => {
  it("keeps messages, the answer meta, the Working line, bot-made pages and the person-facing work and event rows", () => {
    const rows = [
      work("routine", { itemType: "system_notice", tone: "info" }),
      row("message", "m1"),
      row("assistant-meta", "meta"),
      work("tools", { itemType: "command_execution", tone: "tool" }, { itemType: "file_change", tone: "tool" }),
      work("one-tool", { itemType: "command_execution", tone: "tool" }),
      row("thinking", "think"),
      row("turn-fold", "fold"),
      row("thread-cards", "cards"),
      event("subagent", "subagent"),
      event("fork", "fork"),
      work("ask", { itemType: "system_notice", tone: "info" }),
      row("sent-message", "sent"),
      row("html-render", "page"),
      row("proposed-plan", "plan"),
      row("working", "live"),
    ];
    expect(botChatRows(rows).map((r) => r.id)).toEqual(["routine", "m1", "meta", "ask", "sent", "page", "live"]);
  });
  it("keeps a failed or stopped run's end: error work rows, error-toned rows and v1's Run interrupted event (cc-03 P1)", () => {
    const rows = [
      row("message", "m1"),
      work("failed", { itemType: "error", tone: "error" }),
      work("runtime", { tone: "error", sourceActivityKind: "runtime.error" }),
      event("stopped", "run_interrupt_result"),
      event("engine-error", "error"),
      work("notice", { itemType: "notification", tone: "info" }),
    ];
    expect(botChatRows(rows)).toBe(rows);
  });
  it("returns the same array when nothing is left out (the timeline keeps its stable rows)", () => {
    const rows = [row("message", "m1"), row("working", "live")];
    expect(botChatRows(rows)).toBe(rows);
  });
  it("leaves out provider context handoffs: engine plumbing, not something the person asked for", () => {
    const rows = [row("message", "m1"), event("handoff", "handoff"), event("asks", "human_handoff"), event("secret", "secret_request")];
    expect(botChatRows(rows).map((r) => r.id)).toEqual(["m1", "asks", "secret"]);
  });
});
