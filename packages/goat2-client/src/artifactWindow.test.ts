// Artifact windows: one thread's artifacts read page by page and kept live on the machine's one subscription, through
// ArtifactsFeedController and structural ports only.
import { describe, expect, it } from "vitest";
import type { ArtifactRecord, ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { ArtifactsFeedController, type HostStatusFeedEvent } from "./artifactsFeed.ts";
import { EMPTY_ARTIFACT_WINDOW, threadArtifactSource, type ArtifactListRequest, type ArtifactPageSource } from "./artifactWindow.ts";
import type { HostStatusFrame } from "./remoteCaps.ts";
import type { CommandResult } from "./wire.ts";
const T1 = threadArtifactSource("t-1");

/** An artifact of thread t-1, made at this time; updatedAtMs and version follow its edits. */
function record(id: string, createdAtMs: number, over: Partial<ArtifactRecord> = {}): ArtifactRecord {
  return {
    artifactId: id, title: id, kind: "html", status: "active", latestVersion: 1, latestVersionId: "v-" + id, threadId: "t-1",
    capabilities: { ai: false, storage: false, offlineSnapshot: false, share: false }, origin: "local", createdAtMs, updatedAtMs: createdAtMs, ...over,
  };
}

function harness(status: Record<string, unknown> = { artifacts: true, remoteArtifacts: true }) {
  const sent: ClientFrame[] = [];
  const lists: ArtifactListRequest[] = [];
  const answers: Array<(r: CommandResult) => void> = [];
  const reads: string[] = [];
  let statusCb: ((s: HostStatusFrame | null, e: HostStatusFeedEvent) => void) | null = null;
  let n = 0;
  const controller = new ArtifactsFeedController(
    (f) => sent.push(f),
    (p) => p + "-" + ++n,
    { watch: (cb) => { statusCb = cb; return () => { statusCb = null; }; } },
    (frame) => {
      reads.push(frame.type);
      if (frame.type !== "artifact_list") return new Promise(() => {});
      lists.push(frame);
      return new Promise((resolve) => answers.push(resolve));
    },
    { setTimeout: () => null, clearTimeout: () => {} },
  );
  let publishes = 0;
  controller.watch(() => { publishes += 1; });
  const setStatus = (fields: Record<string, unknown>) => statusCb?.({ type: "host_status", subId: "s", ...fields } as unknown as HostStatusFrame, "status");
  controller.onOpen();
  setStatus(status);
  const settle = async (nth: number, result: Record<string, unknown>) => {
    answers[nth]?.({ type: "command_result", reqId: "r", ...result } as unknown as CommandResult);
    await Promise.resolve(); await Promise.resolve(); await Promise.resolve();
  };
  /** Answers the nth artifact_list sent (0 first). */
  const page = (nth: number, artifacts: ArtifactRecord[], nextCursor?: string) =>
    settle(nth, { ok: true, value: { artifactList: { artifacts, ...(nextCursor ? { nextCursor } : {}) } } });
  const fail = (nth: number, message: string) => settle(nth, { ok: false, error: { code: "unavailable", reason: "timeout", message, retryable: true } });
  const subId = () => (sent.filter((f) => f.type === "subscribe_artifacts").at(-1) as { subId: string }).subId;
  const live = (artifact: ArtifactRecord, deleted = false) =>
    controller.onFrame({ type: "artifact_updated", subId: subId(), artifact, ...(deleted ? { deleted: true } : {}) } as unknown as HostFrame);
  const error = (code: string, message = "") => controller.onFrame({ type: "error", subId: subId(), code, message } as unknown as HostFrame);
  const view = (source: ArtifactPageSource = T1) => controller.window(null, source);
  const ids = () => view().artifacts.map((a) => a.artifactId);
  const count = (type: ClientFrame["type"]) => sent.filter((f) => f.type === type).length;
  return { controller, sent, lists, reads, setStatus, page, fail, live, error, view, ids, count, publishes: () => publishes };
}

/** A window that has read rows d and b, with more after b. */
async function paged() {
  const h = harness();
  let changes = 0;
  const release = h.controller.useWindow(null, T1, () => { changes += 1; });
  await h.page(0, [record("d", 40), record("b", 20)], "c1");
  return { ...h, release, changes: () => changes };
}

describe("artifact windows", () => {
  it("keeps what the feed said while a page was read over older rows in that page", async () => {
    const h = await paged();
    h.controller.loadMore(null, T1);
    h.live(record("a5", 15, { updatedAtMs: 90, title: "newer" }));
    h.live(record("a4", 14), true);
    h.live(record("a3", 13, { updatedAtMs: 90, threadId: "t-2" }));
    h.live(record("a2", 12, { updatedAtMs: 13, title: "older" }));
    h.live(record("a1", 11));
    h.live(record("a0", 5));
    expect(h.ids()).toEqual(["d", "b"]);
    await h.page(1, [record("a5", 15), record("a4", 14), record("a3", 13), record("a2", 12, { updatedAtMs: 80, title: "page" }), record("a", 10)], "c2");
    // a1 was made while the page was read and belongs inside it; a0 belongs to a later page.
    expect(h.view().artifacts.map((a) => a.title)).toEqual(["d", "b", "newer", "page", "a1", "a"]);
  });

  it("reads the first page again on artifacts_resync and shows the old rows until it arrives", async () => {
    const h = await paged();
    h.controller.loadMore(null, T1);
    h.error("artifacts_resync");
    expect(h.count("subscribe_artifacts")).toBe(2);
    expect(h.lists[2]).toEqual({ type: "artifact_list", limit: 100, threadId: "t-1" });
    // The page of the older subscription is dropped; the running read keeps loadMore waiting.
    await h.page(1, [record("a", 10)]);
    h.controller.loadMore(null, T1);
    expect(h.lists).toHaveLength(3);
    expect(h.view()).toMatchObject({ status: "ready", reading: true });
    expect(h.ids()).toEqual(["d", "b"]);
    h.live(record("e", 50));
    await h.page(2, [record("d", 40, { updatedAtMs: 70, title: "D2" })], "n1");
    // The page after it is read by itself, up to where the window was.
    expect(h.view().artifacts.map((a) => a.title)).toEqual(["e", "D2", "b"]);
    expect(h.lists[3]).toMatchObject({ cursor: "n1" });
    await h.page(3, [record("c", 30)], "n2");
    expect(h.ids()).toEqual(["e", "d", "c", "b"]);
    await h.page(4, [record("a", 10)], "n3");
    expect(h.ids()).toEqual(["e", "d", "c", "a"]);
    expect(h.view()).toMatchObject({ reading: false, hasMore: true });
    expect(h.lists).toHaveLength(5);
  });

  it("keeps its rows while disconnected and reads the first page again on reconnect", async () => {
    const h = await paged();
    h.controller.loadMore(null, T1);
    h.controller.onClosed();
    expect(h.view()).toMatchObject({ status: "ready", reading: false });
    h.controller.loadMore(null, T1);
    expect(h.lists).toHaveLength(2);
    h.controller.onOpen();
    await h.page(1, [record("late", 1)]);
    expect(h.ids()).toEqual(["d", "b"]);
    await h.page(2, [record("d", 40)]);
    expect(h.view()).toMatchObject({ hasMore: false, reading: false });
    expect(h.ids()).toEqual(["d"]);
  });

  it("ends the window when a page names itself as the next one", async () => {
    const h = await paged();
    h.controller.loadMore(null, T1);
    await h.page(1, [record("a", 10)], "c1");
    expect(h.view()).toMatchObject({ status: "ready", hasMore: false, reading: false });
    expect(h.ids()).toEqual(["d", "b", "a"]);
    // The first page read again may well name the page it named before.
    h.error("artifacts_resync");
    await h.page(2, [record("d", 40), record("b", 20)], "c1");
    expect(h.view().hasMore).toBe(true);
  });

  it("subscribes again on loadMore after the machine refused, and waits for the connection while there is none", async () => {
    const h = await paged();
    h.error("unavailable", "Mac Studio is offline");
    h.controller.loadMore(null, T1);
    expect(h.count("subscribe_artifacts")).toBe(2);
    expect(h.view()).toMatchObject({ reading: true });
    await h.page(1, [record("d", 40)]);
    expect(h.view()).toMatchObject({ status: "ready", hasMore: false, message: null });
    expect(h.ids()).toEqual(["d"]);
    h.controller.onClosed();
    h.controller.loadMore(null, T1);
    expect(h.view().status).toBe("ready");
    expect(h.lists).toHaveLength(2);
  });

  it("forgets a released window and its late answer", async () => {
    const h = await paged();
    h.controller.loadMore(null, T1);
    const changes = h.changes();
    h.release();
    h.release();
    expect(h.count("unsubscribe")).toBe(1);
    expect(h.view()).toBe(EMPTY_ARTIFACT_WINDOW);
    h.controller.useWindow(null, T1, () => {});
    await h.page(1, [record("a", 10)]);
    expect(h.view()).toMatchObject({ status: "loading", artifacts: [] });
    expect(h.changes()).toBe(changes);
    h.controller.loadMore(null, T1);
    expect(h.lists).toHaveLength(3);
  });
});
