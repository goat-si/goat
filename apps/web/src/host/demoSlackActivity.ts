// Scene "bot-slack-activity" (owner 2026-12-10, bot Activity and Slack): Reviewer holds two Slack conversations the host
// opened for Slack messages (thread ids thr_slack_<hash>, kind bot, parent the bot's session; goat2-host-core
// slack_runtime/flow.rs), one still answering and one done, beside its workers. The bot's Activity lists them under
// Slack & channels with the four counts, and the Active Work pill marks the live one with Slack's logo. Each conversation
// ran a tool, so a Split view of it shows the conversation only and the full thread view shows the trace.
import { blankCard, item, line, type FakeWorld } from "./fakeHost.ts";
import type { LogLine, ThreadCard } from "./wire.ts";

const REVIEWER = "t-reviewer";
const at = (h: number, m: number, s = 0) => new Date(2026, 10, 28, h, m, s).toISOString();
type Ev = Parameters<typeof line>[2];

function conversation(id: string, title: string, ask: string, verb: string, summary: string, answer: string | null, h: number, m: number) {
  const card: ThreadCard = {
    ...blankCard(id, "bot", title, at(h, m + 2), { botId: "reviewer", parent: { threadId: REVIEWER, byItemId: "slack-" + id }, model: "gpt-6.1-sol", cwd: "~/Developer/opencodex", projectId: null }),
    ...(answer === null ? { status: "running" as const, activeRunId: "run-" + id, activeRunStartedAt: at(h, m) } : { latestAnswerExcerpt: answer }),
  };
  const events: Array<[string, Ev]> = [
    [at(h, m), { type: "thread.created", kind: card.kind, title: card.title, projectId: card.projectId, botId: card.botId, parent: card.parent, engine: card.engine, followUpMode: card.followUpMode }],
    [at(h, m), { type: "input.accepted", inputId: "in-" + id, from: { kind: "user" }, mode: "followup", text: ask, clientRequestId: "demo-" + id }],
    [at(h, m), { type: "run.started", runId: "run-" + id, inputIds: ["in-" + id], generation: 1, engineRef: null }],
    [at(h, m, 30), { type: "item.completed", runId: "run-" + id, engineLocator: null, item: item(id, "run-" + id, id + "-tool", at(h, m, 30), { type: "dynamic_tool", toolName: verb, input: null, toolSummary: summary }) }],
  ];
  if (answer !== null) {
    events.push(
      [at(h, m + 2), { type: "item.completed", runId: "run-" + id, engineLocator: null, item: item(id, "run-" + id, id + "-a", at(h, m + 2), { type: "assistant_message", messageId: "m-" + id, text: answer, streaming: false }) }],
      [at(h, m + 2), { type: "run.finished", runId: "run-" + id, outcome: "completed" }],
    );
  }
  const lines: LogLine[] = events.map(([t, ev], i) => line(i + 1, t, ev));
  return { card: { ...card, appliedSeq: lines.length }, lines };
}

export function withSlackConversations(w: FakeWorld): FakeWorld {
  w.threads["thr_slack_7712merge"] = conversation(
    "thr_slack_7712merge", "Slack: is #7712 safe to merge?", "Is #7712 safe to merge?", "Ran", "pnpm test 81 passed", null, 15, 36,
  );
  w.threads["thr_slack_standupnotes"] = conversation(
    "thr_slack_standupnotes", "Slack: post today's review summary", "Post today's review summary here.", "Read", "3 review threads",
    "Posted: two reviews done, one fix in progress.", 14, 50,
  );
  return w;
}
