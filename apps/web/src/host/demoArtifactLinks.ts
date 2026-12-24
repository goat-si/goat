// Verification scene "artifact-links" (e2e/artifact-links.spec.ts, owner report 2026-12-24): a thread, its side chat and
// the Reviewer bot each name an artifact another thread made, with a goat-artifact link.
import { DEMO_ARTIFACT_IDS } from "./fakeArtifacts.ts";
import { item, line, type FakeWorld } from "./fakeHost.ts";
import { sideChatOpensWorld } from "./demoSideChatOpens.ts";

const LINK = "[Flicker report](goat-artifact://v1/" + DEMO_ARTIFACT_IDS.flicker + ")";

function say(w: FakeWorld, threadId: string, asked: string, answer: string) {
  const thread = w.threads[threadId];
  if (!thread) return;
  const at = "2026-11-28T06:30:00Z";
  const run = "run-artifact-links";
  thread.lines.push(
    line(0, at, { type: "input.accepted", inputId: "in-artifact-links", from: { kind: "user" }, mode: "steer", text: asked, clientRequestId: "demo-artifact-links-" + threadId }),
    line(0, at, { type: "run.started", runId: run, inputIds: ["in-artifact-links"], generation: 1, engineRef: null }),
    line(0, at, { type: "item.completed", runId: run, engineLocator: null, item: item(threadId, run, "artifact-links-a", at, { type: "assistant_message", phase: "final_answer", messageId: "artifact-links-m", text: answer, streaming: false }) }),
    line(0, at, { type: "run.finished", runId: run, outcome: "completed" }),
  );
  thread.lines = thread.lines.map((l, n) => ({ ...l, seq: n + 1 }));
  thread.card = { ...thread.card, appliedSeq: thread.lines.length };
}

export function artifactLinksWorld(): FakeWorld {
  const w = sideChatOpensWorld();
  const answer = [
    "The UX thread finished its check. " + LINK + " has the measurements and the before and after frames.",
    "",
    "The version we agreed on is [Flicker report, first version](goat-artifact://v1/" + DEMO_ARTIFACT_IDS.flicker + "?version=1), and the lab machine keeps [Trace viewer](goat-artifact://v1/" + DEMO_ARTIFACT_IDS.studio + "?host=lab-machine).",
  ].join("\n");
  say(w, "t-copy", "Where did the flicker check end up?", answer);
  say(w, "t-side-opens", "Is there a report?", "Yes, " + LINK + ".");
  say(w, "t-reviewer", "Where did the flicker check end up?", answer);
  return w;
}
