import { blankCard, item, line, type FakeHost, type FakeWorld } from "../host/fakeHost.ts";
import type { Transport } from "../host/transport.ts";

/**
 * Part 3 #4 scale fixture (docs/lanes/goat2_ts_p3_many_agents_perf.md): a thread with 30 running subagents. Two families on
 * top of any world (the perf tests put it on the PRD Part 11 world, withPerfThreads):
 * - SWARM_PARENT: a running thread with 30 running task children (card.parent set, as task.create / thread.start make
 *   them). The thread view's subagent summary, the composer's background-work banner and the Agents tab draw these.
 * - SWARM_LAUNCHER: a thread with 30 running launched threads (card.launchedBy, as thread.launch makes them). The sidebar
 *   folds them under the launcher's row (v1 SidebarLaunchGroup).
 * streamSwarm() then plays the host's card frames for them: every finished item of a running child changes its card
 * (updatedAt, appliedSeq, cardSeq), here one child after another at a fixed rate.
 */
export const SWARM_SIZE = 30;
export const SWARM_PARENT = "perf-swarm";
export const SWARM_LAUNCHER = "perf-swarm-launcher";
export const swarmChildId = (i: number) => "perf-swarm-child-" + (i + 1);
export const swarmLaunchedId = (i: number) => "perf-swarm-launched-" + (i + 1);

type Card = FakeWorld["threads"][string]["card"];

function runningThread(id: string, title: string, at: string, patch: Partial<Card>, extraLines: (seq: number) => FakeWorld["threads"][string]["lines"] = () => []) {
  const base = blankCard(id, patch.parent ? "worker" : "user", title, at, { botId: null, parent: patch.parent ?? null, model: "gpt-6.1-sol", cwd: "/demo/perf", projectId: null });
  const runId = "run-" + id;
  const inputId = "input-" + id;
  const card: Card = { ...base, appliedSeq: 4, status: "running", activeRunId: runId, latestAnswerExcerpt: "Working through the assigned slice.", ...patch };
  const lines = [
    line(1, at, { type: "thread.created", kind: card.kind, title: card.title, projectId: null, botId: null, parent: card.parent, engine: card.engine, followUpMode: card.followUpMode }),
    line(2, at, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: title, clientRequestId: inputId }),
    line(3, at, { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null }),
    line(4, at, { type: "item.completed", runId, engineLocator: null, item: item(id, runId, "answer-" + id, at, { type: "assistant_message", messageId: "answer-" + id, text: "Working through the assigned slice.", streaming: false }) }),
    ...extraLines(5),
  ];
  return { card: { ...card, appliedSeq: lines.length }, lines };
}

export function withSubagentSwarm(world: FakeWorld, now = Date.now()): FakeWorld {
  const at = (minutesAgo: number) => new Date(now - minutesAgo * 60_000).toISOString();
  world.threads[SWARM_PARENT] = runningThread(SWARM_PARENT, "Swarm: audit 30 packages", at(0.5), {
    children: { running: SWARM_SIZE, total: SWARM_SIZE, needsYou: 0, failed: 0, done: 0 },
  }, (seq) => Array.from({ length: SWARM_SIZE }, (_, i) => line(seq + i, at(0.5), { type: "child.started", childThreadId: swarmChildId(i), task: "Audit package " + (i + 1) + " and report what breaks.", byItemId: "spawn-" + (i + 1) })));
  for (let i = 0; i < SWARM_SIZE; i++) {
    world.threads[swarmChildId(i)] = runningThread(swarmChildId(i), "Audit package " + (i + 1), at(0.4), { parent: { threadId: SWARM_PARENT, byItemId: "spawn-" + (i + 1) } });
  }
  world.threads[SWARM_LAUNCHER] = runningThread(SWARM_LAUNCHER, "Swarm launcher", at(0.6), {});
  for (let i = 0; i < SWARM_SIZE; i++) {
    world.threads[swarmLaunchedId(i)] = runningThread(swarmLaunchedId(i), "Launched slice " + (i + 1), at(0.55), {
      launchedBy: { kind: "launch", threadId: SWARM_LAUNCHER, environmentId: null, environmentLabel: null, threadTitle: "Swarm launcher", via: "thread_launch" },
    });
  }
  return world;
}

