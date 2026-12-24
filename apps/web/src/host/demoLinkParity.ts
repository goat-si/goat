// Verification scene "link-parity" (e2e/link-parity.spec.ts, owner report 2026-12-24): one answer with every kind of link,
// said by the Reviewer bot, by one of its workers, in a thread and in that thread's side chat, so each surface can be
// checked for a click that does nothing.
import { demoWorld } from "./demoWorld.ts";
import { DEMO_ARTIFACT_IDS } from "./fakeArtifacts.ts";
import { blankCard, item, line, type FakeWorld } from "./fakeHost.ts";

export const LINK_PARITY_DOC = "/Users/jun/Developer/codex/docs/native-sessions.md";
const ANSWER = [
  "The fix is in [#7712](https://github.com/goat-si/goat/pull/7712), for [the cache issue](https://github.com/goat-si/goat/issues/7688).",
  "",
  "- Web page: [release notes](https://example.com/release-notes)",
  "- In the project: [format.ts](src/lib/format.ts#L3)",
  "- Outside it: [native-sessions.md](file://" + LINK_PARITY_DOC + "#L97)",
  "- Thread: [Update onboarding copy](goat-thread://v1/t-copy)",
].join("\n");

const ASKED = "2026-11-28T06:50:00Z";
const DONE = "2026-11-28T06:51:00Z";

export function linkParityWorld(): FakeWorld {
  const w = demoWorld();
  const say = (threadId: string, from: number) => {
    const run = "run-links-" + threadId;
    return [
      line(from, ASKED, { type: "input.accepted", inputId: "in-links-" + threadId, from: { kind: "user" }, mode: "steer", text: "Where is everything?", clientRequestId: "demo-links-" + threadId }),
      line(from + 1, ASKED, { type: "run.started", runId: run, inputIds: ["in-links-" + threadId], generation: 1, engineRef: null }),
      line(from + 2, DONE, { type: "item.completed", runId: run, engineLocator: null,
        item: item(threadId, run, "links-art-" + threadId, DONE, { type: "dynamic_tool", toolName: "mcp__goat__goat_artifact_create", input: { title: "Sidebar flicker report", kind: "html", clientRequestId: "demo-links-art-" + threadId }, outputOmitted: true,
          outputMeta: { artifact: { artifactId: DEMO_ARTIFACT_IDS.flicker, version: 2, kind: "html", title: "Sidebar flicker report" } } }) }),
      line(from + 3, DONE, { type: "item.completed", runId: run, engineLocator: null, item: item(threadId, run, "links-a-" + threadId, DONE, { type: "assistant_message", phase: "final_answer", messageId: "links-m-" + threadId, text: ANSWER, streaming: false }) }),
      line(from + 4, DONE, { type: "run.finished", runId: run, outcome: "completed" }),
    ];
  };
  const base = { model: "gpt-6.1-sol", cwd: "/Users/jun/Developer/web-dashboard", projectId: "web-dashboard" };
  const add = (card: FakeWorld["threads"][string]["card"]) => {
    w.threads[card.id] = { card: { ...card, latestAnswerExcerpt: "Every kind of link." }, lines: say(card.id, 1) };
  };
  add(blankCard("t-links", "user", "Every kind of link", DONE, { ...base, botId: null, parent: null }));
  add({ ...blankCard("t-side-links", "user", "Side 1", DONE, { ...base, botId: null, parent: null }), sideChatOf: "t-links" });
  add(blankCard("t-worker-links", "worker", "Collect the links", DONE, { ...base, botId: "reviewer", parent: { threadId: "t-reviewer", byItemId: "r1-tool" } }));
  const bot = w.threads["t-reviewer"];
  if (bot) {
    bot.lines.push(...say("t-reviewer", bot.lines.length + 1));
    bot.lines = bot.lines.map((entry, index) => ({ ...entry, seq: index + 1 }));
    bot.card = { ...bot.card, appliedSeq: bot.lines.length };
  }
  w.hostFiles = {
    [LINK_PARITY_DOC]: "# Native sessions\n\n" + Array.from({ length: 118 }, (_, n) => (n === 94 ? "The session id is read from the rollout file." : "Note " + (n + 1))).join("\n"),
  };
  return w;
}
