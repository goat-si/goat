import { describe, expect, it } from "vitest";
import {
  matchesThreadParent,
  resolveLauncherOwnerKey,
  resolveLauncherOwnerNode,
  threadKey,
} from "./threadIdentity.ts";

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
