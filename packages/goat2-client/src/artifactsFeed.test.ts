// Artifacts feed core (Part 3 slice 5A): host-status gating, paged reads merged with live updates, resync and the
// remote scope, through structural ports only.
import { describe, expect, it } from "vitest";
import type { ArtifactRecord, ClientFrame, HostFrame } from "@goat2/contracts-rs";
import type { CommandResult } from "./wire.ts";
import type { HostStatusFrame } from "./remoteCaps.ts";
import {
  ArtifactsFeedController,
  EMPTY_ARTIFACTS_FEED,
  type ArtifactListRequest,
  type ArtifactsFeed,
  type HostStatusFeedEvent,
} from "./artifactsFeed.ts";
import type { ArtifactGetRequest } from "./artifactRecordHolds.ts";

const REMOTE = { nodeId: "studio-node", name: "Mac Studio" };

const NO_TIMERS = { setTimeout: () => null, clearTimeout: () => {} };

function record(id: string, createdAtMs: number, updatedAtMs = createdAtMs, latestVersion = 1): ArtifactRecord {
  return {
    artifactId: id, title: id, kind: "html", status: "active", latestVersion, latestVersionId: "v-" + id + "-" + latestVersion,
    capabilities: { ai: false, storage: false, offlineSnapshot: false, share: false }, origin: "local", createdAtMs, updatedAtMs,
  };
}

function harness(pages: Array<{ artifacts: ArtifactRecord[]; nextCursor?: string }>) {
  const sent: ClientFrame[] = [];
  const lists: ArtifactListRequest[] = [];
  const gets: ArtifactGetRequest[] = [];
  const pending: Array<(r: CommandResult) => void> = [];
  const pendingGets: Array<(r: CommandResult) => void> = [];
  let statusCb: ((s: HostStatusFrame | null, e: HostStatusFeedEvent) => void) | null = null;
  let n = 0;
  const controller = new ArtifactsFeedController(
    (f) => sent.push(f),
    (p) => p + "-" + ++n,
    { watch: (cb) => { statusCb = cb; return () => { statusCb = null; }; } },
    (frame) => {
      if (frame.type === "artifact_get") { gets.push(frame); return new Promise((resolve) => pendingGets.push(resolve)); }
      if (frame.type === "artifact_list") lists.push(frame);
      return new Promise((resolve) => pending.push(resolve));
    },
    NO_TIMERS,
  );
  let feed: ArtifactsFeed | null = null;
  let publishes = 0;
  const stop = controller.watch((f) => { feed = f; publishes += 1; });
  const status = (fields: Record<string, unknown>) => statusCb?.({ type: "host_status", subId: "s", ...fields } as unknown as HostStatusFrame, "status");
  const answerList = async () => {
    const page = pages.shift() ?? { artifacts: [] };
    pending.shift()?.({ type: "command_result", reqId: "r", ok: true, value: { artifactList: page } } as unknown as CommandResult);
    await Promise.resolve(); await Promise.resolve(); await Promise.resolve();
  };
  /** Answers the nth artifact_get sent (0 first): the record, or a refusal with this reason. */
  const answerGet = async (nth: number, answer: ArtifactRecord | { readonly reason: string; readonly message: string }) => {
    const result = "artifactId" in answer
      ? { ok: true, value: { artifactDetail: { artifact: answer, versions: [] } } }
      : { ok: false, error: { code: "unavailable", retryable: false, ...answer } };
    pendingGets[nth]?.({ type: "command_result", reqId: "g", ...result } as unknown as CommandResult);
    await Promise.resolve(); await Promise.resolve(); await Promise.resolve();
  };
  return { controller, sent, lists, gets, status, answerList, answerGet, stop, publishes: () => publishes, watching: () => statusCb !== null, feed: () => feed as unknown as ArtifactsFeed };
}

const updated = (subId: string, artifact: ArtifactRecord, deleted = false) => ({ type: "artifact_updated", subId, artifact, ...(deleted ? { deleted: true } : {}) }) as unknown as HostFrame;
const subIdOf = (sent: ClientFrame[]) => (sent.filter((f) => f.type === "subscribe_artifacts").at(-1) as { subId: string } | undefined)?.subId;

