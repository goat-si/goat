// Child cards for a thread on another machine: the timeline gets the machine-scoped key (threadKey), the child card
// names its parent by raw id, and a remote child's driver must come from that machine, never from this one's catalog.
import { describe, expect, it } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";
import { blankCard } from "../../../../host/fakeHost.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import type { ThreadCard } from "../../../../host/wire.ts";
import type { ServerProviderEntry } from "../../../../providers/wire.ts";
import { EMPTY_CHILD_CARDS, selectChildCardsForThread } from "./childSubagentRows.ts";

const CC03: MachineRef = { nodeId: "node-cc03", name: "cc-03" };
const MINI: MachineRef = { nodeId: "node-mini", name: "mini" };
const AT = "2026-12-05T10:00:00.000Z";

function card(id: string, patch: Partial<ThreadCard> = {}): ThreadCard {
  return { ...blankCard(id, "user", `Title ${id}`, AT, { botId: null, parent: null, model: "gpt-6.1-terra", cwd: "/repo" }), ...patch };
}

function keyed(...cards: ThreadCard[]): Record<string, ThreadCard> {
  return Object.fromEntries(cards.map((c) => [threadKey(c.id, c.machine), c]));
}

const entry = (instanceId: string, driver: string) => ({ instanceId, driver }) as ServerProviderEntry;

describe("selectChildCardsForThread on another machine", () => {
  it("selects a remote thread's own children by its machine-scoped key, with the card title and the codex driver", () => {
    const parent = card("thr_parent", { machine: CC03 });
    const child = card("thr_child", {
      machine: CC03,
      title: "Review the remote diff",
      parent: { threadId: "thr_parent", byItemId: "mcp:run-1:task.create" },
    });

    expect(selectChildCardsForThread(keyed(parent, child), threadKey("thr_parent", CC03), null)).toEqual({
      thr_child: { title: "Review the remote diff", providerInstanceId: "codex", model: "gpt-6.1-terra", driver: "codex" },
    });
  });

  it("keeps a local thread and a remote thread with the same raw id apart", () => {
    const localParent = card("thr_same");
    const localChild = card("thr_local_child", { parent: { threadId: "thr_same", byItemId: "i1" } });
    const remoteParent = card("thr_same", { machine: CC03 });
    const remoteChild = card("thr_remote_child", { machine: CC03, parent: { threadId: "thr_same", byItemId: "i2" } });
    const otherMachineChild = card("thr_mini_child", { machine: MINI, parent: { threadId: "thr_same", byItemId: "i3" } });
    const cards = keyed(localParent, localChild, remoteParent, remoteChild, otherMachineChild);

    expect(Object.keys(selectChildCardsForThread(cards, "thr_same", null))).toEqual(["thr_local_child"]);
    expect(Object.keys(selectChildCardsForThread(cards, threadKey("thr_same", CC03), null))).toEqual(["thr_remote_child"]);
    expect(Object.keys(selectChildCardsForThread(cards, threadKey("thr_same", MINI), null))).toEqual(["thr_mini_child"]);
  });

  it("finds a remote thread's children when a surface passes the raw id of a held remote card", () => {
    const parent = card("thr_parent", { machine: CC03 });
    const child = card("thr_child", { machine: CC03, parent: { threadId: "thr_parent", byItemId: "i1" } });

    expect(Object.keys(selectChildCardsForThread(keyed(parent, child), "thr_parent", null))).toEqual(["thr_child"]);
  });

  it("includes a task delegated from the remote thread to another machine, and leaves plain launches out", () => {
    const parent = card("thr_parent", { machine: CC03 });
    const delegated = card("thr_delegated", {
      machine: MINI,
      title: "Delegated review",
      launchedBy: { kind: "launch", threadId: "thr_parent", environmentId: CC03.nodeId, environmentLabel: "cc-03", threadTitle: null, via: "delegate_task" },
    });
    const launched = card("thr_launched", {
      machine: MINI,
      launchedBy: { kind: "launch", threadId: "thr_parent", environmentId: CC03.nodeId, environmentLabel: "cc-03", threadTitle: null, via: "thread_launch" },
    });
    const sameIdElsewhere = card("thr_wrong_origin", {
      launchedBy: { kind: "launch", threadId: "thr_parent", environmentId: MINI.nodeId, environmentLabel: "mini", threadTitle: null, via: "delegate_task" },
    });

    const selected = selectChildCardsForThread(keyed(parent, delegated, launched, sameIdElsewhere), threadKey("thr_parent", CC03), null);
    expect(Object.keys(selected)).toEqual(["thr_delegated"]);
    expect(selected["thr_delegated"]?.title).toBe("Delegated review");
  });

  it("resolves a remote child's driver from its session, its machine's catalog or its instance id, never this machine's catalog", () => {
    const parent = card("thr_parent", { machine: CC03 });
    const engine = (providerInstanceId: string) => ({ ...parent.engine, providerInstanceId, modelSelection: { instanceId: providerInstanceId, model: "m" } });
    const child = (id: string, patch: Partial<ThreadCard>) =>
      card(id, { machine: CC03, parent: { threadId: "thr_parent", byItemId: `i-${id}` }, ...patch });
    const cards = keyed(
      parent,
      child("by_session", { engine: engine("work-agent"), engineRef: { driver: "claudeAgent", id: "s1" } }),
      child("by_registry_session", { engine: engine("kimi-work"), engineRef: { driver: { acpRegistry: { agentId: "kimi" } }, id: "s2" } }),
      child("by_machine_catalog", { engine: engine("team-agent") }),
      child("by_instance_name", { engine: engine("codex_work") }),
      child("unknown_custom", { engine: engine("mystery") }),
    );
    // This machine's catalog names the same instance ids with other drivers: a remote child must not read it.
    const local = [entry("work-agent", "grok"), entry("team-agent", "grok"), entry("codex_work", "grok"), entry("mystery", "grok")];
    const machine = [entry("team-agent", "opencode")];

    const drivers = Object.fromEntries(
      Object.entries(selectChildCardsForThread(cards, threadKey("thr_parent", CC03), local, machine)).map(([id, meta]) => [id, meta.driver]),
    );
    expect(drivers).toEqual({
      by_session: "claudeAgent",
      by_registry_session: "acpRegistry",
      by_machine_catalog: "opencode",
      by_instance_name: "codex",
      unknown_custom: "mystery",
    });
  });

  it("keeps reading this machine's catalog for local children, and ignores a machine catalog on a local thread", () => {
    const parent = card("thr_parent");
    const child = card("thr_child", {
      parent: { threadId: "thr_parent", byItemId: "i1" },
      engine: { ...parent.engine, providerInstanceId: "team-agent", modelSelection: { instanceId: "team-agent", model: "m" } },
    });
    const selected = selectChildCardsForThread(keyed(parent, child), "thr_parent", [entry("team-agent", "opencode")], [entry("team-agent", "grok")]);
    expect(selected["thr_child"]?.driver).toBe("opencode");
    expect(selectChildCardsForThread(keyed(parent), "thr_parent", null)).toBe(EMPTY_CHILD_CARDS);
  });
});
