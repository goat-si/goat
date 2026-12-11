// Artifacts feed core (Part 3 slice 5A): host-status gating, paged reads merged with live updates, resync and the
// remote scope, through structural ports only.
import { describe, expect, it } from "vitest";
import type { ArtifactRecord, ClientFrame, HostFrame } from "@goat2/contracts-rs";
import type { CommandResult } from "./wire.ts";
import type { HostStatusFrame } from "./remoteCaps.ts";
import {
  ArtifactsFeedController,
  EMPTY_ARTIFACTS_FEED,
  artifactsScopeKey,
  hasPinnedVersions,
  type ArtifactListRequest,
  type ArtifactsFeed,
  type HostStatusFeedEvent,
} from "./artifactsFeed.ts";

const REMOTE = { nodeId: "studio-node", name: "Mac Studio" };

function record(id: string, createdAtMs: number, updatedAtMs = createdAtMs, latestVersion = 1): ArtifactRecord {
  return {
    artifactId: id, title: id, kind: "html", status: "active", latestVersion, latestVersionId: "v-" + id + "-" + latestVersion,
    capabilities: { ai: false, storage: false, offlineSnapshot: false, share: false }, origin: "local", createdAtMs, updatedAtMs,
  };
}

function harness(pages: Array<{ artifacts: ArtifactRecord[]; nextCursor?: string }>) {
  const sent: ClientFrame[] = [];
  const lists: ArtifactListRequest[] = [];
  const pending: Array<(r: CommandResult) => void> = [];
  let statusCb: ((s: HostStatusFrame | null, e: HostStatusFeedEvent) => void) | null = null;
  let n = 0;
  const controller = new ArtifactsFeedController(
    (f) => sent.push(f),
    (p) => p + "-" + ++n,
    { watch: (cb) => { statusCb = cb; return () => { statusCb = null; }; } },
    (frame) => { lists.push(frame); return new Promise((resolve) => pending.push(resolve)); },
  );
  let feed: ArtifactsFeed | null = null;
  const stop = controller.watch((f) => { feed = f; });
  const status = (fields: Record<string, unknown>) => statusCb?.({ type: "host_status", subId: "s", ...fields } as unknown as HostStatusFrame, "status");
  const answerList = async () => {
    const page = pages.shift() ?? { artifacts: [] };
    pending.shift()?.({ type: "command_result", reqId: "r", ok: true, value: { artifactList: page } } as unknown as CommandResult);
    await Promise.resolve(); await Promise.resolve(); await Promise.resolve();
  };
  return { controller, sent, lists, status, answerList, stop, watching: () => statusCb !== null, feed: () => feed as unknown as ArtifactsFeed };
}

const updated = (subId: string, artifact: ArtifactRecord, deleted = false) => ({ type: "artifact_updated", subId, artifact, ...(deleted ? { deleted: true } : {}) }) as unknown as HostFrame;
const subIdOf = (sent: ClientFrame[]) => (sent.filter((f) => f.type === "subscribe_artifacts").at(-1) as { subId: string } | undefined)?.subId;

describe("ArtifactsFeedController", () => {
  it("names scopes by machine", () => {
    expect(artifactsScopeKey(null)).toBe("local");
    expect(artifactsScopeKey(REMOTE)).toBe("m:studio-node");
  });
  it("retries an unavailable scope without dropping its subscribers", () => {
    const h = harness([]);
    h.controller.onOpen(); h.status({ artifacts: true });
    h.controller.use(null);
    h.controller.onFrame({ type: "error", subId: subIdOf(h.sent)!, code: "offline", message: "offline" } as unknown as HostFrame);
    expect(h.feed().scopes.local?.status).toBe("unavailable");
    h.controller.retry(null);
    expect(h.sent.filter((frame) => frame.type === "subscribe_artifacts")).toHaveLength(2);
  });

  it("derives pinned-version presence from the count, including old hosts", () => {
    expect(hasPinnedVersions(record("a", 1))).toBe(false);
    expect(hasPinnedVersions({ ...record("a", 1), pinnedCount: 0 })).toBe(false);
    expect(hasPinnedVersions({ ...record("a", 1), pinnedCount: 2 })).toBe(true);
  });

  it("sends nothing before host_status says the host has artifacts", () => {
    const h = harness([]);
    h.controller.onOpen();
    h.controller.use(null);
    h.status({});
    expect(h.sent).toEqual([]);
    expect(h.feed().scopes.local?.status).toBe("unavailable");
  });

  it("reads every page and keeps a change the feed reported while the list was read", async () => {
    const h = harness([{ artifacts: [record("b", 2)], nextCursor: "c1" }, { artifacts: [record("a", 1)] }]);
    h.controller.onOpen();
    h.status({ artifacts: true });
    h.controller.use(null);
    const sub = subIdOf(h.sent)!;
    h.controller.onFrame(updated(sub, record("a", 1, 5, 2)));
    h.controller.onFrame(updated(sub, record("c", 3)));
    h.controller.onFrame(updated(sub, record("b", 2), true));
    await h.answerList();
    expect(h.lists[1]).toMatchObject({ type: "artifact_list", cursor: "c1" });
    await h.answerList();
    const scope = h.feed().scopes.local;
    expect(scope?.status).toBe("ready");
    expect(scope?.artifacts.map((a) => a.artifactId + "@" + a.latestVersion)).toEqual(["c@1", "a@2"]);
  });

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

  it("publishes star and retained version counts even when updatedAtMs stays unchanged", async () => {
    const h = harness([{ artifacts: [record("a", 1)] }]);
    h.controller.onOpen(); h.status({ artifacts: true }); h.controller.use(null);
    await h.answerList();
    h.controller.onFrame(updated(subIdOf(h.sent)!, { ...record("a", 1), starred: true, versionCount: 3, pinnedCount: 1 }));
    expect(h.feed().scopes.local?.artifacts[0]).toMatchObject({ starred: true, versionCount: 3, pinnedCount: 1 });
  });

  it("keeps deleted identities visible to open viewers and clears them on a later update", async () => {
    const h = harness([{ artifacts: [record("a", 1)] }]);
    h.controller.onOpen(); h.status({ artifacts: true }); h.controller.use(null);
    await h.answerList();
    const sub = subIdOf(h.sent)!;
    h.controller.onFrame(updated(sub, record("a", 1), true));
    expect(h.feed().scopes.local?.artifacts).toEqual([]);
    expect(h.feed().scopes.local?.deletedArtifactIds).toContain("a");
    h.controller.onFrame(updated(sub, record("a", 1, 2)));
    expect(h.feed().scopes.local?.deletedArtifactIds).not.toContain("a");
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
