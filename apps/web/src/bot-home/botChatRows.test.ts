import { describe, expect, it } from "vitest";
import { botChatRows, isBotChatDraft } from "./botChatRows.ts";

const row = (kind: string, id: string, extra: Record<string, unknown> = {}) => ({ kind, id, ...extra });
const work = (id: string, ...entries: Record<string, unknown>[]) => row("work", id, { groupedEntries: entries });
const event = (id: string, type: string) => row("event", id, { projectedItem: { item: { type } } });

describe("botChatRows (owner: the bot chat shows messages and decision items only)", () => {
  it("keeps messages, the answer meta, bot-made pages and person-facing decision/reset rows while dropping coding working rows and internal system/routine notices", () => {
    const rows = [
      work("routine", { id: "input:routine-1", itemType: "system_notice", tone: "info", label: "Daily check ran" }),
      row("message", "m1"),
      row("assistant-meta", "meta"),
      work("tools", { itemType: "command_execution", tone: "tool" }, { itemType: "file_change", tone: "tool" }),
      work("one-tool", { itemType: "command_execution", tone: "tool" }),
      row("thinking", "think"),
      row("turn-fold", "fold"),
      row("thread-cards", "cards"),
      event("subagent", "subagent"),
      event("fork", "fork"),
      work("ask", { id: "ask:req-1", itemType: "system_notice", tone: "info", label: "Asked: Pick one · waiting" }),
      work("decision-answer", { id: "decision-answer:in-1", itemType: "system_notice", tone: "info", label: "Answered · Option A" }),
      work("reset", { id: "session_cleared:bot_session_reset:9", itemType: "system_notice", tone: "info", label: "Bot session reset" }),
      row("sent-message", "sent"),
      row("html-render", "page"),
      row("proposed-plan", "plan"),
      row("working", "live"),
    ];
    expect(botChatRows(rows).map((r) => r.id)).toEqual(["m1", "meta", "ask", "decision-answer", "reset", "sent", "page"]);
  });
  it("keeps a failed or stopped run's end: error work rows, error-toned rows and v1's Run interrupted event (cc-03 P1)", () => {
    const rows = [
      row("message", "m1"),
      work("failed", { itemType: "error", tone: "error" }),
      work("runtime", { tone: "error", sourceActivityKind: "runtime.error" }),
      event("stopped", "run_interrupt_result"),
      event("engine-error", "error"),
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
  it("leaves out cross-thread updates, watchdog wakes, routine/delegated notices and system echoes, keeping the person's own and Slack messages", () => {
    const message = (id: string, fields: Record<string, unknown>) => row("message", id, { message: { role: "user", text: "hi", ...fields } });
    const rows = [
      message("mine", { createdBy: "user", text: "How is the release going?" }),
      message("slack", { createdBy: "user", creationSource: "slack", text: "from Slack" }),
      message("paste-watchdog", { createdBy: "user", creationSource: "web", text: '[GOAT watchdog: SILENT_DEATH] why did this happen?' }),
      message("child", { createdBy: "agent", text: "Child finished: tests pass." }),
      message("system-echo", { createdBy: "system", text: '[GOAT watchdog: SILENT_DEATH] Your worker for "lane" (thr_1) stopped.' }),
      message("provider-watchdog", { createdBy: "user", creationSource: "provider", text: '[GOAT watchdog: SILENT_DEATH] Your worker for "lane" (thr_1) stopped.' }),
      message("sender", { createdBy: "user", senderThreadId: "t-other", text: "sent from another thread" }),
      message("reports", { text: "\n<remote_reports>\n\nReports from threads this thread launched\n</remote_reports>" }),
      message("peer", { text: '[GOAT: the agent in GOAT thread "t-9" on linked environment "mac" sent this message, not the user.]\n\nhello' }),
      row("message", "answer", { message: { role: "assistant", text: "<remote_reports> quoted by the bot" } }),
      work("wake", { id: "notif:1", itemType: "notification", tone: "info", structuredPayload: { type: "notification", source: { kind: "delegated_task", taskIds: ["t-c"] } } }),
      work("thread-update", { id: "input:u1", itemType: "system_notice", tone: "info", label: "Update from another thread" }),
      work("watchdog-silent", { id: "input:w1", itemType: "system_notice", tone: "info", label: '[GOAT watchdog: SILENT_DEATH] Your worker for "lane" (thr_1) stopped.' }),
      work("watchdog-stall", { id: "notify:12", itemType: "system_notice", tone: "info", label: '"Fix CI" has made no progress for 20 minutes.' }),
      work("system-reports", { id: "input:r1", itemType: "system_notice", tone: "info", label: "<remote_reports>", structuredPayload: { type: "system_notice", message: "<remote_reports>\n..." } }),
      work("routine", { id: "notify:13", itemType: "system_notice", tone: "info", label: "Daily check ran", structuredPayload: { type: "system_notice", message: "Daily check ran" } }),
      work("notice", { id: "notif:2", itemType: "notification", tone: "info", structuredPayload: { type: "notification", source: { kind: "routine" } } }),
    ];
    expect(botChatRows(rows).map((r) => r.id)).toEqual(["mine", "slack", "paste-watchdog", "answer"]);
  });
});

it("keeps a queued human paste but removes relayed, child, and system/watchdog drafts", () => {
  const text = '[GOAT: the agent in GOAT thread "worker" on linked environment "mac" sent this message, not the user.]\n\nCheck this.';
  const input = { inputId: "paste", text, mode: "followup", source: { kind: "user" } } as const;
  expect(isBotChatDraft(input)).toBe(true);
  expect(isBotChatDraft({ ...input, createdBy: "agent", senderThreadId: "worker" })).toBe(false);
  expect(isBotChatDraft({ inputId: "wd", text: '[GOAT watchdog: SILENT_DEATH] Your worker stopped.', mode: "followup", source: { kind: "system" } })).toBe(false);
  expect(isBotChatDraft({ inputId: "ch", text: "Worker finished.", mode: "followup", source: { kind: "child", threadId: "t-1" } })).toBe(false);
});