/** FakeHost's log and card writers (private there; the perf fixture drives them as the host's run loop would). */
type FakeInternals = { world: FakeWorld; opts: { now: () => string }; append(t: FakeWorld["threads"][string], ev: unknown): void; touch(t: FakeWorld["threads"][string], patch: Partial<Card>): void };

/** One finished item of a running child, as the host sends it: an item.completed line, then the card frame (updatedAt,
 * appliedSeq, cardSeq and the latest answer move). */
export function swarmTick(fake: FakeHost, id: string, n: number) {
  const internals = fake as unknown as FakeInternals;
  const t = internals.world.threads[id];
  if (!t) throw new Error("No swarm thread " + id);
  const runId = t.card.activeRunId ?? "run-" + id;
  const text = "Step " + n + ": checked another module.";
  internals.append(t, { type: "item.completed", runId, engineLocator: null, item: item(id, runId, "tick-" + id + "-" + n, internals.opts.now(), { type: "assistant_message", messageId: "tick-" + id + "-" + n, text, streaming: false }) });
  internals.touch(t, { latestAnswerExcerpt: text });
}

/** A child's run finishing: no active run, completed outcome, idle; it reports to its parent (child.reported) and the
 * parent's child counts follow. */
export function finishSwarmThread(fake: FakeHost, id: string) {
  const internals = fake as unknown as FakeInternals;
  const t = internals.world.threads[id];
  if (!t) throw new Error("No swarm thread " + id);
  const runId = t.card.activeRunId ?? "run-" + id;
  internals.append(t, { type: "run.finished", runId, outcome: "completed" });
  const { activeRunId: _ended, activeRunStartedAt: _startedAt, ...idle } = t.card;
  t.card = idle;
  internals.touch(t, { status: "idle", latestRunOutcome: "completed", latestRunCompletedAt: internals.opts.now() });
  // The host republishes the parent when its child counts change (ChildCounts).
  const parent = t.card.parent ? internals.world.threads[t.card.parent.threadId] : undefined;
  if (parent) {
    internals.append(parent, { type: "child.reported", childThreadId: id, childRunId: runId, status: "completed", summary: "Done: no breaking changes.", childCursor: { epoch: t.card.epoch, seq: t.lines.at(-1)?.seq ?? 0 } });
    const c = parent.card.children;
    internals.touch(parent, { children: { ...c, running: Math.max(0, c.running - 1), done: (c.done ?? 0) + 1 } });
  }
}

/**
 * Plays the host's card frames for the swarm: `perSecond` finished items per second, round-robin over `ids` (swarmTick).
 * Returns stop(), which says how many were sent.
 */
export function streamSwarm(fake: FakeHost, ids: readonly string[], perSecond: number): () => number {
  let n = 0;
  const timer = setInterval(() => {
    const id = ids[n % ids.length];
    if (id === undefined) return;
    n++;
    swarmTick(fake, id, n);
  }, 1000 / perSecond);
  return () => { clearInterval(timer); return n; };
}

/**
 * FakeHost as the client meets a real host: every frame is serialized and decoded on its own, as the WebSocket transport
 * does (JSON.parse per message, transport.ts), so a card's unchanged nested fields are new objects on every frame.
 * FakeHost alone hands over its own objects and would hide work a real frame causes.
 */
export function wireFrames(fake: FakeHost): Transport {
  return new Proxy(fake, {
    get(target, key) {
      if (key === "onFrame") return (cb: Parameters<Transport["onFrame"]>[0]) => target.onFrame((frame) => cb(JSON.parse(JSON.stringify(frame))));
      const value = Reflect.get(target, key, target) as unknown;
      return typeof value === "function" ? (value as (...args: unknown[]) => unknown).bind(target) : value;
    },
  });
}
