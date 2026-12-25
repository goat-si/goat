import { describe, expect, it } from "vitest";
import type { ArtifactRecord, HostFrame } from "@goat2/contracts-rs";
import { ArtifactsFeedController, artifactsScopeKey, type ArtifactListRequest, type ArtifactsFeed } from "./artifacts.ts";
import type { HostStatus, HostStatusEvent } from "./hostStatus.ts";
import type { ClientFrame, CommandResult } from "./wire.ts";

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
  let statusCb: ((s: HostStatus | null, e: HostStatusEvent) => void) | null = null;
  let n = 0;
  const controller = new ArtifactsFeedController(
    (f) => sent.push(f),
    (p) => p + "-" + ++n,
    { watch: (cb) => { statusCb = cb; return () => { statusCb = null; }; } },
    (frame) => { if (frame.type === "artifact_list") lists.push(frame); return new Promise((resolve) => pending.push(resolve)); },
    { setTimeout: () => null, clearTimeout: () => {} },
  );
  let feed: ArtifactsFeed | null = null;
  controller.watch((f) => { feed = f; });
  const status = (fields: Record<string, unknown>) => statusCb?.({ type: "host_status", subId: "s", ...fields } as unknown as HostStatus, "status");
  const answerList = async () => {
    const page = pages.shift() ?? { artifacts: [] };
    pending.shift()?.({ type: "command_result", reqId: "r", ok: true, value: { artifactList: page } } as unknown as CommandResult);
    await Promise.resolve(); await Promise.resolve(); await Promise.resolve();
  };
  return { controller, sent, lists, status, answerList, feed: () => feed as unknown as ArtifactsFeed };
}

const updated = (subId: string, artifact: ArtifactRecord, deleted = false) => ({ type: "artifact_updated", subId, artifact, ...(deleted ? { deleted: true } : {}) }) as unknown as HostFrame;

describe("ArtifactsFeedController", () => {
  it("sends nothing before host_status says the host has artifacts", () => {
    const h = harness([]);
    h.controller.onOpen();
    h.controller.use(null);
    expect(h.sent).toEqual([]);
    h.status({});
    expect(h.sent).toEqual([]);
    expect(h.feed().scopes.local?.status).toBe("unavailable");
  });

  it("subscribes, reads every page, and keeps a change the feed reported while the list was read", async () => {
    const h = harness([{ artifacts: [record("b", 2)], nextCursor: "c1" }, { artifacts: [record("a", 1)] }]);
    h.controller.onOpen();
    h.status({ artifacts: true });
    h.controller.use(null);
    const sub = h.sent.find((f) => f.type === "subscribe_artifacts") as { subId: string } | undefined;
    expect(sub).toBeDefined();
    // While page 1 is in flight, "a" gets v2 and "c" is created then "b" deleted.
    h.controller.onFrame(updated(sub!.subId, record("a", 1, 5, 2)));
    h.controller.onFrame(updated(sub!.subId, record("c", 3)));
    h.controller.onFrame(updated(sub!.subId, record("b", 2), true));
    await h.answerList();
    expect(h.lists[1]).toMatchObject({ type: "artifact_list", cursor: "c1" });
    await h.answerList();
    const scope = h.feed().scopes[artifactsScopeKey(null)];
    expect(scope?.status).toBe("ready");
    expect(scope?.artifacts.map((a) => a.artifactId + "@" + a.latestVersion)).toEqual(["c@1", "a@2"]);
  });

  it("lists and subscribes again after artifacts_resync, and drops a late answer of the old list", async () => {
    const h = harness([{ artifacts: [record("old", 1)] }, { artifacts: [record("new", 2)] }]);
    h.controller.onOpen();
    h.status({ artifacts: true });
    h.controller.use(null);
    const first = (h.sent.at(-1) as { subId: string }).subId;
    h.controller.onFrame({ type: "error", subId: first, code: "artifacts_resync", message: "" } as unknown as HostFrame);
    const second = (h.sent.at(-1) as { type: string; subId: string });
    expect(second.type).toBe("subscribe_artifacts");
    expect(second.subId).not.toBe(first);
    await h.answerList(); // the first list's answer arrives late: ignored
    expect(h.feed().scopes.local?.artifacts).toEqual([]);
    await h.answerList();
    expect(h.feed().scopes.local?.artifacts.map((a) => a.artifactId)).toEqual(["new"]);
  });

  it("asks another machine only when the host forwards artifacts, and unsubscribes on release", () => {
    const h = harness([]);
    h.controller.onOpen();
    h.status({ artifacts: true });
    const release = h.controller.use(REMOTE);
    expect(h.sent.filter((f) => f.type === "subscribe_artifacts")).toEqual([]);
    h.status({ artifacts: true, remoteArtifacts: true });
    const sub = h.sent.find((f) => f.type === "subscribe_artifacts") as { subId: string; machine?: unknown } | undefined;
    expect(sub?.machine).toEqual(REMOTE);
    expect(h.lists.at(-1)?.machine).toEqual(REMOTE);
    release();
    expect(h.sent.at(-1)).toEqual({ type: "unsubscribe", subId: sub?.subId });
    expect(h.feed().scopes[artifactsScopeKey(REMOTE)]).toBeUndefined();
  });

  it("shows another error as unavailable and ignores frames of other subscriptions", () => {
    const h = harness([]);
    h.controller.onOpen();
    h.status({ artifacts: true });
    h.controller.use(null);
    expect(h.controller.onFrame(updated("someone-else", record("x", 1)))).toBe(false);
    const sub = (h.sent.at(-1) as { subId: string }).subId;
    h.controller.onFrame({ type: "error", subId: sub, code: "not_available", message: "Artifacts are not turned on on this machine" } as unknown as HostFrame);
    expect(h.feed().scopes.local).toMatchObject({ status: "unavailable", message: "Artifacts are not turned on on this machine" });
  });
});

describe("ArtifactsFeedController keeps unchanged machines' lists (ART-UX flicker)", () => {
  it("one machine's answer or change publishes a new list for that machine only", async () => {
    const h = harness([{ artifacts: [record("here", 1)] }, { artifacts: [record("there", 2)] }]);
    h.controller.onOpen();
    h.status({ artifacts: true, remoteArtifacts: true });
    h.controller.use(null);
    h.controller.use(REMOTE);
    await h.answerList();
    const local = h.feed().scopes.local;
    expect(local?.status).toBe("ready");
    await h.answerList();
    // The remote answer arrived: this machine's list is the same object, so its section does not re-render.
    expect(h.feed().scopes.local).toBe(local);
    const remote = h.feed().scopes[artifactsScopeKey(REMOTE)];
    expect(remote?.artifacts.map((a) => a.artifactId)).toEqual(["there"]);
    const remoteSub = h.sent.filter((f) => f.type === "subscribe_artifacts").at(-1) as { subId: string };
    h.controller.onFrame(updated(remoteSub.subId, record("there", 2, 9, 2)));
    expect(h.feed().scopes.local).toBe(local);
    expect(h.feed().scopes[artifactsScopeKey(REMOTE)]).not.toBe(remote);
    // A second holder of the same machine changes nothing either.
    const release = h.controller.use(null);
    expect(h.feed().scopes.local).toBe(local);
    release();
    expect(h.feed().scopes.local).toBe(local);
  });
});
