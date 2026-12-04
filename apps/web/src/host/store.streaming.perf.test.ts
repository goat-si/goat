import { describe, expect, it } from "vitest";
import {
  apply,
  botRows,
  deriveThread,
  emptyState,
  emptyThread,
  workerThreads,
  type HostState,
} from "./store.ts";
import { deriveThreadCached } from "./HostProvider.tsx";
import { blankCard, item, line } from "./fakeHost.ts";
import type { BotProfile, ThreadCard } from "./wire.ts";

const AT = "2026-12-01T12:00:00.000Z";

function makeCard(id: string, seq: number, patch: Partial<ThreadCard> = {}): ThreadCard {
  return {
    ...blankCard(id, "thread", `Thread ${id}`, AT, { botId: null, parent: null, model: "gpt-6.1-sol", cwd: "/w" }),
    cardSeq: seq,
    ...patch,
  };
}

function makeBot(botId: string, sessionThreadId: string): BotProfile {
  return {
    botId,
    sessionThreadId,
    name: `Bot ${botId}`,
    purpose: "Test bot",
    role: botId === "main" ? "main" : "member",
    face: { shape: "circle", color: "#555", goat: botId === "main" },
    defaultModelSelection: { instanceId: "codex-default", model: "gpt-6.1-sol" },
  };
}

// Serial timing gate (runs in the Vitest `perf` project so parallel unit files cannot skew timings).
describe("micro-benchmark: 30 machines / 1,200 threads + streaming + card bursts + selectors + 1,500-line deriveThread", () => {
  it("completes 1,200 threads, 500 text_append deltas, 200 card_changed events, selector reads, and 1,500-line deriveThread within budget", () => {
    const CARDS_COUNT = 1200;
    const MACHINES = 30;
    const STREAM_DELTAS = 500;
    const CARD_UPDATES = 200;

    const cards: Record<string, ThreadCard> = {};
    const bots: Record<string, BotProfile> = {};
    for (let b = 0; b < 6; b++) {
      const botId = b === 0 ? "main" : `bot-${b}`;
      const tid = `t-bot-${b}`;
      bots[botId] = makeBot(botId, tid);
      cards[tid] = makeCard(tid, b + 1, { kind: "bot", botId, status: "running" });
    }
    for (let i = 0; i < CARDS_COUNT; i++) {
      cards[`t-${i}`] = makeCard(`t-${i}`, 10 + i, {
        status: i % 4 === 0 ? "running" : "idle",
        machine: { nodeId: `machine-${i % MACHINES}`, name: `Machine ${i % MACHINES}` },
        ...(i < 60
          ? {
              launchedBy: {
                kind: "launch",
                threadId: `t-bot-${i % 6}`,
                environmentId: "env-local",
                environmentLabel: null,
                threadTitle: null,
                via: "delegate_task",
              },
            }
          : {}),
      });
    }

    const longThread = emptyThread("t-0", "sub-0");
    let seq = 1;
    for (let turn = 0; turn < 250; turn++) {
      const inputId = `in-${turn}`;
      const runId = `run-${turn}`;
      longThread.lines.push(
        line(seq++, AT, { type: "input.accepted", inputId, from: { kind: "user" }, mode: "followup", text: `Prompt ${turn}`, clientRequestId: `cr-${turn}` }),
        line(seq++, AT, { type: "run.started", runId, inputIds: [inputId], generation: turn + 1, engineRef: null }),
        line(seq++, AT, { type: "item.completed", runId, engineLocator: null, item: item("t-0", runId, `cmd-a-${turn}`, AT, { type: "command_execution", input: "echo a", status: "completed" }) }),
        line(seq++, AT, { type: "item.completed", runId, engineLocator: null, item: item("t-0", runId, `cmd-b-${turn}`, AT, { type: "command_execution", input: "echo b", status: "completed" }) }),
        line(seq++, AT, { type: "item.completed", runId, engineLocator: null, item: item("t-0", runId, `msg-${turn}`, AT, { type: "assistant_message", messageId: `m-${turn}`, text: `Reply ${turn}`, streaming: false }) }),
        line(seq++, AT, { type: "run.finished", runId, outcome: "completed" }),
      );
    }

    let state: HostState = {
      ...emptyState(),
      cardsSubId: "c1",
      cardsCaughtUp: true,
      cards,
      bots,
      threads: { "t-0": longThread },
    };

    const t0 = performance.now();

    const derived = deriveThread(state.threads["t-0"]);
    const tDerive = performance.now() - t0;
    expect(derived.entries.length).toBe(750);

    const tStreamStart = performance.now();
    let offset = 0;
    for (let i = 0; i < STREAM_DELTAS; i++) {
      const chunk = "tok ";
      state = apply(state, {
        type: "text_append",
        subId: "sub-0",
        threadId: "t-0",
        itemId: "live-msg",
        offset,
        text: chunk,
        streamKind: "assistant_text",
      }).state;
      offset += chunk.length;
      const rows = botRows(state);
      const workers = workerThreads(state, "t-bot-0");
      const view = deriveThreadCached(state.threads["t-0"]);
      expect(rows.length).toBe(6);
      expect(workers.length).toBe(10);
      expect(view.entries.length).toBe(751);
    }
    const tStream = performance.now() - tStreamStart;

    const tCardsStart = performance.now();
    for (let i = 0; i < CARD_UPDATES; i++) {
      const id = `t-${i % CARDS_COUNT}`;
      state = apply(state, {
        type: "card_changed",
        subId: "c1",
        card: makeCard(id, 5000 + i, {
          status: "running",
          title: `Updated ${i}`,
          machine: { nodeId: `machine-${i % MACHINES}`, name: `Machine ${i % MACHINES}` },
        }),
      }).state;
      void botRows(state);
      void workerThreads(state, "t-bot-0");
    }
    const tCards = performance.now() - tCardsStart;

    const totalMs = performance.now() - t0;
    console.info(
      `[streamingPerf] 1,200 cards (30 machines): deriveThread(1,500 lines)=${tDerive.toFixed(2)}ms, ` +
      `500 text_append+selectors=${tStream.toFixed(2)}ms, 200 card_changed+selectors=${tCards.toFixed(2)}ms, total=${totalMs.toFixed(2)}ms`,
    );

    expect(state.threads["t-0"]?.streaming["live-msg"]?.length).toBe(STREAM_DELTAS * 4);
    expect(totalMs).toBeLessThan(1500);
  });
});
