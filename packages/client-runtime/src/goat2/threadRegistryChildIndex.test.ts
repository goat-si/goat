import { describe, expect, it } from "@effect/vitest";
import type { ThreadCard } from "@goat2/contracts-rs";

import { encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";
import {
  clearGoat2ThreadCards,
  getGoat2CardMap,
  getGoat2ChildCards,
  inspectGoat2ChildCardIndex,
  onGoat2ChildCardsChange,
  recordGoat2EnvironmentId,
  recordGoat2ThreadCard,
  recordGoat2ThreadCards,
  removeGoat2ThreadCard,
  selectGoat2ChildCards,
} from "./threadRegistry.ts";

type Wire = Parameters<typeof recordGoat2ThreadCard>[0];
type Launcher = NonNullable<ThreadCard["launchedBy"]>;
type Machine = NonNullable<ThreadCard["machine"]>;
/** Fixture overrides: a field may be left out, unset or null, like on cards from older hosts. */
type CardOverrides = { readonly [K in keyof ThreadCard]?: ThreadCard[K] | null | undefined };

const card = (id: string, overrides: CardOverrides = {}): ThreadCard =>
  ({
    id, kind: "human", title: id, projectId: null, botId: null, parent: null, launchedBy: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/repo" },
    engineRef: null, status: "running", activeRunId: "run-" + id, needsYou: null, latestAnswerExcerpt: "", openAsks: 0,
    children: { total: 0, running: 0, needsYou: 0 }, followUpMode: "steer", archivedAt: null, fenced: null,
    updatedAt: "2026-12-12T00:00:00Z", epoch: "epoch", appliedSeq: 1, cardSeq: 1, machine: null,
    ...overrides,
  }) as ThreadCard;
const child = (id: string, parentId: string, overrides: CardOverrides = {}) =>
  card(id, { parent: { threadId: parentId, byItemId: "item-parent" } as unknown as ThreadCard["parent"], ...overrides });
const delegated = (threadId: string, environmentId: string | null): Launcher =>
  ({ kind: "launch", threadId, environmentId, environmentLabel: null, threadTitle: null, via: "delegate_task" }) as Launcher;
const machine = (nodeId: string): Machine => ({ nodeId, name: nodeId }) as Machine;
const ids = (cards: ReadonlyArray<ThreadCard>) =>
  cards.map((c) => (c.machine ? encodeRemoteMachineThreadId(c.machine.nodeId, c.id) : c.id));
const counter = (wire: Wire, key: string) => {
  const box = { calls: 0, off: () => {} };
  box.off = onGoat2ChildCardsChange(wire, key, () => void (box.calls += 1));
  return box;
};

describe("GOAT 2 incremental child-card index", () => {
  it("reads only the coordinator's own children when its 47 children tick together among 600 unrelated cards", () => {
    const wire = { hostNodeId: "uuid-mbp" } as Wire;
    const lidge = machine("uuid-lidge");
    const cc05 = machine("uuid-cc05");
    let counting = false;
    let unrelatedReads = 0;
    const watched = (c: ThreadCard): ThreadCard =>
      new Proxy(c, {
        get(target, prop, receiver) {
          if (counting) unrelatedReads += 1;
          return Reflect.get(target, prop, receiver);
        },
      });
    const unrelated: Array<ThreadCard> = [card("thr_coord", { status: "idle", activeRunId: undefined }), card("thr_lane", { machine: lidge })];
    for (let p = 0; p < 20; p++) {
      unrelated.push(card("thr_other_" + p, { status: "idle", activeRunId: undefined }));
      for (let c = 0; c < 25; c++) unrelated.push(child("thr_other_" + p + "_" + c, "thr_other_" + p));
    }
    for (let c = 0; c < 78; c++) {
      unrelated.push(card("thr_lane_task_" + c, { machine: cc05, launchedBy: delegated("thr_lane", "lidge-pen-id") }));
    }
    expect(unrelated.length).toBe(600);
    recordGoat2ThreadCards(wire, unrelated.map(watched));
    const childrenOf = (round: number) =>
      Array.from({ length: 47 }, (_, i) =>
        i < 44
          ? child("thr_kid_" + i, "thr_coord", { title: "kid " + i + " round " + round })
          : card("thr_kid_" + i, { machine: cc05, launchedBy: delegated("thr_coord", "uuid-mbp"), title: "kid " + i + " round " + round }),
      );
    recordGoat2ThreadCards(wire, childrenOf(0));
    const coord = counter(wire, "thr_coord");
    const other = counter(wire, "thr_other_0");
    const lane = counter(wire, encodeRemoteMachineThreadId("uuid-lidge", "thr_lane"));
    const first = getGoat2ChildCards(wire, "thr_coord");
    expect(first.length).toBe(47);
    expect(getGoat2ChildCards(wire, encodeRemoteMachineThreadId("uuid-lidge", "thr_lane")).length).toBe(78);
    const order = ids(first);

    counting = true;
    let last = first;
    for (let round = 1; round <= 10; round++) {
      recordGoat2ThreadCards(wire, childrenOf(round));
      const read = getGoat2ChildCards(wire, "thr_coord");
      expect(getGoat2ChildCards(wire, "thr_coord")).toBe(read);
      expect(read).not.toBe(last);
      expect(ids(read)).toEqual(order);
      expect(read[0]!.title).toBe("kid 0 round " + round);
      last = read;
      expect(coord.calls).toBe(round);
    }
    // An unrelated parent's child arriving and leaving leaves the coordinator's list as it was.
    recordGoat2ThreadCard(wire, child("thr_new_other", "thr_other_1"));
    removeGoat2ThreadCard(wire, "thr_new_other");
    expect(getGoat2ChildCards(wire, "thr_coord")).toBe(last);
    counting = false;

    expect(unrelatedReads).toBe(0);
    expect(coord.calls).toBe(10);
    expect(other.calls).toBe(0);
    expect(lane.calls).toBe(0);
    coord.off();
    other.off();
    lane.off();
  });

  it("tells both launchers when an update only moves a delegated child to another launcher machine", () => {
    const wire = { hostNodeId: "uuid-mbp" } as Wire;
    const lidge = machine("uuid-lidge");
    const cc05 = machine("uuid-cc05");
    const remoteKey = encodeRemoteMachineThreadId("uuid-lidge", "thr_p");
    recordGoat2ThreadCards(wire, [card("thr_p", { status: "idle", activeRunId: undefined }), card("thr_p", { machine: lidge })]);
    const task = card("thr_task", { machine: cc05, launchedBy: delegated("thr_p", "goat2-local") });
    recordGoat2ThreadCard(wire, task);
    const local = counter(wire, "thr_p");
    const remote = counter(wire, remoteKey);
    expect(ids(getGoat2ChildCards(wire, "thr_p"))).toEqual([encodeRemoteMachineThreadId("uuid-cc05", "thr_task")]);

    recordGoat2ThreadCard(wire, { ...task, launchedBy: delegated("thr_p", "uuid-lidge") });
    expect(getGoat2ChildCards(wire, "thr_p")).toEqual([]);
    expect(ids(getGoat2ChildCards(wire, remoteKey))).toEqual([encodeRemoteMachineThreadId("uuid-cc05", "thr_task")]);
    expect(local.calls).toBe(1);
    expect(remote.calls).toBe(1);
    local.off();
    remote.off();
  });

  it("lists another machine's same-id task under its launcher, like selectGoat2ChildCards", () => {
    const wire = { hostNodeId: "uuid-mbp" } as Wire;
    const cards = [
      card("thr_same", { status: "idle", activeRunId: undefined }),
      card("thr_same", { machine: machine("uuid-cc05"), launchedBy: delegated("thr_same", "goat2-local") }),
    ];
    recordGoat2ThreadCards(wire, cards);
    expect(ids(getGoat2ChildCards(wire, "thr_same"))).toEqual([encodeRemoteMachineThreadId("uuid-cc05", "thr_same")]);
    expect(getGoat2ChildCards(wire, "thr_same")).toEqual(selectGoat2ChildCards(getGoat2CardMap(wire), "thr_same", "uuid-mbp"));
    // The launcher's own card on the owner machine is never its own child.
    recordGoat2ThreadCard(wire, card("thr_self", { launchedBy: delegated("thr_self", "goat2-local") }));
    expect(getGoat2ChildCards(wire, "thr_self")).toEqual([]);
  });

  it("keeps card-map order when a child moves to a parent whose children arrived later", () => {
    const wire = {} as Wire;
    recordGoat2ThreadCard(wire, child("thr_b", "thr_q"));
    recordGoat2ThreadCard(wire, child("thr_a", "thr_p"));
    const p = counter(wire, "thr_p");
    const q = counter(wire, "thr_q");
    recordGoat2ThreadCard(wire, child("thr_b", "thr_p"));
    expect(ids(getGoat2ChildCards(wire, "thr_p"))).toEqual(["thr_b", "thr_a"]);
    expect(getGoat2ChildCards(wire, "thr_q")).toEqual([]);
    expect(ids(selectGoat2ChildCards(getGoat2CardMap(wire), "thr_p", undefined))).toEqual(["thr_b", "thr_a"]);
    expect([p.calls, q.calls]).toEqual([1, 1]);
    // Removed and recorded again, a card goes to the end, as in the card map.
    removeGoat2ThreadCard(wire, "thr_b");
    recordGoat2ThreadCard(wire, child("thr_b", "thr_p"));
    expect(ids(getGoat2ChildCards(wire, "thr_p"))).toEqual(["thr_a", "thr_b"]);
    expect(p.calls).toBe(3);
    p.off();
    q.off();
  });

  it("answers a remote parent the same under any encoding of its machine id", () => {
    const wire = {} as Wire;
    const canonical = encodeRemoteMachineThreadId("uuid-lidge", "thr_lane");
    const escaped = "goat2-remote:uuid%2Dlidge:thr_lane";
    expect(escaped).not.toBe(canonical);
    const escapedReader = counter(wire, escaped);
    recordGoat2ThreadCard(wire, child("thr_task", "thr_lane", { machine: machine("uuid-lidge") }));
    expect(escapedReader.calls).toBe(1);
    expect(getGoat2ChildCards(wire, escaped)).toBe(getGoat2ChildCards(wire, canonical));
    expect(ids(getGoat2ChildCards(wire, escaped))).toEqual([encodeRemoteMachineThreadId("uuid-lidge", "thr_task")]);
    escapedReader.off();
  });

  it("returns the newest card after a silent running-child excerpt update", () => {
    const wire = {} as Wire;
    recordGoat2ThreadCard(wire, child("thr_kid", "thr_p"));
    const p = counter(wire, "thr_p");
    const before = getGoat2ChildCards(wire, "thr_p");
    recordGoat2ThreadCard(wire, child("thr_kid", "thr_p", { latestAnswerExcerpt: "streaming" }));
    expect(p.calls).toBe(0);
    const after = getGoat2ChildCards(wire, "thr_p");
    expect(after).not.toBe(before);
    expect(after[0]!.latestAnswerExcerpt).toBe("streaming");
    p.off();
  });

  it("keeps lists consistent when a listener records a card while being told", () => {
    const wire = {} as Wire;
    let nested = false;
    const off = onGoat2ChildCardsChange(wire, "thr_p", () => {
      if (nested) return;
      nested = true;
      recordGoat2ThreadCard(wire, child("thr_q_kid", "thr_q"));
      expect(ids(getGoat2ChildCards(wire, "thr_p"))).toEqual(["thr_p_kid"]);
    });
    const q = counter(wire, "thr_q");
    recordGoat2ThreadCard(wire, child("thr_p_kid", "thr_p"));
    expect(ids(getGoat2ChildCards(wire, "thr_q"))).toEqual(["thr_q_kid"]);
    expect(q.calls).toBe(1);
    off();
    q.off();
  });

  it("drops every index entry when cards leave or are cleared", () => {
    const wire = { hostNodeId: "uuid-mbp" } as Wire;
    const lidge = machine("uuid-lidge");
    const cards = [
      card("thr_lane", { machine: lidge }),
      card("thr_task", { machine: machine("uuid-cc05"), launchedBy: delegated("thr_lane", "uuid-lidge") }),
      child("thr_kid", "thr_p"),
      card("thr_p", { status: "idle", activeRunId: undefined }),
    ];
    recordGoat2ThreadCards(wire, cards);
    expect(getGoat2ChildCards(wire, encodeRemoteMachineThreadId("uuid-lidge", "thr_lane")).length).toBe(1);
    expect(getGoat2ChildCards(wire, "thr_p").length).toBe(1);
    for (const c of cards) removeGoat2ThreadCard(wire, c.id, c.machine);
    expect(inspectGoat2ChildCardIndex(wire)).toEqual(EMPTY_INDEX);

    recordGoat2ThreadCards(wire, cards);
    const p = counter(wire, "thr_p");
    getGoat2ChildCards(wire, "thr_p");
    clearGoat2ThreadCards(wire);
    expect(p.calls).toBe(1);
    expect(inspectGoat2ChildCardIndex(wire)).toEqual(EMPTY_INDEX);
    p.off();
  });

  it("matches selectGoat2ChildCards and tells every changed list across seeded random card traffic", () => {
    for (const seed of [1, 7, 42, 2026]) runDifferential(seed, 400);
  });
});

const EMPTY_INDEX = {
  cards: 0,
  ordered: 0,
  placed: 0,
  parents: 0,
  members: 0,
  selections: 0,
  nodeCardCounts: [],
  delegatedByLauncher: 0,
  delegatedByEnv: 0,
};

function prng(seed: number): () => number {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function runDifferential(seed: number, steps: number): void {
  const rand = prng(seed);
  const pick = <T,>(values: ReadonlyArray<T>): T => values[Math.floor(rand() * values.length)]!;
  const hostNodeId = "uuid-h";
  // The last id is a local thread id that itself decodes as a remote one.
  const threadIds = ["t0", "t1", "t2", "t3", "t4", "t5", "goat2-remote:uuid-a:t1"];
  const nodes = [null, "uuid-a", "uuid-b", "uuid-c"] as const;
  const envs = [null, "", " uuid-a ", "uuid-b", "uuid-c", "goat2-local", "uuid-h", "env-h", "pen-x"];
  const wire = { hostNodeId } as Wire;
  let environmentId: string | undefined;
  const candidates = [
    ...threadIds,
    ...threadIds.flatMap((id) => nodes.flatMap((node) => (node ? [encodeRemoteMachineThreadId(node, id)] : []))),
    // This host under its own node id reads no local children.
    ...threadIds.map((id) => encodeRemoteMachineThreadId(hostNodeId, id)),
    "goat2-remote:uuid%2Da:t1",
    "t-absent",
    encodeRemoteMachineThreadId("uuid-z", "t0"),
  ];
  const calls = new Map<string, number>(candidates.map((key) => [key, 0]));
  const offs = candidates.map((key) =>
    onGoat2ChildCardsChange(wire, key, () => {
      calls.set(key, (calls.get(key) ?? 0) + 1);
      getGoat2ChildCards(wire, key);
    }),
  );
  const randomCard = (): ThreadCard => {
    const node = pick(nodes);
    const running = rand() < 0.5;
    const shape = rand();
    return card(pick(threadIds), {
      machine: node ? machine(node) : undefined,
      status: running ? "running" : "idle",
      activeRunId: running ? "run" : undefined,
      title: pick(["a", "b"]),
      latestAnswerExcerpt: pick(["x", "y"]),
      parent: shape < 0.3 ? ({ threadId: pick(threadIds), byItemId: "item-r" } as unknown as ThreadCard["parent"]) : null,
      launchedBy:
        shape >= 0.3 && shape < 0.9
          ? ({ ...delegated(pick(threadIds), pick(envs)), ...(rand() < 0.1 ? { via: "thread_launch" } : {}), ...(rand() < 0.1 ? { kind: "side_chat" } : {}) } as Launcher)
          : undefined,
    });
  };
  for (let step = 0; step < steps; step++) {
    const before = new Map(candidates.map((key) => [key, [...getGoat2ChildCards(wire, key)]]));
    for (const key of candidates) calls.set(key, 0);
    const op = rand();
    if (op < 0.6) {
      recordGoat2ThreadCards(wire, Array.from({ length: 1 + Math.floor(rand() * 4) }, randomCard));
    } else if (op < 0.88) {
      const held = [...getGoat2CardMap(wire).values()];
      if (held.length > 0) {
        const gone = pick(held);
        removeGoat2ThreadCard(wire, gone.id, gone.machine);
      }
    } else if (op < 0.98) {
      environmentId = pick([undefined, "env-h", "uuid-a", "pen-x"]);
      recordGoat2EnvironmentId(wire, environmentId);
    } else {
      clearGoat2ThreadCards(wire);
    }
    const map = getGoat2CardMap(wire);
    for (const key of candidates) {
      const actual = getGoat2ChildCards(wire, key);
      const expected = selectGoat2ChildCards(map, key, hostNodeId, environmentId);
      const where = "seed " + seed + " step " + step + " key " + key;
      expect(ids(actual), where).toEqual(ids(expected));
      expect(actual.every((c, i) => c === expected[i]), where).toBe(true);
      const previous = before.get(key)!;
      const changed = previous.length !== actual.length || previous.some((c, i) => c !== actual[i]);
      const membersChanged = ids(previous).join() !== ids(actual).join();
      if (membersChanged) expect(calls.get(key), where + " changed but was not told").toBeGreaterThan(0);
      // A listed child whose row changes (title, status or run) is told too.
      const rowChanged =
        !membersChanged &&
        previous.some(
          (c, i) => c.title !== actual[i]!.title || c.status !== actual[i]!.status || c.activeRunId !== actual[i]!.activeRunId,
        );
      if (rowChanged) expect(calls.get(key), where + " row changed but was not told").toBeGreaterThan(0);
      if ((calls.get(key) ?? 0) > 0) expect(changed, where + " told but unchanged").toBe(true);
    }
    const fresh = { hostNodeId } as Wire;
    recordGoat2EnvironmentId(fresh, environmentId);
    recordGoat2ThreadCards(fresh, [...map.values()]);
    for (const key of candidates) getGoat2ChildCards(fresh, key);
    const { selections: _a, ...rebuilt } = inspectGoat2ChildCardIndex(fresh);
    const { selections: _b, ...incremental } = inspectGoat2ChildCardIndex(wire);
    expect(incremental, "seed " + seed + " step " + step + " index").toEqual(rebuilt);
  }
  for (const off of offs) off();
}

