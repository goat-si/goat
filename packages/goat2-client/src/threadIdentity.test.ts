import type { TurnItem } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  REMOTE_MACHINE_ID_PREFIX,
  decodeRemoteMachineThreadId,
  encodeRemoteMachineThreadId,
  matchesThreadParent,
  resolveLauncherOwnerKey,
  resolveLauncherOwnerNode,
  resolveThreadOpenKey,
  scopeRemoteTurnItem,
  threadKey,
  threadKeyNodeId,
  threadKeyParts,
} from "./threadIdentity.ts";

describe("store keys (threadKey)", () => {
  it("keeps a local id and round-trips a remote one whose parts hold delimiters", () => {
    expect(threadKey("t1")).toBe("t1");
    expect(threadKey("t1", null)).toBe("t1");
    const key = threadKey('t:1"x', { nodeId: 'node:a"]' });
    expect(key.startsWith(":remote:")).toBe(true);
    expect(threadKeyParts(key)).toEqual({ nodeId: 'node:a"]', threadId: 't:1"x' });
    expect(threadKeyNodeId(key)).toBe('node:a"]');
    expect(threadKeyNodeId("t1")).toBeNull();
    expect(threadKeyNodeId(null)).toBeNull();
  });

  it("rejects keys that are not a remote pair", () => {
    expect(threadKeyParts("t1")).toBeNull();
    expect(threadKeyParts(":remote:not json")).toBeNull();
    expect(threadKeyParts(':remote:["only-one"]')).toBeNull();
    expect(threadKeyParts(':remote:["a",2]')).toBeNull();
  });
});

describe("runtime ids (encodeRemoteMachineThreadId)", () => {
  it("round-trips a node id with ':' and a thread id with ':'", () => {
    const id = encodeRemoteMachineThreadId("studio:1", "thread:a");
    expect(id).toBe(`${REMOTE_MACHINE_ID_PREFIX}studio%3A1:thread:a`);
    expect(decodeRemoteMachineThreadId(id)).toEqual({ nodeId: "studio:1", threadId: "thread:a" });
  });

  it("reads a local id or a malformed remote id as null", () => {
    expect(decodeRemoteMachineThreadId("thread")).toBeNull();
    expect(decodeRemoteMachineThreadId("goat2-remote:")).toBeNull();
    expect(decodeRemoteMachineThreadId("goat2-remote::thread")).toBeNull();
    expect(decodeRemoteMachineThreadId("goat2-remote:node:")).toBeNull();
    expect(decodeRemoteMachineThreadId("goat2-remote:%E0%A4%A:thread")).toBeNull();
  });

  it("scopes a remote thread's own turn items to its runtime id only", () => {
    const item = { id: "i1", threadId: "t1" } as unknown as TurnItem;
    const remoteId = encodeRemoteMachineThreadId("node", "t1");
    expect(scopeRemoteTurnItem(item, remoteId).threadId).toBe(remoteId);
    expect(scopeRemoteTurnItem(item, "t1")).toBe(item);
    const other = { id: "i2", threadId: "t2" } as unknown as TurnItem;
    expect(scopeRemoteTurnItem(other, remoteId)).toBe(other);
  });
});

describe("resolveThreadOpenKey", () => {
  const a = { nodeId: "a", name: "A" };
  const b = { nodeId: "b", name: "B" };
  it("prefers the source's own machine, else the one other machine holding the id, else fails closed", () => {
    const local = { id: "t", machine: null };
    const onA = { id: "t", machine: a };
    const onB = { id: "t", machine: b };
    expect(resolveThreadOpenKey({ t: local, [threadKey("t", a)]: onA }, "t", null)).toEqual({ key: "t", held: true, ambiguous: false });
    expect(resolveThreadOpenKey({ [threadKey("t", a)]: onA }, "t", null)).toEqual({ key: threadKey("t", a), held: true, ambiguous: false });
    expect(resolveThreadOpenKey({ [threadKey("t", a)]: onA, [threadKey("t", b)]: onB }, "t", null)).toEqual({ key: "t", held: false, ambiguous: true });
    expect(resolveThreadOpenKey({ t: local }, "t", "b")).toEqual({ key: threadKey("t", b), held: false, ambiguous: false });
    expect(resolveThreadOpenKey({}, threadKey("t", a), null)).toEqual({ key: threadKey("t", a), held: false, ambiguous: false });
  });
});

