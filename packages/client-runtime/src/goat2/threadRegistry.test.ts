import { describe, expect, it } from "@effect/vitest";
import type { ThreadCard } from "@goat2/contracts-rs";

import { encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";
import {
  getGoat2ChildCards,
  recordGoat2EnvironmentId,
  recordGoat2ThreadCard,
  removeGoat2ThreadCard,
  selectGoat2ChildCards,
  onGoat2ChildCardsChange,
  onGoat2ThreadCardChange,
} from "./threadRegistry.ts";

const card = (id: string, overrides: Partial<ThreadCard> = {}): ThreadCard =>
  ({
    id, kind: "human", title: id, projectId: null, botId: null, parent: null,
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "model" }, runtimeMode: "full-access", cwd: "/repo" },
    engineRef: null, status: "running", needsYou: null, latestAnswerExcerpt: "", children: { total: 0, running: 0, needsYou: 0 },
    followUpMode: "steer", archivedAt: null, updatedAt: "2026-11-01T00:00:00Z", epoch: "epoch", appliedSeq: 1, cardSeq: 1,
    ...overrides,
  }) as ThreadCard;
const delegated = (threadId: string, environmentId: string) =>
  ({ kind: "launch", threadId, environmentId, environmentLabel: null, threadTitle: null, via: "delegate_task" }) as NonNullable<ThreadCard["launchedBy"]>;

