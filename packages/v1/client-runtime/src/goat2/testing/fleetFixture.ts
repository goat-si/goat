// A phone's view of a fleet (PERF fleet lane): one home host that forwards the cards of every linked machine
// (subscribe_cards includeRemote, as goat2-host-ws cards_answer does), the whole fleet snapshot on each reading
// change (ws/mod.rs "fleet"), host_status and the inbox, on a simulated clock. Test-only.
import type { CardCursor, FleetMachine, MachineRef, ThreadCard } from "@goat2/contracts-rs";
import type { ClientFrame } from "../frames.ts";
import { makeHostDouble } from "./hostDouble.ts";

export interface FleetFixtureOptions {
  /** Machines including the home host (node-00). */
  readonly machines: number;
  readonly threadsPerMachine: number;
  /** Running threads, spread one per machine starting at the home host. */
  readonly running: number;
  /** Seconds between two card changes of one running thread (a fold that changes the card). */
  readonly runningCardEverySec?: number;
  /** Seconds between two reading changes of a remote machine (pen_links STATUS_REFRESH_INTERVAL). */
  readonly remoteReadingEverySec?: number;
  /** Seconds between two reading changes of the home host. */
  readonly homeReadingEverySec?: number;
  readonly hostStatusEverySec?: number;
  readonly inboxEverySec?: number;
  readonly excerptChars?: number;
  /**
   * "sync" (default, the host today): a live cards_caught_up only when a machine syncs, joins or leaves
   * (ws/mod.rs RemoteSide::on_event; 2 for 39 changes on a live 23-machine host). "change": one 50 ms after each
   * change. "push": the host advertises push/1 and, once the phone sends set_push, holds card changes for the
   * window it asked for and sends one cards_changed (newest version per card), then one cards_caught_up whose cursor
   * lists only the machines that moved (delta), as goat2_perf_host_push does.
   */
  readonly caughtUp?: "sync" | "change" | "push";
}

export const FLEET_EPOCH = "ep-home";
export const nodeIdOf = (index: number) => "node-" + String(index).padStart(2, "0");
export const machineRefOf = (index: number): MachineRef => ({ nodeId: nodeIdOf(index), name: "Machine " + index });

export interface FixtureThread {
  readonly machine: number;
  readonly index: number;
  card: ThreadCard;
  readonly running: boolean;
}

export interface FixtureFrame {
  readonly at: number;
  readonly kind: "card" | "caught_up" | "fleet" | "host_status" | "inbox";
  readonly data: string;
}

const iso = (ms: number) => new Date(Date.UTC(2026, 11, 4) + ms).toISOString();

