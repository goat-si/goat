import type { LogLine } from "@goat2/contracts-rs";
import { describe, expect, it } from "vite-plus/test";
import { applyThreadEvent, emptyThreadState, projectGoat2Thread } from "./threadProjection.ts";

// goat2_p7_host_events S2/S3: the host's own notices on a bot thread (a stalled worker from the watchdog, a routine
// firing missed while GOAT was off) are quiet system notices in every client, never the bot's reply. The phone and the
// web share this projection with the web timeline's rule (apps/web projectThread.ts).
const at = (s: number) => new Date(Date.UTC(2026, 11, 5, 9, 0, s)).toISOString();
const base = (seq: number) => ({ v: 1, seq, at: at(seq) });

function feed(lines: ReadonlyArray<LogLine>) {
  let state = emptyThreadState("t-bot");
  for (const line of lines) state = applyThreadEvent(state, { type: "thread_event", subId: "sub-1", threadId: "t-bot", line });
  return state;
}

describe("bot host notices", () => {
  it("projects watchdog and routine notices as system notices and keeps session replies as the bot's", () => {
    const stallText = '"Fix CI" has made no progress for 20 minutes. It may be stuck: stop it, or keep waiting.';
    const missedText = "Missed 9:00 run of Daily PR check (GOAT was off).";
    const state = feed([
      { ...base(1), type: "thread.created", kind: "bot", title: "GOAT", projectId: null, botId: "main", parent: null, engineRef: null,
        engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" }, followUpMode: "followup" },
      { ...base(2), type: "user.notified", runId: null, kind: "result", text: "Here is the summary.", source: "fixed" },
      { ...base(3), type: "user.notified", runId: null, kind: "notice", text: stallText, source: "watchdog", stall: { threadId: "t-w", runId: "r-w", lastActivityAt: at(0) } },
      { ...base(4), type: "user.notified", runId: null, kind: "notice", text: missedText, source: "routine" },
    ] as unknown as LogLine[]);
    const items = projectGoat2Thread(state).turnItems;
    expect(items.filter((i) => i.type === "assistant_message").map((i) => (i.type === "assistant_message" ? i.text : ""))).toEqual(["Here is the summary."]);
    expect(items.filter((i) => i.type === "system_notice").map((i) => (i.type === "system_notice" ? i.message : ""))).toEqual([stallText, missedText]);
  });

  it("preserves agent sender attribution and human creationSource across provider echoes on normal threads", () => {
    const echoItem = (id: string, runId: string, ordinal: number, text: string) => ({
      id,
      threadId: "t-bot",
      runId,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal,
      status: "completed" as const,
      title: null,
      startedAt: at(ordinal),
      completedAt: at(ordinal),
      updatedAt: at(ordinal),
      type: "user_message" as const,
      messageId: id,
      inputIntent: "turn_start" as const,
      text,
      attachments: [],
      createdBy: "user" as const,
      creationSource: "provider" as const,
    });
    const state = feed([
      { ...base(1), type: "thread.created", kind: "normal", title: "Worker", projectId: null, botId: null, parent: null, engineRef: null,
        engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "gpt-5" }, runtimeMode: "full-access", cwd: "/repo" }, followUpMode: "followup" },
      { ...base(2), type: "input.accepted", inputId: "in-agent", clientRequestId: "cr-1", from: { kind: "system" }, createdBy: "agent", creationSource: "mcp", senderThreadId: "thr_parent", text: "Build finished", mode: "followup" },
      { ...base(3), type: "run.started", runId: "run-1", inputIds: ["in-agent"] },
      { ...base(4), type: "item.completed", runId: "run-1", item: echoItem("in-agent", "run-1", 1, "Build finished") },
      { ...base(5), type: "input.accepted", inputId: "in-human", clientRequestId: "cr-2", from: { kind: "user" }, createdBy: "user", creationSource: "mobile", text: '[GOAT: the agent in GOAT thread "x" sent this message, not the user.]', mode: "followup" },
      { ...base(6), type: "run.started", runId: "run-2", inputIds: ["in-human"] },
      { ...base(7), type: "item.completed", runId: "run-2", item: echoItem("in-human", "run-2", 2, '[GOAT: the agent in GOAT thread "x" sent this message, not the user.]') },
    ] as unknown as LogLine[]);
    const users = projectGoat2Thread(state).turnItems.filter((i) => i.type === "user_message");
    expect(users).toHaveLength(2);
    expect(users[0]).toMatchObject({ createdBy: "agent", creationSource: "mcp", senderThreadId: "thr_parent" });
    expect(users[1]).toMatchObject({ createdBy: "user", creationSource: "mobile" });
  });
});