describe("GOAT 2 child cards", () => {
  it("notifies own and child readers when only the confirmed persistence pause changes", () => {
    const wire = {} as Parameters<typeof recordGoat2ThreadCard>[0];
    const idle = card("child", { status: "idle", parent: { threadId: "parent", byItemId: "item" } });
    recordGoat2ThreadCard(wire, idle);
    let own = 0;
    let children = 0;
    const offOwn = onGoat2ThreadCardChange(wire, "child", () => { own++; });
    const offChildren = onGoat2ChildCardsChange(wire, "parent", () => { children++; });
    const paused = { ...idle, persistencePausedRunId: "observed-run" };
    recordGoat2ThreadCard(wire, paused);
    recordGoat2ThreadCard(wire, { ...paused });
    recordGoat2ThreadCard(wire, idle);
    offOwn();
    offChildren();
    expect({ own, children }).toEqual({ own: 2, children: 2 });
  });

  it("lists remote tasks under their launcher when the launch names its machine by another node id", () => {
    const cc05 = { nodeId: "uuid-cc05", name: "cc-05" };
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const cards = new Map<string, ThreadCard>([
      ["thr_parent", card("thr_parent", { status: "idle" })],
      ["uuid-lidge\0thr_lane", card("thr_lane", { machine: lidge })],
      // The host names this phone's host by its Pen 2 id; the phone holds it as uuid-mbp.
      ["uuid-cc05\0thr_task", card("thr_task", { machine: cc05, launchedBy: delegated("thr_parent", "mbp-pen-base32-id") })],
      ["uuid-cc05\0thr_lane_task", card("thr_lane_task", { machine: cc05, launchedBy: delegated("thr_lane", "lidge-pen-base32-id") })],
      // A known remote machine keeps a launcher id it shares with a thread here.
      ["uuid-cc05\0thr_collide", card("thr_collide", { machine: cc05, launchedBy: delegated("thr_parent", "uuid-lidge") })],
    ]);
    expect(selectGoat2ChildCards(cards, "thr_parent", "uuid-mbp").map((c) => c.id)).toEqual(["thr_task"]);
    expect(selectGoat2ChildCards(cards, encodeRemoteMachineThreadId("uuid-lidge", "thr_lane"), "uuid-mbp").map((c) => c.id)).toEqual(["thr_lane_task"]);
    expect(selectGoat2ChildCards(cards, encodeRemoteMachineThreadId("uuid-lidge", "thr_parent"), "uuid-mbp").map((c) => c.id)).toEqual(["thr_collide"]);
  });

  it("places a task whose launcher machine is unknown nowhere when its launcher id is held on more than one machine", () => {
    const cc05 = { nodeId: "uuid-cc05", name: "cc-05" };
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const cards = new Map<string, ThreadCard>([
      ["thr_same", card("thr_same", { status: "idle" })],
      ["uuid-lidge\0thr_same", card("thr_same", { machine: lidge })],
      ["uuid-cc05\0thr_task", card("thr_task", { machine: cc05, launchedBy: delegated("thr_same", "some-pen-id") })],
    ]);
    expect(selectGoat2ChildCards(cards, "thr_same", "uuid-mbp")).toEqual([]);
    expect(selectGoat2ChildCards(cards, encodeRemoteMachineThreadId("uuid-lidge", "thr_same"), "uuid-mbp")).toEqual([]);
  });

  it("tells a launcher's child list readers when the launcher arrives or leaves", () => {
    const wire = {} as Parameters<typeof recordGoat2ThreadCard>[0];
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const laneKey = encodeRemoteMachineThreadId("uuid-lidge", "thr_lane");
    recordGoat2ThreadCard(wire, card("thr_task", { machine: { nodeId: "uuid-cc05", name: "cc-05" }, launchedBy: delegated("thr_lane", "lidge-pen-base32-id") }));
    let calls = 0;
    const off = onGoat2ChildCardsChange(wire, laneKey, () => void (calls += 1));
    expect(getGoat2ChildCards(wire, laneKey)).toEqual([]);
    recordGoat2ThreadCard(wire, card("thr_lane", { machine: lidge }));
    expect(calls).toBe(1);
    expect(getGoat2ChildCards(wire, laneKey).map((c) => c.id)).toEqual(["thr_task"]);
    removeGoat2ThreadCard(wire, "thr_lane", lidge);
    expect(calls).toBe(2);
    off();
  });

  it("tells a remote launcher's child list readers when its launcher id becomes ambiguous", () => {
    const wire = {} as Parameters<typeof recordGoat2ThreadCard>[0];
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const laneKey = encodeRemoteMachineThreadId("uuid-lidge", "thr_t");
    recordGoat2ThreadCard(wire, card("thr_t", { machine: lidge }));
    recordGoat2ThreadCard(wire, card("thr_c", { machine: { nodeId: "uuid-cc05", name: "cc-05" }, launchedBy: delegated("thr_t", "lidge-pen-base32-id") }));
    let calls = 0;
    const off = onGoat2ChildCardsChange(wire, laneKey, () => void (calls += 1));
    expect(getGoat2ChildCards(wire, laneKey).map((c) => c.id)).toEqual(["thr_c"]);
    recordGoat2ThreadCard(wire, card("thr_t", { status: "idle" }));
    expect(calls).toBe(1);
    expect(getGoat2ChildCards(wire, laneKey)).toEqual([]);
    off();
  });

  it("P1-14: notifies a remote launcher's child list readers when a local delegated card's launcher arrives or becomes ambiguous", () => {
    const wire = { hostNodeId: "uuid-mbp" } as Parameters<typeof recordGoat2ThreadCard>[0];
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const laneKey = encodeRemoteMachineThreadId("uuid-lidge", "thr_lidge_lane");
    // Local delegated child (!card.machine) referencing a remote launcher by its Pen 2 node id.
    recordGoat2ThreadCard(
      wire,
      card("thr_local_task", { launchedBy: delegated("thr_lidge_lane", "lidge-pen-base32-id") }),
    );
    let calls = 0;
    const off = onGoat2ChildCardsChange(wire, laneKey, () => void (calls += 1));
    expect(getGoat2ChildCards(wire, laneKey)).toEqual([]);
    recordGoat2ThreadCard(wire, card("thr_lidge_lane", { machine: lidge }));
    expect(calls).toBe(1);
    expect(getGoat2ChildCards(wire, laneKey).map((c) => c.id)).toEqual(["thr_local_task"]);
    // Colliding local thread with the same id makes ownership ambiguous.
    recordGoat2ThreadCard(wire, card("thr_lidge_lane", { status: "idle" }));
    expect(calls).toBe(2);
    expect(getGoat2ChildCards(wire, laneKey)).toEqual([]);
    off();
  });

  it("P2-10: resolves local launcher ownership via environmentId when environmentId !== hostNodeId with a colliding remote threadId", () => {
    const lidge = { nodeId: "uuid-lidge", name: "lidge" };
    const cc05 = { nodeId: "uuid-cc05", name: "cc-05" };
    const localParent = card("thr_same", { status: "idle" });
    const remoteColliding = card("thr_same", { machine: lidge });
    const child = card("thr_task", { machine: cc05, launchedBy: delegated("thr_same", "env-uuid-mbp") });
    const cards = new Map<string, ThreadCard>([
      ["thr_same", localParent],
      ["uuid-lidge\0thr_same", remoteColliding],
      ["uuid-cc05\0thr_task", child],
    ]);

    expect(selectGoat2ChildCards(cards, "thr_same", "uuid-mbp", "env-uuid-mbp").map((c) => c.id)).toEqual(["thr_task"]);
    expect(
      selectGoat2ChildCards(cards, encodeRemoteMachineThreadId("uuid-lidge", "thr_same"), "uuid-mbp", "env-uuid-mbp"),
    ).toEqual([]);

    const wire = { hostNodeId: "uuid-mbp" } as Parameters<typeof recordGoat2ThreadCard>[0];
    recordGoat2EnvironmentId(wire, "env-uuid-mbp");
    recordGoat2ThreadCard(wire, localParent);
    recordGoat2ThreadCard(wire, remoteColliding);
    let calls = 0;
    const off = onGoat2ChildCardsChange(wire, "thr_same", () => void (calls += 1));
    recordGoat2ThreadCard(wire, child);
    expect(calls).toBe(1);
    expect(getGoat2ChildCards(wire, "thr_same").map((c) => c.id)).toEqual(["thr_task"]);
    off();
  });
});
