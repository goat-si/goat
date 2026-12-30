import { describe, expect, it } from "vitest";

import {
  applyLiveHeadsFrame,
  createLiveHeadsState,
  liveHeadsCounts,
  liveHeadsFreshness,
  liveHeadsNeedPull,
  type LiveHead,
  type LiveHeadDigest,
} from "./liveHeads.ts";

const T0_BUCKET = 59_889_600;

function hash(n: number): string {
  return n.toString(16).padStart(64, "0");
}

function head(threadId: string, status: LiveHead["status"], bucket = T0_BUCKET): LiveHead {
  return { threadId, titleShort: threadId, status, providerInstanceId: "codex", activityBucket30s: bucket };
}

function digest(nodeId: string, storeEpoch: number, digestSeq: number, heads: LiveHead[], h = hash(digestSeq)): LiveHeadDigest {
  return { nodeId, storeEpoch, digestSeq, heads, overflow: 0, contentHash: h };
}

describe("live heads reducer", () => {
  it("applies digests and deltas strictly in (storeEpoch, digestSeq) order", () => {
    const s = createLiveHeadsState();
    expect(applyLiveHeadsFrame(s, { type: "live_heads_delta", delta: { nodeId: "m1", storeEpoch: 1, digestSeq: 1, overflow: 0, contentHash: hash(1) } }, 0)).toBe("gap");
    expect(applyLiveHeadsFrame(s, { type: "live_heads_digest", digest: digest("m1", 1, 3, [head("a", "running")]) }, 0)).toBe("applied");
    const d4 = { nodeId: "m1", storeEpoch: 1, digestSeq: 4, addedOrUpdated: [head("b", "needs_you")], overflow: 0, contentHash: hash(4) };
    const d5 = { nodeId: "m1", storeEpoch: 1, digestSeq: 5, removedIds: ["a"], overflow: 2, contentHash: hash(5) };
    expect(applyLiveHeadsFrame(s, { type: "live_heads_delta", delta: d5 }, 1)).toBe("gap");
    expect(applyLiveHeadsFrame(s, { type: "live_heads_delta", delta: d4 }, 1)).toBe("applied");
    expect(applyLiveHeadsFrame(s, { type: "live_heads_delta", delta: d4 }, 1)).toBe("stale");
    expect(applyLiveHeadsFrame(s, { type: "live_heads_delta", delta: d5 }, 2)).toBe("applied");
    expect([...(s.byNode.get("m1")?.heads.keys() ?? [])]).toEqual(["b"]);
    expect(liveHeadsCounts(s)).toEqual({ needsYou: 1, running: 0, hidden: 2, busyMachines: 1 });
    // An older digest is refused; a new store epoch replaces, whatever its seq.
    expect(applyLiveHeadsFrame(s, { type: "live_heads_digest", digest: digest("m1", 1, 4, []) }, 3)).toBe("stale");
    expect(applyLiveHeadsFrame(s, { type: "live_heads_digest", digest: digest("m1", 2, 0, []) }, 3)).toBe("applied");
    expect(applyLiveHeadsFrame(s, { type: "live_heads_delta", delta: { ...d5, digestSeq: 6 } }, 3)).toBe("stale");
    expect(applyLiveHeadsFrame(s, { type: "live_heads_removed", nodeId: "m1" }, 3)).toBe("removed");
    expect(s.byNode.size).toBe(0);
  });

  it("pulls only on an unknown machine or a new hash and tracks freshness", () => {
    const s = createLiveHeadsState();
    const poke = { nodeId: "m1", storeEpoch: 1, digestSeq: 2, contentHash: hash(2) };
    expect(liveHeadsNeedPull(s, poke, 0)).toBe(true);
    expect(liveHeadsFreshness(s, "m1", 0)).toBe("unknown");
    applyLiveHeadsFrame(s, { type: "live_heads_digest", digest: digest("m1", 1, 2, [head("a", "running")]) }, 0);
    expect(liveHeadsNeedPull(s, poke, 80_000)).toBe(false);
    expect(liveHeadsFreshness(s, "m1", 160_000)).toBe("fresh");
    expect(liveHeadsFreshness(s, "m1", 170_001)).toBe("stale");
    expect(liveHeadsNeedPull(s, { ...poke, digestSeq: 1, contentHash: hash(9) }, 0)).toBe(false);
    expect(liveHeadsNeedPull(s, { ...poke, digestSeq: 3, contentHash: hash(3) }, 0)).toBe(true);
  });

  it("a newer poke with the held hash moves the version up so the next delta follows on", () => {
    const s = createLiveHeadsState();
    applyLiveHeadsFrame(s, { type: "live_heads_digest", digest: digest("m1", 1, 1, [head("a", "running")], hash(7)) }, 0);
    // Restart with the same heads: new epoch, same hash.
    expect(liveHeadsNeedPull(s, { nodeId: "m1", storeEpoch: 2, digestSeq: 1, contentHash: hash(7) }, 10)).toBe(false);
    const next = { nodeId: "m1", storeEpoch: 2, digestSeq: 2, addedOrUpdated: [head("b", "running")], overflow: 0, contentHash: hash(8) };
    expect(applyLiveHeadsFrame(s, { type: "live_heads_delta", delta: next }, 20)).toBe("applied");
    // A -> B -> A missed: seq jumps, hash is the held one.
    expect(liveHeadsNeedPull(s, { nodeId: "m1", storeEpoch: 2, digestSeq: 4, contentHash: hash(8) }, 30)).toBe(false);
    const after = { nodeId: "m1", storeEpoch: 2, digestSeq: 5, removedIds: ["a"], overflow: 0, contentHash: hash(9) };
    expect(applyLiveHeadsFrame(s, { type: "live_heads_delta", delta: after }, 40)).toBe("applied");
    expect([...(s.byNode.get("m1")?.heads.keys() ?? [])]).toEqual(["b"]);
  });
});
