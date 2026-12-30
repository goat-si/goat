import { blankCard, item, line, type FakeWorld } from "../host/fakeHost.ts";

/** The profiled load of PRD Part 11 (owner's Mac, 2026-12-05): 140 thread cards, 11 of them running. */
export const PERF_TOTAL_CARDS = 140;
export const PERF_RUNNING_CARDS = 11;
/** Two launcher threads, each with launched threads folded under its sidebar row (v1 SidebarLaunchGroup). */
export const PERF_LAUNCHERS = ["perf-launcher-1", "perf-launcher-2"] as const;
export const PERF_LAUNCHED_PER_LAUNCHER = 6;

export const perfLaunchedId = (launcher: number, child: number) => "perf-launched-" + (launcher + 1) + "-" + (child + 1);

type Card = FakeWorld["threads"][string]["card"];

/**
 * Adds user threads and two launch families to the world until it holds PERF_TOTAL_CARDS cards with PERF_RUNNING_CARDS
 * running. Launched threads are top-level cards with launchedBy set, so the sidebar folds them under their launcher
 * (cardShell.ts); the first of each family runs. Deterministic apart from the clock.
 */
export function withPerfThreads(world: FakeWorld, now = Date.now()): FakeWorld {
  let running = Object.values(world.threads).filter((t) => t.card.status === "running").length;
  const add = (id: string, title: string, i: number, patch: Partial<Card>, run: boolean) => {
    const at = new Date(now - (i + 1) * 60_000).toISOString();
    const base = blankCard(id, "user", title, at, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: "/demo/perf", projectId: null });
    const isRunning = run && running < PERF_RUNNING_CARDS;
    if (isRunning) running++;
    const card: Card = { ...base, appliedSeq: 5, latestAnswerExcerpt: "Completed the requested investigation.", ...(isRunning ? { status: "running" as const } : { settledAt: at }), ...patch };
    const runId = "run-" + id;
    const inputId = "input-" + id;
    const lines = [
      line(1, at, { type: "thread.created", kind: card.kind, title: card.title, projectId: null, botId: null, parent: null, engine: card.engine, followUpMode: card.followUpMode }),
      line(2, at, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: title, clientRequestId: inputId }),
      line(3, at, { type: "run.started", runId, inputIds: [inputId], generation: 1, engineRef: null }),
      line(4, at, { type: "item.completed", runId, engineLocator: null, item: item(id, runId, "answer-" + id, at, { type: "assistant_message", messageId: "answer-" + id, text: "Completed the requested investigation.", streaming: false }) }),
      ...(isRunning ? [] : [line(5, at, { type: "run.finished", runId, outcome: "completed" })]),
    ];
    world.threads[id] = { card, lines };
  };
  let i = 0;
  PERF_LAUNCHERS.forEach((launcherId, l) => {
    add(launcherId, "Launcher " + (l + 1), i++, {}, false);
    for (let c = 0; c < PERF_LAUNCHED_PER_LAUNCHER; c++) {
      add(perfLaunchedId(l, c), "Launched " + (l + 1) + "." + (c + 1), i++, {
        launchedBy: { kind: "launch", threadId: launcherId, environmentId: null, environmentLabel: null, threadTitle: "Launcher " + (l + 1), via: "thread_launch" },
      }, c === 0);
    }
  });
  while (Object.keys(world.threads).length < PERF_TOTAL_CARDS) add("perf-thread-" + (i + 1), "Perf task " + (i + 1), i++, {}, true);
  return world;
}
