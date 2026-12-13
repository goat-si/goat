import { describe, expect, it } from "vitest";
import { botChatRows, isBotChatDraft } from "./botChatRows.ts";

const row = (kind: string, id: string, extra: Record<string, unknown> = {}) => ({ kind, id, ...extra });
const work = (id: string, ...entries: Record<string, unknown>[]) => row("work", id, { groupedEntries: entries });
const event = (id: string, type: string) => row("event", id, { projectedItem: { item: { type } } });

describe("botChatRows (owner: the bot chat shows messages and decision items only)", () => {
  it("keeps messages, the answer meta, bot-made pages and person-facing rows while dropping coding working rows", () => {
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
    expect(botChatRows(rows).map((r) => r.id)).toEqual(["routine", "m1", "meta", "ask", "sent", "page"]);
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
    const rows = [row("message", "m1"), row("assistant-meta", "meta")];
    expect(botChatRows(rows)).toBe(rows);
  });
  it("keeps the artifact chips a turn made: they are what the bot made for the person (owner 2026-12-12)", () => {
    const rows = [row("message", "m1"), work("tools", { itemType: "dynamic_tool", tone: "tool" }, { itemType: "dynamic_tool", tone: "tool" }), row("artifact-cards", "arts"), row("assistant-meta", "meta")];
    expect(botChatRows(rows).map((r) => r.id)).toEqual(["m1", "arts", "meta"]);
  });
  it("leaves out provider context handoffs: engine plumbing, not something the person asked for", () => {
    const rows = [row("message", "m1"), event("handoff", "handoff"), event("asks", "human_handoff"), event("secret", "secret_request")];
    expect(botChatRows(rows).map((r) => r.id)).toEqual(["m1", "asks", "secret"]);
  });
  it("keeps only named person-facing events: an unknown or untyped event never reaches the bot chat (owner 2026-12-10)", () => {
    const rows = [
      row("message", "m1"),
      event("tool", "dynamic_tool"),
      event("future", "some_new_engine_event"),
      event("stop-asked", "run_interrupt_request"),
      row("event", "untyped", { projectedItem: {} }),
      event("stopped", "run_interrupt_result"),
    ];
    expect(botChatRows(rows).map((r) => r.id)).toEqual(["m1", "stopped"]);
  });
  it("leaves out what other threads sent the bot (owner 2026-12-06), keeping the person's own and Slack messages", () => {
    const message = (id: string, fields: Record<string, unknown>) => row("message", id, { message: { role: "user", text: "hi", ...fields } });
    const rows = [
      message("mine", { createdBy: "user", text: "How is the release going?" }),
      message("slack", { createdBy: "user", creationSource: "slack", text: "from Slack" }),
      message("child", { createdBy: "agent", text: "Child finished: tests pass." }),
      message("sender", { createdBy: "user", senderThreadId: "t-other", text: "sent from another thread" }),
      message("reports", { text: "\n<remote_reports>\n\nReports from threads this thread launched\n</remote_reports>" }),
      message("peer", { text: '[GOAT: the agent in GOAT thread "t-9" on linked environment "mac" sent this message, not the user.]\n\nhello' }),
      row("message", "answer", { message: { role: "assistant", text: "<remote_reports> quoted by the bot" } }),
      work("wake", { itemType: "notification", tone: "info", structuredPayload: { type: "notification", source: { kind: "delegated_task", taskIds: ["t-c"] } } }),
      work("system-reports", { itemType: "system_notice", tone: "info", label: "<remote_reports>", structuredPayload: { type: "system_notice", message: "<remote_reports>\n..." } }),
      work("routine", { itemType: "system_notice", tone: "info", label: "Daily check ran", structuredPayload: { type: "system_notice", message: "Daily check ran" } }),
      work("notice", { itemType: "notification", tone: "info", structuredPayload: { type: "notification", source: { kind: "routine" } } }),
    ];
    expect(botChatRows(rows).map((r) => r.id)).toEqual(["mine", "slack", "answer", "routine", "notice"]);
  });
});

it("keeps a queued human paste but removes a relayed copy of the same text", () => {
  const text = '[GOAT: the agent in GOAT thread "worker" on linked environment "mac" sent this message, not the user.]\n\nCheck this.';
  const input = { inputId: "paste", text, mode: "followup", source: { kind: "user" } } as const;
  expect(isBotChatDraft(input)).toBe(true);
  expect(isBotChatDraft({ ...input, createdBy: "agent", senderThreadId: "worker" })).toBe(false);
});
