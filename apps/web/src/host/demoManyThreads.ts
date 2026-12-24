import { blankCard, item, line, type FakeWorld } from "./fakeHost.ts";

/** A large, deterministic sidebar fixture, in addition to the normal demo world. */
export function withManyThreads(world: FakeWorld, count = 500): FakeWorld {
  const now = Date.now();
  const projects = Array.from({ length: 4 }, (_, i) => `many-project-${i + 1}`);
  world.projects = projects.map((id) => ({ id, title: id, workspaceRoot: `/demo/${id}`, defaultModelSelection: null, scripts: [], createdAt: new Date(now).toISOString(), updatedAt: new Date(now).toISOString(), deletedAt: null }));
  for (let i = 0; i < count; i++) {
    const id = `many-thread-${i + 1}`;
    const projectId = `many-project-${(i % projects.length) + 1}`;
    const at = new Date(now - (i % 60) * 86400_000 - i * 1000).toISOString();
    const base = blankCard(id, "user", `Investigate project task ${i + 1}`, at, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: `/demo/${projectId}`, projectId });
    const card = { ...base, appliedSeq: 5, latestAnswerExcerpt: "Completed the requested investigation.",
      ...(i < 7 ? { status: "running" as const } : i < 14 ? { status: "needs_you" as const, needsYou: { kind: "question", summary: "Needs your input" } } : i < 20 ? { unread: true } : i < 50 ? { pinnedAt: at, pinOrderKey: `a${String(i - 20).padStart(3, "0")}` } : i < 70 ? { snoozedUntil: new Date(now + 86400_000).toISOString() } : { settledAt: at }) };
    const runId = `run-${id}`;
    const inputId = `input-${id}`;
    const lines = [
      line(1, at, { type: "thread.created", kind: card.kind, title: card.title, projectId, botId: card.botId, parent: card.parent, engine: card.engine, followUpMode: card.followUpMode }),
      line(2, at, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: `Investigate project task ${i + 1}`, clientRequestId: inputId }),
      line(3, at, { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null }),
      line(4, at, { type: "item.completed", runId, engineLocator: null, item: item(id, runId, `answer-${id}`, at, { type: "assistant_message", messageId: `answer-${id}`, text: "Completed the requested investigation.", streaming: false }) }),
      line(5, at, { type: "run.finished", runId, outcome: "completed" }),
    ];
    world.threads[id] = { card, lines };
  }
  return world;
}
