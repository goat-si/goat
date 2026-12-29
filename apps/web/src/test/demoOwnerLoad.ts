import { blankCard, item, line, type FakeWorld } from "../host/fakeHost.ts";
import type { LogLine, ThreadCard } from "../host/wire.ts";

// Q5 goat2_ts_web_perf (docs/lanes/goat2_ts_web_perf.md): the owner's load, as the owner uses GOAT 2 on 2026-12-05.
// 150 local threads in the sidebar (24 running), 36 threads on 3 other machines relayed into the sidebar (12 running),
// and one long thread of 1,000 turns (3,000 timeline items: the question, a command and the answer per turn) with a
// checkpoint every 10 turns, as the host writes them, so a fresh open replays only the tail. Deterministic but for the clock.

export const OWNER_LOCAL_CARDS = 150;
export const OWNER_LOCAL_RUNNING = 24;
export const OWNER_PEERS = [
  { nodeId: "peer-studio", name: "mac-studio" },
  { nodeId: "peer-lidge", name: "lidge" },
  { nodeId: "peer-cc12", name: "cc-12" },
] as const;
export const OWNER_REMOTE_PER_PEER = 12;
export const OWNER_REMOTE_RUNNING_PER_PEER = 4;
export const OWNER_LONG_THREAD = "owner-long";
export const OWNER_LONG_TURNS = Number((import.meta as { env?: Record<string, string | undefined> }).env?.VITE_GOAT2_PERF_LONG_TURNS ?? 1000);
export const OWNER_CHECKPOINT_EVERY = 10;

type Card = ThreadCard;

export const ownerRemoteId = (peer: number, n: number) => "owner-remote-" + (peer + 1) + "-" + (n + 1);

const FOLD = {
  activeRunId: null, activeRunInputIds: [], activeRunReachedEngine: false, heldInputs: [], runningChildIds: [],
  lastRunOutcome: "completed" as const, counters: { inputs: 1, runs: 1, items: 1 }, queuedInputs: [], openRequests: [],
};

function shortTurnLines(id: string, title: string, at: string, running: boolean): LogLine[] {
  const runId = "run-" + id;
  const inputId = "input-" + id;
  return [
    line(1, at, { type: "thread.created", kind: "user", title, projectId: null, botId: null, parent: null, engine: blankCard(id, "user", title, at, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: "/demo/owner" }).engine, followUpMode: "steer" }),
    line(2, at, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: title, clientRequestId: inputId }),
    line(3, at, { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null }),
    line(4, at, { type: "item.completed", runId, engineLocator: null, item: item(id, runId, "answer-" + id, at, { type: "assistant_message", messageId: "answer-" + id, text: "Completed the requested investigation.", streaming: false }) }),
    ...(running ? [] : [line(5, at, { type: "run.finished", runId, outcome: "completed" })]),
  ];
}

/** The answer of turn n of the long thread: a few hundred characters of markdown, varied by n. */
export function longTurnAnswer(n: number): string {
  return "Turn " + (n + 1) + ": the loader now normalises the separators before hashing, so both spellings share one cache key.\n\n" +
    "- `src/cache/key.ts` builds the key from the normalised path.\n- The refresh task takes the session lock (" + (n % 7) + " retries).\n\n" +
    "Next I rerun the integration suite and compare the hit rate (" + (60 + (n % 30)) + "%).";
}

/** The long thread's log: per turn input.accepted, run.started, a command, the answer, run.finished; a checkpoint every
 * OWNER_CHECKPOINT_EVERY turns. */
