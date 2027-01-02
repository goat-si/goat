import { blankCard, item, line, type FakeWorld } from "./fakeHost.ts";
import type { ThreadLiveWork } from "@goat2/contracts-rs";
import type { ThreadCard } from "./wire.ts";

export function withWorkerGraph(world: FakeWorld) {
  const ago = (seconds: number) => new Date(Date.now() - seconds * 1000).toISOString();
  const root = "t-coordinator";
  const add = (id: string, title: string, owner: string | null, seconds: number, extra: Partial<ThreadCard>) => {
    const at = ago(seconds);
    const parent = owner ? { threadId: owner, byItemId: id } : null;
    const card = { ...blankCard(id, owner ? "worker" : "user", title, at, { botId: null, parent, model: "codex", cwd: "/demo", projectId: "opencodex" }), ...extra };
    const lines = [line(1, at, { type: "thread.created", kind: card.kind, title, projectId: card.projectId, botId: null, parent, engine: card.engine, followUpMode: "steer" })];
    if (card.activeRunId) lines.push(line(2, at, { type: "run.started", runId: card.activeRunId, generation: 1, inputIds: [], engineRef: null }));
    return world.threads[id] = { card: { ...card, appliedSeq: lines.length }, lines };
  };
  const live = (id: string, seconds: number) => ({ activeRunId: id, status: "running" as const, activeRunStartedAt: ago(seconds) });
  const title = "Coordinate the release";
  const lead = add(root, title, null, 850, { ...live("release", 850), children: { total: 191, running: 1 } });
  const launch = { kind: "launch", via: "thread_launch", threadId: root, threadTitle: title, environmentId: null, environmentLabel: null } as const;
  add("layout", "Review the desktop layout", null, 512, { ...live("layout", 512), launchedBy: launch, children: { total: 1, running: 1 } });
  const done = { latestRunOutcome: "completed" } as const;
  add("carry", "Carry the open pull requests", null, 940, { ...done, launchedBy: launch });
  add("carry-build", "Rebuild the Linux package", null, 388, { ...live("carry-build", 388), machine: { nodeId: "peer-buildbox", name: "Build Box" },
    launchedBy: { ...launch, via: "delegate_task", threadId: "carry", threadTitle: "Carry the open pull requests", environmentId: "goat2-local" } });
  add("carry-review", "Review the merged changes", "carry", 620, done);
  add("carry-check", "Recheck the failing test", "carry-review", 84, live("carry-check", 84));
  add("narrow", "Check narrow panels", "layout", 148, live("narrow", 148));
  add("tests", "Run integration tests", null, 410, { status: "queued", launchedBy: launch });
  add("notes", "Review release notes", root, 295, { ...live("notes", 295), status: "needs_you", needsYou: { kind: "approval", summary: "Review release notes" } });
  for (let i = 1; i <= 190; i++) add("past-" + i, "Build check " + i, root, 3600 + i, {
    latestRunOutcome: i % 3 === 0 ? "failed" : i % 3 === 1 ? "completed" : "stopped_by_person",
  });
  lead.lines.splice(1, 0, line(2, ago(850), { type: "input.accepted", from: { kind: "user" }, mode: "followup", inputId: "plan", clientRequestId: "plan", text: "Check the desktop layout and run the integration tests. Flag anything that needs my review." }));
  lead.lines[2] = line(3, ago(850), { type: "run.started", runId: "release", generation: 1, inputIds: ["plan"], engineRef: null });
  const at = ago(76);
  const native = item(root, "release", "review", at, { type: "subagent", origin: "provider_native", driver: "codex", providerInstanceId: "codex", childThreadId: null, subagentId: "check", prompt: "Check keyboard navigation", result: null });
  lead.lines.push(line(4, at, { type: "item.completed", runId: "release", engineLocator: null, item: { ...native, status: "running", title: "Keyboard navigation" } }));
  lead.card.appliedSeq = lead.lines.length;
  // Its parent ended before this history begins.
  const liveWork: ThreadLiveWork = { revision: 1, total: 1, items: [{ driver: "codex", kind: "subagent", status: "running", runId: "release",
    taskId: "contrast", itemId: "contrast", parentTaskId: "older", title: "Measure contrast", startedAt: ago(52), updatedAt: ago(0) }] };
  Object.assign(lead, { liveWork });
  return world;
}