export function makeFleetFixture(options: FleetFixtureOptions) {
  const runningEvery = (options.runningCardEverySec ?? 1) * 1000;
  const remoteEvery = (options.remoteReadingEverySec ?? 15) * 1000;
  const homeEvery = (options.homeReadingEverySec ?? 5) * 1000;
  const hostStatusEvery = (options.hostStatusEverySec ?? 5) * 1000;
  const inboxEvery = (options.inboxEverySec ?? 30) * 1000;
  const excerptChars = options.excerptChars ?? 400;
  const seqByMachine = new Array<number>(options.machines).fill(0);
  const threads: Array<FixtureThread> = [];
  const nextSeq = (machine: number) => {
    seqByMachine[machine] = (seqByMachine[machine] ?? 0) + 1;
    return seqByMachine[machine] ?? 0;
  };

  const makeCard = (machine: number, index: number, running: boolean, at: number, tick: number): ThreadCard => {
    const seq = nextSeq(machine);
    const remote = machine === 0 ? {} : { machine: machineRefOf(machine) };
    return {
      ...remote,
      id: "thr-" + machine + "-" + index,
      kind: "human",
      title: "Machine " + machine + " task " + index + ": refactor the module and run the tests",
      projectId: null,
      botId: null,
      parent: null,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5" },
        runtimeMode: "full-access",
        cwd: "/home/dev/repo-" + (index % 3),
      },
      engineRef: null,
      status: running ? "running" : "idle",
      needsYou: null,
      ...(running ? { activeRunId: "run-" + machine + "-" + index, activeRunStartedAt: iso(0) } : {}),
      createdAt: iso(-3_600_000),
      latestAnswerExcerpt: ("step " + tick + " of machine " + machine + " thread " + index + " ").padEnd(excerptChars, "x"),
      children: { total: 0, running: 0, needsYou: 0 },
      followUpMode: "steer",
      archivedAt: null,
      lastActivityAt: iso(at),
      updatedAt: iso(at),
      epoch: machine === 0 ? FLEET_EPOCH : "ep-" + nodeIdOf(machine),
      appliedSeq: seq,
      cardSeq: seq,
    } as ThreadCard;
  };

  // Running threads go one per machine, home first, then a second round.
  for (let index = 0; index < options.threadsPerMachine; index++) {
    for (let machine = 0; machine < options.machines; machine++) {
      const running = index * options.machines + machine < options.running;
      threads.push({ machine, index, running, card: makeCard(machine, index, running, 0, 0) });
    }
  }

  const cursor = (): CardCursor => {
    const remotes = [];
    for (let machine = 1; machine < options.machines; machine++) {
      remotes.push({ nodeId: nodeIdOf(machine), epoch: "ep-" + nodeIdOf(machine), cardSeq: seqByMachine[machine] ?? 0 });
    }
    return { epoch: FLEET_EPOCH, cardSeq: seqByMachine[0] ?? 0, ...(remotes.length > 0 ? { remotes } : {}) } as CardCursor;
  };

  let readingTick = 0;
  const readings = new Array<number>(options.machines).fill(0);
  const runningOn = (machine: number) => threads.filter((thread) => thread.machine === machine && thread.running).length;
  const fleetMachine = (machine: number): FleetMachine => {
    const tick = readings[machine] ?? 0;
    const running = runningOn(machine);
    return {
      status: {
        machine: machineRefOf(machine),
        state: "online",
        path: machine === 0 ? null : "direct",
        lastSeenAt: iso(tick * 1000),
        version: "2.0.0-dev",
      },
      sample: {
        cpuPercent: 10 + ((tick * 7 + machine) % 80),
        memoryUsedBytes: 8_000_000_000 + tick * 1_000_000,
        memoryTotalBytes: 32_000_000_000,
        loadPerCore: 0.4,
        disk: { level: "normal", since: iso(0), availableBytes: 200_000_000_000, totalBytes: 500_000_000_000 },
        maxThreads: 4,
        heavySlots: 2,
        pressure: { level: "normal", since: iso(0), reasons: [], loadPerCore: 0.4, eventLoopDelayMs: 3 },
        admission: { running, waiting: 0, waitingThreadIds: [], maxRuns: 4 },
      },
      work: { running, attention: 0, agents: [] },
    } as unknown as FleetMachine;
  };
  const fleetSnapshot = () => ({ machines: Array.from({ length: options.machines }, (_, machine) => fleetMachine(machine)) });
  // goat2-host-ws project_fleet_summary / summary_eq_for_delta: lastSeenAt and readings never make a delta.
  const summaryOf = (machine: number) => {
    const full = fleetMachine(machine);
    const running = runningOn(machine);
    return {
      machine: full.status.machine,
      state: full.status.state,
      path: full.status.path ?? null,
      running,
      waiting: 0,
      threads: running,
      agents: 0,
      lastSeenAt: full.status.lastSeenAt ?? null,
      version: full.status.version ?? null,
    };
  };
  const summaryKey = (summary: ReturnType<typeof summaryOf>) => JSON.stringify({ ...summary, lastSeenAt: null });
  const sentSummaries = new Map<number, string>();
  const hostStatus = (tick: number) => ({
    type: "host_status",
    pressure: { level: "normal", since: iso(0), reasons: [], loadPerCore: 0.3 + (tick % 5) / 10, eventLoopDelayMs: 2 },
    disk: { level: "normal", since: iso(0), availableBytes: 200_000_000_000 - tick, totalBytes: 500_000_000_000 },
    admission: { running: runningOn(0), waiting: 0, waitingThreadIds: [], maxRuns: 4 },
    remotePanels: true,
    remoteMarkRead: true,
    remoteThreadCommands: true,
    remoteDeleteArchive: true,
  });
  const inbox = () => ({ type: "inbox", items: [] });

  // push/1 state: the cursor last sent (deltas are computed against it) and the cards held for the next window.
  let sentCursor: CardCursor | null = null;
  const held = new Map<string, ThreadCard>();
  let heldCaughtUp = false;
  const host = makeHostDouble({
    ...(options.caughtUp === "push"
      ? {
          hello: {
            type: "phone_hello",
            hello: { protocolVersion: 1, minProtocolVersion: 1, capabilities: ["push/1"], hostVersion: "test" },
            environmentId: "machine",
            label: "Machine",
            phoneId: "abcdefghijklmnopqrstuvwxyz",
          },
        }
      : {}),
    subscriptions: {
      subscribe_cards: () => {
        sentCursor = cursor();
        return [
          ...threads.map((thread) => ({ type: "card_changed", card: thread.card })),
          { type: "cards_caught_up", cursor: sentCursor },
        ] as never;
      },
      subscribe_projects: [{ type: "projects", projects: [] }],
      subscribe_inbox: [inbox() as never],
      subscribe_fleet: () => [{ type: "fleet", snapshot: fleetSnapshot() } as never],
      subscribe_fleet_summary: () => {
        const machines = Array.from({ length: options.machines }, (_, machine) => summaryOf(machine));
        machines.forEach((summary, machine) => sentSummaries.set(machine, summaryKey(summary)));
        return [{ type: "fleet_summary", seq: 1, machines, alertCount: 0 } as never];
      },
      subscribe_host_status: () => [hostStatus(0) as never],
    },
  });
  const subIdOf = (type: ClientFrame["type"]): string | undefined => {
    for (let i = host.sent.length - 1; i >= 0; i--) {
      const frame = host.sent[i] as { type: string; subId?: string };
      if (frame.type === type && frame.subId !== undefined) return frame.subId;
    }
    return undefined;
  };

  /**
   * Frames the host sends in (from, to], encoded, in time order. A card change is followed 50 ms later by a
   * coalesced cards_caught_up (ws/mod.rs LATER_CAUGHT_UP_EVERY). Only subscriptions the client opened get frames.
   */
  const framesBetween = (from: number, to: number): Array<FixtureFrame> => {
    const due = (offset: number, every: number) => {
      const times: Array<number> = [];
      for (let k = Math.max(Math.floor((from - offset) / every), 0); offset + k * every <= to; k++) {
        const at = offset + k * every;
        if (at > from && at > 0) times.push(at);
      }
      return times;
    };
    const cardsSub = subIdOf("subscribe_cards");
    const fleetSub = subIdOf("subscribe_fleet");
    const fleetSummarySub = subIdOf("subscribe_fleet_summary");
    const statusSub = subIdOf("subscribe_host_status");
    const inboxSub = subIdOf("subscribe_inbox");
    const pushWindow = (host.sent.find((frame) => frame.type === "set_push") as { coalesceMs?: number } | undefined)?.coalesceMs;
    const events: Array<{ at: number; order: number; run: () => Omit<FixtureFrame, "at"> | null }> = [];
    let order = 0;
    threads.forEach((thread, position) => {
      if (!thread.running || cardsSub === undefined) return;
      for (const at of due((position * 137) % runningEvery, runningEvery)) {
        events.push({
          at,
          order: order++,
          run: () => {
            thread.card = makeCard(thread.machine, thread.index, true, at, Math.round(at / 1000));
            if (pushWindow !== undefined) {
              held.set(thread.card.id, thread.card);
              return null;
            }
            return { kind: "card", data: JSON.stringify({ type: "card_changed", subId: cardsSub, card: thread.card }) };
          },
        });
      }
      for (const at of options.caughtUp === "change" ? due(((position * 137) % runningEvery) + 50, runningEvery) : []) {
        events.push({
          at,
          order: order++,
          run: () => ({ kind: "caught_up", data: JSON.stringify({ type: "cards_caught_up", subId: cardsSub, cursor: cursor() }) }),
        });
      }
    });
    // push/1: at the end of each window, the held cards as one cards_changed, then one delta cards_caught_up.
    for (const at of pushWindow !== undefined && cardsSub !== undefined ? due(0, pushWindow) : []) {
      events.push({
        at,
        order: Number.MAX_SAFE_INTEGER - 1,
        run: () => {
          if (held.size === 0) return null;
          const cards = [...held.values()];
          held.clear();
          heldCaughtUp = true;
          return { kind: "card", data: JSON.stringify({ type: "cards_changed", subId: cardsSub, cards }) };
        },
      });
      events.push({
        at,
        order: Number.MAX_SAFE_INTEGER,
        run: () => {
          if (!heldCaughtUp) return null;
          heldCaughtUp = false;
          const next = cursor();
          const before = new Map((sentCursor?.remotes ?? []).map((remote) => [remote.nodeId, remote.cardSeq]));
          const moved = (next.remotes ?? []).filter((remote) => before.get(remote.nodeId) !== remote.cardSeq);
          sentCursor = next;
          const delta = { epoch: next.epoch, cardSeq: next.cardSeq, ...(moved.length > 0 ? { remotes: moved } : {}) };
          return { kind: "caught_up", data: JSON.stringify({ type: "cards_caught_up", subId: cardsSub, delta: true, cursor: delta }) };
        },
      });
    }
    let summarySeq = 1;
    for (let machine = 0; machine < options.machines && (fleetSub !== undefined || fleetSummarySub !== undefined); machine++) {
      const every = machine === 0 ? homeEvery : remoteEvery;
      for (const at of due((machine * 613) % every, every)) {
        events.push({
          at,
          order: order++,
          run: () => {
            readingTick += 1;
            readings[machine] = readingTick;
            if (fleetSub !== undefined) {
              return { kind: "fleet", data: JSON.stringify({ type: "fleet", subId: fleetSub, snapshot: fleetSnapshot() }) };
            }
            const summary = summaryOf(machine);
            if (sentSummaries.get(machine) === summaryKey(summary)) return null;
            sentSummaries.set(machine, summaryKey(summary));
            summarySeq += 1;
            return {
              kind: "fleet",
              data: JSON.stringify({ type: "fleet_delta", subId: fleetSummarySub, seq: summarySeq, updated: [summary] }),
            };
          },
        });
      }
    }
    if (statusSub !== undefined) {
      for (const at of due(1_000, hostStatusEvery)) {
        events.push({ at, order: order++, run: () => ({ kind: "host_status", data: JSON.stringify({ ...hostStatus(at), subId: statusSub }) }) });
      }
    }
    if (inboxSub !== undefined) {
      for (const at of due(2_000, inboxEvery)) {
        events.push({ at, order: order++, run: () => ({ kind: "inbox", data: JSON.stringify({ ...inbox(), subId: inboxSub }) }) });
      }
    }
    events.sort((a, b) => a.at - b.at || a.order - b.order);
    const frames: Array<FixtureFrame> = [];
    for (const event of events) {
      const produced = event.run();
      if (produced !== null) frames.push({ at: event.at, ...produced });
    }
    return frames;
  };

  return {
    host,
    threads,
    cursor,
    framesBetween,
    threadCount: threads.length,
    runningCount: threads.filter((thread) => thread.running).length,
  };
}
