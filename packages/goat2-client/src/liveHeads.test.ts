import { describe, expect, it } from "vitest";

import {
  applyLiveHeadsFrame,
  createLiveHeadsState,
  liveHeadsCounts,
  liveHeadsFreshness,
  liveHeadsNeedPull,
  selectLiveHeadRows,
  type LiveHead,
  type LiveHeadDigest,
  type LiveHeadsState,
} from "./liveHeads.ts";
import { utf8ByteLength } from "./utf8.ts";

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

interface GzipRuntime {
  readonly CompressionStream: new (format: "gzip") => unknown;
  readonly Blob: new (parts: string[]) => { stream(): { pipeThrough(t: unknown): unknown } };
  readonly Response: new (body: unknown) => { arrayBuffer(): Promise<ArrayBuffer> };
  readonly console: { info(message: string): void };
}

async function gzipBytes(text: string): Promise<number> {
  const rt = globalThis as unknown as GzipRuntime;
  const stream = new rt.Blob([text]).stream().pipeThrough(new rt.CompressionStream("gzip"));
  return (await new rt.Response(stream).arrayBuffer()).byteLength;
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

  it("selects rows deterministically and leaves out hydrated cards", () => {
    const s = createLiveHeadsState();
    applyLiveHeadsFrame(s, { type: "live_heads_digest", digest: digest("m2", 1, 1, [head("x", "running", 5), head("y", "needs_you", 1)]) }, 0);
    applyLiveHeadsFrame(s, { type: "live_heads_digest", digest: digest("m1", 1, 1, [head("a", "running", 5), head("b", "running", 9)]) }, 100_000);
    const rows = selectLiveHeadRows(s, { nowMs: 100_000, hydrated: new Map([["m1", new Set(["b"])]]) });
    expect(rows.map((r) => `${r.nodeId}/${r.head.threadId}`)).toEqual(["m2/y", "m1/a", "m2/x"]);
    expect(rows.map((r) => r.stale)).toEqual([true, false, true]);
  });
});

describe("60 busy machines x 1,000 live threads", () => {
  const MACHINES = 60;
  const THREADS = 1_000;
  const words = ["Fix", "fleet", "live", "heads", "digest", "리뷰", "migrate", "store", "Pen 2", "relay", "flake", "UI"];

  function fleet(): { state: LiveHeadsState; digests: LiveHeadDigest[] } {
    let seed = 7;
    const rnd = (): number => {
      seed = (seed * 1_103_515_245 + 12_345) % 2_147_483_648;
      return seed;
    };
    const perNode: LiveHead[][] = Array.from({ length: MACHINES }, () => []);
    for (let i = 0; i < THREADS; i += 1) {
      const status = i >= MACHINES && rnd() % 5 === 0 ? "needs_you" : "running";
      const title = Array.from({ length: 8 }, () => words[rnd() % words.length] ?? "").join(" ").slice(0, 48);
      perNode[i % MACHINES]?.push({
        threadId: `thr_${String(i).padStart(4, "0")}${String(rnd()).padStart(22, "0")}`,
        titleShort: title,
        status,
        providerInstanceId: ["codex", "claude", "cursor-agent", "opencode"][i % 4] ?? "codex",
        ...(i % 3 === 0 ? { parentThreadId: `thr_parent${String(rnd()).padStart(20, "0")}` } : {}),
        ...(i % 4 === 0 ? { launchedByNodeId: "node00abcdefghijklmnopq" } : {}),
        ...(status === "needs_you" ? { needsYouKind: "approval", requestHash: hash(i).slice(0, 16) } : {}),
        activityBucket30s: T0_BUCKET,
        ...(i % 7 === 0 ? { unreadAttention: true } : {}),
      });
    }
    const digests = perNode.map((heads, m) =>
      digest(`node${String(m).padStart(2, "0")}abcdefghijklmnopq`, 1_796_688_000_000, heads.length, heads, hash(m + 1)),
    );
    const state = createLiveHeadsState();
    for (const d of digests) expect(applyLiveHeadsFrame(state, { type: "live_heads_digest", digest: d }, 0)).toBe("applied");
    return { state, digests };
  }

  it("fits the size budget and shows every busy machine with zero card links", async () => {
    const { state, digests } = fleet();
    const json = JSON.stringify(digests);
    const raw = utf8ByteLength(json);
    const gz = await gzipBytes(json);
    (globalThis as unknown as GzipRuntime).console.info(`live heads fleet: ${MACHINES} machines, ${THREADS} heads, ${raw} B raw, ${gz} B gzip`);
    expect(raw).toBeGreaterThan(150_000);
    expect(raw).toBeLessThanOrEqual(260_000);
    expect(gz).toBeLessThanOrEqual(80_000);

    const rows = selectLiveHeadRows(state, { nowMs: 1_000 });
    expect(rows).toHaveLength(THREADS);
    expect(new Set(rows.filter((r) => r.head.status === "running").map((r) => r.nodeId)).size).toBe(MACHINES);
    const firstRunning = rows.findIndex((r) => r.head.status === "running");
    expect(rows.slice(0, firstRunning).every((r) => r.head.status === "needs_you")).toBe(true);
    expect(rows.slice(firstRunning).every((r) => r.head.status === "running")).toBe(true);

    // Eight open card links hydrate their machines' cards: those rows come from the cards, not twice.
    const hydrated = new Map(digests.slice(0, 8).map((d) => [d.nodeId, new Set(d.heads.map((h) => h.threadId))]));
    const linkedHeads = digests.slice(0, 8).reduce((n, d) => n + d.heads.length, 0);
    expect(selectLiveHeadRows(state, { nowMs: 1_000, hydrated })).toHaveLength(THREADS - linkedHeads);
    expect(liveHeadsCounts(state).busyMachines).toBe(MACHINES);
  });

  it("1,000 repeated pokes and replays cause no pull and no change", () => {
    const { state, digests } = fleet();
    const before = selectLiveHeadRows(state, { nowMs: 0 });
    let pulls = 0;
    let applied = 0;
    for (let k = 0; k < 1_000; k += 1) {
      const d = digests[k % MACHINES];
      if (d === undefined) continue;
      if (liveHeadsNeedPull(state, { nodeId: d.nodeId, storeEpoch: d.storeEpoch, digestSeq: d.digestSeq, contentHash: d.contentHash }, k)) pulls += 1;
      if (applyLiveHeadsFrame(state, { type: "live_heads_digest", digest: d }, k) === "applied") applied += 1;
    }
    expect({ pulls, applied }).toEqual({ pulls: 0, applied: 0 });
    expect(selectLiveHeadRows(state, { nowMs: 0 })).toEqual(before);
  });
});

