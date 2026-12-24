// Verification scene "side-chat-opens" (e2e/side-chat-opens.spec.ts, owner report 2026-12-24): a side chat beside the
// t-copy thread whose answer links documents outside the workspace (a line, a line range), a file inside it, an
// attached note and the artifact it made, so each kind can be opened from the side chat.
import { effectiveThreadCwd } from "@goat2/client";
import { demoWorld } from "./demoWorld.ts";
import { DEMO_ARTIFACT_IDS } from "./fakeArtifacts.ts";
import { blankCard, item, line, type FakeWorld } from "./fakeHost.ts";

const DOCS = "/Users/jun/Developer/codex";
const SIDE_OPENS_MAIN = "t-copy";
const SIDE_OPENS_THREAD = "t-side-opens";

export function sideChatOpensWorld(): FakeWorld {
  const w = demoWorld();
  const main = w.threads[SIDE_OPENS_MAIN];
  if (!main) return w;
  const asked = "2026-11-28T06:20:00Z";
  const done = "2026-11-28T06:21:00Z";
  const run = "run-side-opens";
  const card = {
    ...blankCard(SIDE_OPENS_THREAD, "user", "Side 1", asked, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: effectiveThreadCwd(main.card) ?? "/demo", projectId: main.card.projectId ?? null }),
    sideChatOf: main.card.id,
  };
  const answer = [
    "Resume passes the session id through, and the note has the details:",
    "",
    "- [codex-resume-argv.ts](" + DOCS + "/src/codex-resume-argv.ts#L20)",
    "- [native-sessions.md](file://" + DOCS + "/docs/native-sessions.md#L97-L100)",
    "",
    "The findings are saved as an artifact.",
  ].join("\n");
  w.threads[card.id] = {
    card,
    lines: [
      line(1, asked, { type: "input.accepted", inputId: "in-side-opens", from: { kind: "user" }, mode: "steer", text: "How does resume pick its session?", clientRequestId: "demo-side-opens", attachments: [{ type: "file", id: "demo-side-note", name: "resume-notes.md", mimeType: "text/markdown", sizeBytes: 64 }] }),
      line(2, asked, { type: "run.started", runId: run, inputIds: ["in-side-opens"], generation: 1, engineRef: null }),
      line(3, done, { type: "item.completed", runId: run, engineLocator: null,
        item: item(card.id, run, "side-opens-art", done, { type: "dynamic_tool", toolName: "mcp__goat__goat_artifact_create", input: { title: "Sidebar flicker report", kind: "html", clientRequestId: "demo-side-art" }, outputOmitted: true,
          outputMeta: { artifact: { artifactId: DEMO_ARTIFACT_IDS.flicker, version: 2, kind: "html", title: "Sidebar flicker report" } } }) }),
      line(4, done, { type: "item.completed", runId: run, engineLocator: null, item: item(card.id, run, "side-opens-a", done, { type: "assistant_message", phase: "final_answer", messageId: "side-opens-m", text: answer, streaming: false }) }),
      line(5, done, { type: "run.finished", runId: run, outcome: "completed" }),
    ],
  };
  const numbered = (count: number, text: (n: number) => string) => Array.from({ length: count }, (_, index) => text(index + 1)).join("\n");
  w.hostFiles = {
    [DOCS + "/src/codex-resume-argv.ts"]: numbered(40, (n) => (n === 20 ? "export const resumeArgv = (sessionId: string) => [\"resume\", sessionId];" : "// resume argv, line " + n)),
    [DOCS + "/docs/native-sessions.md"]: "# Native sessions\n\n" + numbered(118, (n) => (n === 95 ? "The session id is read from the rollout file." : "Note " + n + "  ")),
  };
  return w;
}