describe("resolveLauncherOwnerKey with this machine's node id", () => {
  const peer = { nodeId: "peer", name: "Peer" };
  const remoteChild = { id: "child", machine: peer };
  const localLauncher = { id: "launcher" };
  const remoteLauncher = { id: "launcher", machine: peer };

  it("never resolves a remote launcher to a same-id local card when the remote card is missing", () => {
    const cards = { launcher: localLauncher, [threadKey("child", peer)]: remoteChild };
    const ref = { threadId: "launcher", environmentId: "studio" };
    expect(resolveLauncherOwnerNode(remoteChild, ref, cards, "this-mac")).toBeUndefined();
    expect(resolveLauncherOwnerKey(remoteChild, ref, cards, "this-mac")).not.toBe("launcher");
    // Not knowing this machine's node id yet does not make an unknown machine this one either.
    expect(resolveLauncherOwnerNode(remoteChild, ref, cards, null)).toBeUndefined();
  });

  it("resolves a launcher on this machine's own mesh node to the local card", () => {
    const cards = { launcher: localLauncher, [threadKey("child", peer)]: remoteChild };
    const ref = { threadId: "launcher", environmentId: "this-mac" };
    expect(resolveLauncherOwnerNode(remoteChild, ref, cards, "this-mac")).toBeNull();
    expect(resolveLauncherOwnerKey(remoteChild, ref, cards, "this-mac")).toBe("launcher");
  });

  it("picks the one remote holder over a same-id local card for an unknown machine id", () => {
    const cards: Record<string, { id: string; machine?: typeof peer }> = { launcher: localLauncher, [threadKey("launcher", peer)]: remoteLauncher };
    const ref = { threadId: "launcher", environmentId: "pen-node-of-peer" };
    expect(resolveLauncherOwnerKey({}, ref, cards, "this-mac")).toBe(threadKey("launcher", peer));
    expect(resolveLauncherOwnerKey({}, { threadId: "launcher", environmentId: "peer" }, cards, "this-mac")).toBe(threadKey("launcher", peer));
  });
});

describe("matchesThreadParent with this machine's node id", () => {
  const peer = { nodeId: "peer", name: "Peer" };
  type Card = { id: string; archivedAt: null; machine?: typeof peer | null; parent: null; launchedBy?: { threadId: string; environmentId: string | null; kind: string; via?: string } };
  const localParent: Card = { id: "shared", archivedAt: null, machine: null, parent: null };
  // A task the thread "shared" on another machine ("studio", whose card this map does not hold) delegated to the peer.
  const delegated: Card = { id: "child", archivedAt: null, machine: peer, parent: null, launchedBy: { threadId: "shared", environmentId: "studio", kind: "launch", via: "delegate_task" } };
  const launched: Card = { id: "launched", archivedAt: null, machine: peer, parent: null, launchedBy: { threadId: "shared", environmentId: "studio", kind: "launch" } };
  const cards: Record<string, Card> = { shared: localParent, [threadKey("child", peer)]: delegated, [threadKey("launched", peer)]: launched };

  it("never lists another machine's delegated or launched child under the same-id local thread", () => {
    for (const matchMode of ["direct_or_delegated", "any"] as const) {
      expect(matchesThreadParent(delegated, "shared", cards, { parentCard: localParent, matchMode, localNodeId: "this-mac" })).toBe(false);
      expect(matchesThreadParent(delegated, "shared", cards, { parentCard: localParent, matchMode, localNodeId: null })).toBe(false);
    }
    expect(matchesThreadParent(launched, "shared", cards, { parentCard: localParent, matchMode: "launched_non_delegated", localNodeId: "this-mac" })).toBe(false);
  });

  it("still lists a child this machine delegated, named by its own node id", () => {
    const mine: Card = { ...delegated, launchedBy: { ...delegated.launchedBy!, environmentId: "this-mac" } };
    expect(matchesThreadParent(mine, "shared", { ...cards, [threadKey("child", peer)]: mine }, { parentCard: localParent, localNodeId: "this-mac" })).toBe(true);
  });
});