export function longThreadLines(id: string, turns: number, start: number): { card: Card; lines: LogLine[] } {
  const title = "Long investigation";
  const at0 = new Date(start).toISOString();
  const card: Card = { ...blankCard(id, "user", title, at0, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: "/demo/owner" }) };
  const lines: LogLine[] = [line(1, at0, { type: "thread.created", kind: "user", title, projectId: null, botId: null, parent: null, engine: card.engine, followUpMode: "steer" })];
  let seq = 1;
  for (let n = 0; n < turns; n++) {
    const at = new Date(start + n * 30_000).toISOString();
    const runId = id + "-run-" + n;
    const inputId = id + "-input-" + n;
    lines.push(line(++seq, at, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: "Step " + (n + 1) + ": check the cache key for module " + (n % 40) + ".", clientRequestId: inputId }));
    lines.push(line(++seq, at, { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null }));
    lines.push(line(++seq, at, { type: "item.completed", runId, engineLocator: null, item: item(id, runId, id + "-cmd-" + n, at, { type: "command_execution", input: "pnpm vitest run src/cache/key" + (n % 40) + ".test.ts", output: "Test Files  1 passed (1)\n     Tests  " + (3 + (n % 9)) + " passed", exitCode: 0 }) }));
    lines.push(line(++seq, at, { type: "item.completed", runId, engineLocator: null, item: item(id, runId, id + "-answer-" + n, at, { type: "assistant_message", messageId: id + "-answer-" + n, text: longTurnAnswer(n), streaming: false }) }));
    lines.push(line(++seq, at, { type: "run.finished", runId, outcome: "completed" }));
    if ((n + 1) % OWNER_CHECKPOINT_EVERY === 0) lines.push(line(++seq, at, { type: "checkpoint", card: { ...card, appliedSeq: seq }, fold: FOLD }));
  }
  const last = lines[lines.length - 1]?.at ?? at0;
  return { card: { ...card, appliedSeq: seq, updatedAt: last, settledAt: last, latestAnswerExcerpt: "Turn " + turns + ": the loader now normalises the separators." }, lines };
}

/**
 * Adds the owner's load to the world: local user threads up to OWNER_LOCAL_CARDS cards (OWNER_LOCAL_RUNNING running,
 * counting the world's own), OWNER_REMOTE_PER_PEER relayed cards per peer (OWNER_REMOTE_RUNNING_PER_PEER running), and the
 * long thread. `running: false` leaves every added thread settled (the idle CPU case).
 */
export function withOwnerLoad(world: FakeWorld, { now = Date.now(), running = true, longTurns = OWNER_LONG_TURNS }: { now?: number; running?: boolean; longTurns?: number } = {}): FakeWorld {
  let localRunning = Object.values(world.threads).filter((t) => t.card.status === "running").length;
  const settledAt = (i: number) => new Date(now - (i + 1) * 60_000).toISOString();
  const long = longThreadLines(OWNER_LONG_THREAD, longTurns, now - longTurns * 30_000 - 3_600_000);
  world.threads[OWNER_LONG_THREAD] = long;
  let i = 0;
  while (Object.keys(world.threads).length < OWNER_LOCAL_CARDS) {
    const id = "owner-thread-" + (i + 1);
    const title = "Owner task " + (i + 1);
    const at = settledAt(i);
    const isRunning = running && localRunning < OWNER_LOCAL_RUNNING;
    if (isRunning) localRunning++;
    const card: Card = { ...blankCard(id, "user", title, at, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: "/demo/owner" }), appliedSeq: isRunning ? 4 : 5, latestAnswerExcerpt: "Completed the requested investigation.", ...(isRunning ? { status: "running" as const } : { settledAt: at }) };
    world.threads[id] = { card, lines: shortTurnLines(id, title, at, isRunning) };
    i++;
  }
  OWNER_PEERS.forEach((machine, p) => {
    for (let n = 0; n < OWNER_REMOTE_PER_PEER; n++) {
      const id = ownerRemoteId(p, n);
      const title = machine.name + " task " + (n + 1);
      const at = settledAt(i++);
      const isRunning = running && n < OWNER_REMOTE_RUNNING_PER_PEER;
      const card: Card = { ...blankCard(id, "user", title, at, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: "/home/ubuntu/work" }), machine: { ...machine }, appliedSeq: 5, latestAnswerExcerpt: "Reported back to the coordinator.", ...(isRunning ? { status: "running" as const } : { settledAt: at }) };
      world.threads[id] = { card, lines: shortTurnLines(id, title, at, isRunning) };
    }
  });
  return world;
}

