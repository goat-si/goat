// A cloud session's conversation as the log lines of a thread, so the thread's own timeline draws it. Providers tell a different amount:
// every entry, only the last words, or nothing. What is not known is left out.
import type { CloudAgentSessionState, CloudAgentTimelineEntry } from "@goat2/contracts-rs";
import type { LogLine, TurnItem } from "../host/wire.ts";
import { pageUrl } from "./cloudGate.ts";
import { asksProvider } from "./cloudLifecycle.ts";

export interface CloudLineText {
  readonly steps: (count: number) => string;
  /** Markdown that links the page. */
  readonly pullRequest: (page: string) => string;
  readonly failed: string;
  /** Said once for a provider that tells nothing of the conversation here. Absent: it tells something. */
  readonly elsewhere?: string;
}

export function cloudLines(session: CloudAgentSessionState, timeline: ReadonlyArray<CloudAgentTimelineEntry> | undefined, text: CloudLineText): LogLine[] {
  const lines: LogLine[] = [];
  const working = asksProvider(session.lifecycle);
  let run: string | null = null;
  let last = session.createdAt;
  let ordinal = 0;
  const add = (at: string, event: object) => { lines.push({ v: 1, seq: lines.length + 1, at, ...event } as LogLine); last = at; };
  const start = (at: string, id: string, inputIds: readonly string[]) => {
    run = "cloud:" + session.id + ":" + id;
    add(at, { type: "run.started", runId: run, inputIds, generation: 1, engineRef: null });
  };
  const finish = (outcome: "completed" | "failed") => {
    if (run !== null) add(last, { type: "run.finished", runId: run, outcome });
    run = null;
  };
  const item = (at: string, id: string, status: "completed" | "failed", title: string | null, body: object) => {
    if (run === null) start(at, id, []);
    add(at, { type: "item.completed", runId: run, engineLocator: null, item: {
      id, threadId: session.id, runId: run, providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: (ordinal += 1),
      status, title, startedAt: at, completedAt: at, updatedAt: at, ...body,
    } as TurnItem });
  };
  const say = (at: string, id: string, words: string) => item(at, id, "completed", null, { type: "assistant_message", messageId: id, phase: "final_answer", text: words, streaming: false });
  const note = (at: string, id: string, words: string) => item(at, id, "completed", null, { type: "system_notice", message: words, severity: "info" });
  const fail = (at: string, id: string, why: string) => item(at, id, "failed", null, { type: "system_notice", message: why, severity: "warning" });

  /** What the agent said since the last message to it. */
  let answer = "";
  let failed = false;
  for (const entry of timeline ?? []) {
    const id = "entry-" + entry.id;
    const words = entry.text?.trim() ?? "";
    const page = pageUrl(entry.url);
    if (entry.kind === "user_message" && words) {
      finish(failed ? "failed" : "completed");
      answer = "";
      failed = false;
      add(entry.at, { type: "input.accepted", inputId: id, from: { kind: "user" }, mode: "followup", text: words, clientRequestId: id });
      start(entry.at, id, [id]);
    } else if (entry.kind === "agent_message" && words) {
      say(entry.at, id, words);
      answer = words;
    } else if (entry.kind === "tool_summary" && entry.count) {
      item(entry.at, id, "completed", text.steps(entry.count), { type: "dynamic_tool", toolName: text.steps(entry.count), input: {} });
    } else if (entry.kind === "pull_request" && page) say(entry.at, id, text.pullRequest(page));
    else if (entry.kind === "error") {
      fail(entry.at, id, words || text.failed);
      failed = true;
    }
  }
  const message = session.message?.trim() ?? "";
  if (session.lifecycle === "failed") {
    if (!failed && (lines.length > 0 || message)) fail(session.updatedAt, "last", message || text.failed);
    failed = true;
  } else if (text.elsewhere) {
    if (lines.length > 0) note(session.updatedAt, "last", text.elsewhere);
  } else if (session.messageIsNote && message) {
    // A note about a session nobody can tell the state of stands beside its Send (CloudThreadComposer.tsx).
    if (session.lifecycle !== "not_reported") note(session.updatedAt, "last", message);
  } else if (message && !answer.startsWith(message)) say(session.updatedAt, "last", message);
  if (!working) finish(failed ? "failed" : "completed");
  else if (run === null) start(last, "now", []);
  return lines;
}