describe("ArtifactsFeedController", () => {
  it("re-lists on artifacts_resync and keeps the published list object when nothing changed", async () => {
    const h = harness([{ artifacts: [record("a", 1)] }, { artifacts: [record("a", 1)] }]);
    h.controller.onOpen();
    h.status({ artifacts: true });
    h.controller.use(null);
    await h.answerList();
    const before = h.feed().scopes.local;
    h.controller.onFrame({ type: "error", subId: subIdOf(h.sent)!, code: "artifacts_resync", message: "" } as unknown as HostFrame);
    expect(h.sent.filter((f) => f.type === "subscribe_artifacts")).toHaveLength(2);
    await h.answerList();
    expect(h.feed().scopes.local).toBe(before);
  });

  it("tombstones an artifact a complete re-list no longer has, and only a complete one", async () => {
    // Deleted while this client was away: no artifact_updated ever arrives, only its absence from the re-list.
    const h = harness([
      { artifacts: [record("a", 2), record("b", 1)] },
      { artifacts: [record("b", 1)] },
    ]);
    h.controller.onOpen(); h.status({ artifacts: true }); h.controller.use(null);
    await h.answerList();
    h.controller.onFrame({ type: "error", subId: subIdOf(h.sent)!, code: "artifacts_resync", message: "" } as unknown as HostFrame);
    await h.answerList();
    expect(h.feed().scopes.local?.artifacts.map((a) => a.artifactId)).toEqual(["b"]);
    expect(h.feed().scopes.local?.deletedArtifactIds).toEqual(["a"]);

    // A re-list cut short by the page cap proves nothing about absence: no tombstone.
    const capped = harness([{ artifacts: [record("a", 2)] }, ...Array.from({ length: 20 }, (_, i) => ({ artifacts: [record("x" + i, 1)], nextCursor: "c" + i }))]);
    capped.controller.onOpen(); capped.status({ artifacts: true }); capped.controller.use(null);
    await capped.answerList();
    capped.controller.onFrame({ type: "error", subId: subIdOf(capped.sent)!, code: "artifacts_resync", message: "" } as unknown as HostFrame);
    for (let i = 0; i < 20; i += 1) await capped.answerList();
    expect(capped.feed().scopes.local?.deletedArtifactIds).toEqual([]);
  });

  it("serves another machine only when the host forwards artifacts, and stops watching status when unused", () => {
    const h = harness([]);
    h.controller.onOpen();
    h.status({ artifacts: true });
    const release = h.controller.use(REMOTE);
    expect(h.feed().scopes["m:studio-node"]?.status).toBe("unavailable");
    h.status({ artifacts: true, remoteArtifacts: true });
    expect(h.sent.at(-1)).toMatchObject({ type: "subscribe_artifacts", machine: REMOTE });
    release();
    expect(h.sent.at(-1)).toMatchObject({ type: "unsubscribe" });
    h.stop();
    expect(h.watching()).toBe(false);
    expect(h.controller.current).toBe(EMPTY_ARTIFACTS_FEED);
  });
});

/** A harness whose host serves artifacts (this machine's and others'). */
function served(pages: Parameters<typeof harness>[0] = []) {
  const h = harness(pages);
  h.controller.onOpen();
  h.status({ artifacts: true, remoteArtifacts: true });
  return h;
}
const count = (sent: ClientFrame[], type: ClientFrame["type"]) => sent.filter((f) => f.type === type).length;
const resync = (sent: ClientFrame[]) => ({ type: "error", subId: subIdOf(sent)!, code: "artifacts_resync", message: "" }) as unknown as HostFrame;

describe("ArtifactsFeedController record holds", () => {
  it("keeps a live update over an older artifact_get answer, and takes a newer answer", async () => {
    const h = served();
    h.controller.useRecord(null, "a", () => {});
    h.controller.useRecord(null, "b", () => {});
    h.controller.onFrame(updated(subIdOf(h.sent)!, record("a", 1, 5, 2)));
    h.controller.onFrame(updated(subIdOf(h.sent)!, record("b", 1, 5, 2)));
    await h.answerGet(0, record("a", 1, 1, 1));
    await h.answerGet(1, record("b", 1, 7, 3));
    expect(h.controller.record(null, "a").record?.latestVersion).toBe(2);
    expect(h.controller.record(null, "b").record?.latestVersion).toBe(3);
  });

  it("reads held records again on artifacts_resync, shows the last one meanwhile, and drops the older answer", async () => {
    const h = served();
    h.controller.useRecord(null, "a", () => {});
    h.controller.useRecord(null, "b", () => {});
    await h.answerGet(0, record("a", 1));
    const before = h.controller.record(null, "a");
    h.controller.onFrame(resync(h.sent));
    expect(count(h.sent, "subscribe_artifacts")).toBe(2);
    expect(h.gets.map((g) => g.artifactId)).toEqual(["a", "b", "a", "b"]);
    expect(h.controller.record(null, "a")).toBe(before);
    await h.answerGet(1, record("b", 1, 1, 1));
    expect(h.controller.record(null, "b").record).toBeNull();
    await h.answerGet(3, record("b", 1, 4, 2));
    await h.answerGet(2, record("a", 1));
    expect(h.controller.record(null, "b").record?.latestVersion).toBe(2);
    expect(h.controller.record(null, "a")).toBe(before);
    expect(h.lists).toEqual([]);
  });

  it("subscribes and reads once when the status is replayed to the hold itself", () => {
    const sent: ClientFrame[] = [];
    const reads: string[] = [];
    const status = { type: "host_status", subId: "s", artifacts: true } as unknown as HostStatusFrame;
    const controller = new ArtifactsFeedController((f) => sent.push(f), (p) => p, { watch: (cb) => { cb(status, "status"); return () => {}; } },
      (frame) => { reads.push(frame.type); return new Promise(() => {}); }, NO_TIMERS);
    controller.onOpen();
    controller.useRecord(null, "a", () => {});
    expect([sent.map((f) => f.type), reads]).toEqual([["subscribe_artifacts"], ["artifact_get"]]);
    controller.use(null);
    expect([sent.map((f) => f.type), reads]).toEqual([["subscribe_artifacts"], ["artifact_get", "artifact_list"]]);
  });

  it("forgets a released record, its late answer, and the status watch", async () => {
    const h = served();
    const release = h.controller.useRecord(null, "a", () => {});
    const releaseB = h.controller.useRecord(null, "b", () => {});
    await h.answerGet(0, record("a", 1));
    release();
    release();
    expect(h.controller.record(null, "a").record).toBeNull();
    const again = h.controller.useRecord(null, "a", () => {});
    expect(h.gets.map((g) => g.artifactId)).toEqual(["a", "b", "a"]);
    again();
    await h.answerGet(2, record("a", 1));
    expect(h.controller.record(null, "a").record).toBeNull();
    expect(count(h.sent, "unsubscribe")).toBe(0);
    releaseB();
    expect(count(h.sent, "unsubscribe")).toBe(1);
    h.stop();
    expect(h.watching()).toBe(false);
  });
});
