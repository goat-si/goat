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

describe("watchUpdates", () => {
  it("hears every change of a machine no view shows, without listing or reading it", () => {
    const h = harness([]);
    const events: unknown[] = [];
    const release = h.controller.watchUpdates(REMOTE, (event) => events.push(event === "started" ? event : [event.artifact.artifactId, event.artifact.latestVersion, event.deleted]));
    h.controller.onOpen();
    h.status({ artifacts: true, remoteArtifacts: true, artifactLibrary: true, remoteArtifactLibrary: true });
    const subId = subIdOf(h.sent)!;
    h.controller.onFrame(updated(subId, record("a", 1, 2, 3)));
    h.controller.onFrame(updated(subId, record("a", 1, 2, 3), true));
    expect(events).toEqual(["started", ["a", 3, false], ["a", 3, true]]);
    // The feed fell behind: what was missed has to be asked for again.
    h.controller.onFrame({ type: "error", subId, code: "artifacts_resync", message: "" } as unknown as HostFrame);
    expect(events.at(-1)).toBe("started");
    expect(events).toHaveLength(4);
    expect([h.lists, h.gets]).toEqual([[], []]);
    expect(h.feed().scopes).toEqual({});
    release();
    release();
    expect(h.sent.at(-1)).toMatchObject({ type: "unsubscribe" });
    h.controller.onFrame(updated(subIdOf(h.sent)!, record("b", 1)));
    expect(events).toHaveLength(4);
  });

  it("starts at once on a machine that is already followed", async () => {
    const h = harness([{ artifacts: [] }]);
    h.controller.onOpen();
    h.status({ artifacts: true });
    const stopList = h.controller.use(null);
    await h.answerList();
    const events: unknown[] = [];
    const release = h.controller.watchUpdates(null, (event) => events.push(event));
    expect(events).toEqual(["started"]);
    stopList();
    h.controller.onFrame(updated(subIdOf(h.sent)!, record("a", 1)));
    expect(events).toHaveLength(2);
    release();
  });
});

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
  it("reads one artifact with one shared artifact_get and never lists the machine", async () => {
    const h = served();
    const seen = [0, 0];
    h.controller.useRecord(null, "a", () => { seen[0]! += 1; });
    h.controller.useRecord(null, "a", () => { seen[1]! += 1; });
    expect(h.controller.record(null, "a")).toEqual({ status: "loading", record: null, deleted: false, message: null });
    await h.answerGet(0, record("a", 1));
    h.controller.useRecord(null, "a", () => {});
    expect(h.controller.record(null, "a")).toMatchObject({ status: "ready", record: { title: "a" }, deleted: false });
    expect(seen).toEqual([1, 1]);
    expect(h.gets).toEqual([{ type: "artifact_get", artifactId: "a" }]);
    expect(count(h.sent, "subscribe_artifacts")).toBe(1);
    expect(h.lists).toEqual([]);
    // A record is no list: a view of the machine's artifacts must not take it for one.
    expect(h.feed().scopes).toEqual({});
  });

  it("names the machine on the read and shares its subscription between artifacts", () => {
    const h = served();
    h.controller.useRecord(REMOTE, "a", () => {});
    h.controller.useRecord({ ...REMOTE, name: "Renamed" }, "b", () => {});
    expect(h.sent).toEqual([{ type: "subscribe_artifacts", subId: "artifacts-1", machine: REMOTE }]);
    expect(h.gets).toEqual([
      { type: "artifact_get", artifactId: "a", machine: REMOTE },
      { type: "artifact_get", artifactId: "b", machine: REMOTE },
    ]);
  });

  it("follows artifact_updated for the held id and publishes nothing for the others", async () => {
    const h = served();
    let changes = 0;
    h.controller.useRecord(null, "a", () => { changes += 1; });
    await h.answerGet(0, record("a", 1));
    const published = h.publishes();
    const before = h.controller.record(null, "a");
    h.controller.onFrame(updated(subIdOf(h.sent)!, record("other", 5)));
    h.controller.onFrame(updated(subIdOf(h.sent)!, record("other", 5), true));
    expect(changes).toBe(1);
    expect(h.controller.record(null, "a")).toBe(before);
    h.controller.onFrame(updated(subIdOf(h.sent)!, record("a", 1, 9, 2)));
    expect(changes).toBe(2);
    expect(h.controller.record(null, "a").record?.latestVersion).toBe(2);
    // Stars and pins change without a new updatedAtMs; an older record never replaces a newer one.
    h.controller.onFrame(updated(subIdOf(h.sent)!, { ...record("a", 1, 9, 2), starred: true }));
    h.controller.onFrame(updated(subIdOf(h.sent)!, record("a", 1, 3, 1)));
    expect(h.controller.record(null, "a").record).toMatchObject({ latestVersion: 2, starred: true });
    expect(h.publishes()).toBe(published);
  });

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

  it("marks a record deleted by a frame, by not_found, and not again by a late answer", async () => {
    const h = served();
    for (const id of ["a", "b", "c"]) h.controller.useRecord(null, id, () => {});
    await h.answerGet(0, record("a", 1));
    h.controller.onFrame(updated(subIdOf(h.sent)!, record("a", 1), true));
    await h.answerGet(1, { reason: "not_found", message: "No such artifact" });
    h.controller.onFrame(updated(subIdOf(h.sent)!, record("c", 1), true));
    await h.answerGet(2, record("c", 1));
    for (const id of ["a", "b", "c"]) expect(h.controller.record(null, id)).toEqual({ status: "ready", record: null, deleted: true, message: null });
    h.controller.onFrame(updated(subIdOf(h.sent)!, record("a", 1, 2)));
    expect(h.controller.record(null, "a")).toMatchObject({ deleted: false, record: { artifactId: "a" } });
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

  it("reads held records again after a reconnect and finds one deleted meanwhile", async () => {
    const h = served();
    h.controller.useRecord(null, "a", () => {});
    await h.answerGet(0, record("a", 1));
    h.controller.onClosed();
    expect(h.controller.record(null, "a").record?.artifactId).toBe("a");
    h.controller.onOpen();
    expect(h.gets).toHaveLength(2);
    expect(h.controller.record(null, "a")).toMatchObject({ status: "ready", record: { artifactId: "a" } });
    await h.answerGet(1, { reason: "not_found", message: "No such artifact" });
    expect(h.controller.record(null, "a")).toMatchObject({ record: null, deleted: true });
  });

  it("lists the machine when a list hold joins and drops that list when it leaves", async () => {
    const h = served([{ artifacts: [record("a", 1), record("b", 2)] }, { artifacts: [record("b", 2)] }]);
    const releaseRecord = h.controller.useRecord(null, "a", () => {});
    await h.answerGet(0, record("a", 1));
    const releaseList = h.controller.use(null);
    expect(h.feed().scopes.local?.status).toBe("loading");
    await h.answerList();
    expect(h.feed().scopes.local?.artifacts.map((a) => a.artifactId)).toEqual(["b", "a"]);
    // The list already has b, live: no read of its own.
    h.controller.useRecord(null, "b", () => {})();
    expect(h.gets).toHaveLength(1);
    releaseList();
    expect(h.feed().scopes).toEqual({});
    expect([count(h.sent, "subscribe_artifacts"), count(h.sent, "unsubscribe")]).toEqual([1, 0]);
    h.controller.onFrame(updated(subIdOf(h.sent)!, record("a", 1, 6, 2)));
    expect(h.controller.record(null, "a").record?.latestVersion).toBe(2);

    // The next list starts empty and reads again; one dropped while it is read never publishes.
    const releaseSecond = h.controller.use(null);
    expect(h.feed().scopes.local).toMatchObject({ status: "loading", artifacts: [] });
    expect(h.lists).toHaveLength(2);
    releaseSecond();
    await h.answerList();
    expect(h.feed().scopes).toEqual({});
    releaseRecord();
    expect(count(h.sent, "unsubscribe")).toBe(1);
  });

  it("keeps a list live when the record hold leaves", async () => {
    const h = served([{ artifacts: [record("a", 1)] }]);
    h.controller.use(null);
    await h.answerList();
    const list = h.feed().scopes.local;
    h.controller.useRecord(null, "a", () => {})();
    expect(h.feed().scopes.local).toBe(list);
    expect(count(h.sent, "unsubscribe")).toBe(0);
  });

  it("says why a scope is unavailable and reads once it is served", async () => {
    const h = harness([]);
    h.controller.onOpen();
    h.status({ artifacts: true });
    h.controller.useRecord(REMOTE, "a", () => {});
    expect(h.controller.record(REMOTE, "a")).toEqual({ status: "unavailable", record: null, deleted: false, message: null });
    expect([h.sent, h.gets]).toEqual([[], []]);
    h.status({ artifacts: true, remoteArtifacts: true });
    expect(h.controller.record(REMOTE, "a").status).toBe("loading");
    await h.answerGet(0, record("a", 1));
    h.controller.onFrame({ type: "error", subId: subIdOf(h.sent)!, code: "unavailable", message: "Mac Studio is offline" } as unknown as HostFrame);
    expect(h.controller.record(REMOTE, "a")).toMatchObject({ status: "unavailable", record: { artifactId: "a" }, message: "Mac Studio is offline" });
    // Another view of the same machine hears the same reason and does not ask a machine that refused.
    h.controller.useRecord(REMOTE, "b", () => {});
    expect(h.controller.record(REMOTE, "b")).toMatchObject({ status: "unavailable", message: "Mac Studio is offline" });
    expect(h.gets).toHaveLength(1);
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

  it("keeps a failed read's reason and reads again for the next hold", async () => {
    const h = served();
    h.controller.useRecord(null, "a", () => {});
    await h.answerGet(0, { reason: "timeout", message: "No answer" });
    expect(h.controller.record(null, "a")).toEqual({ status: "unavailable", record: null, deleted: false, message: "No answer" });
    h.controller.useRecord(null, "a", () => {});
    await h.answerGet(1, record("a", 1));
    expect(h.controller.record(null, "a")).toMatchObject({ status: "ready", record: { artifactId: "a" }, message: null });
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
