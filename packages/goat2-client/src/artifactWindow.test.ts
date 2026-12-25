// Artifact windows: one thread's artifacts read page by page and kept live on the machine's one subscription, through
// ArtifactsFeedController and structural ports only.
import { describe, expect, it } from "vitest";
import type { ArtifactRecord, ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { ArtifactsFeedController, type HostStatusFeedEvent } from "./artifactsFeed.ts";
import { EMPTY_ARTIFACT_WINDOW, threadArtifactSource, type ArtifactListRequest, type ArtifactPageSource } from "./artifactWindow.ts";
import type { HostStatusFrame } from "./remoteCaps.ts";
import type { CommandResult } from "./wire.ts";

const REMOTE = { nodeId: "studio-node", name: "Mac Studio" };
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
  it("reads one page when opened and the next only on loadMore, one request at a time", async () => {
    const h = harness();
    h.controller.useWindow(null, T1, () => {});
    expect(h.view()).toEqual({ status: "loading", artifacts: [], hasMore: false, end: null, reading: true, message: null });
    h.controller.loadMore(null, T1);
    expect(h.lists).toEqual([{ type: "artifact_list", limit: 100, threadId: "t-1" }]);
    await h.page(0, [record("d", 40), record("b", 20)], "c1");
    expect(h.view()).toMatchObject({ status: "ready", hasMore: true, reading: false });
    expect(h.lists).toHaveLength(1);
    h.controller.loadMore(null, T1);
    h.controller.loadMore(null, T1);
    expect(h.view().reading).toBe(true);
    expect(h.lists.slice(1)).toEqual([{ type: "artifact_list", limit: 100, threadId: "t-1", cursor: "c1" }]);
    await h.page(1, [record("a", 10)]);
    expect(h.view()).toMatchObject({ status: "ready", hasMore: false, reading: false, message: null });
    expect(h.ids()).toEqual(["d", "b", "a"]);
    h.controller.loadMore(null, T1);
    expect(h.lists).toHaveLength(2);
  });

  it("shares the machine's subscription with record and list holds, and one window between its views", async () => {
    const h = harness();
    const releases = [
      h.controller.useRecord(null, "a", () => {}),
      h.controller.useWindow(null, T1, () => {}),
      h.controller.useWindow(null, threadArtifactSource("t-1"), () => {}),
      h.controller.useWindow(null, threadArtifactSource("t-2"), () => {}),
      h.controller.use(null),
    ];
    expect(h.count("subscribe_artifacts")).toBe(1);
    expect(h.reads).toEqual(["artifact_get", "artifact_list", "artifact_list", "artifact_list"]);
    expect(h.lists.map((l) => l.threadId)).toEqual(["t-1", "t-2", undefined]);
    for (const release of releases) { expect(h.count("unsubscribe")).toBe(0); release(); }
    expect(h.count("unsubscribe")).toBe(1);
  });

  it("names the machine on its reads and publishes nothing on the list feed", async () => {
    const h = harness();
    h.controller.useWindow(REMOTE, T1, () => {});
    expect(h.lists).toEqual([{ type: "artifact_list", limit: 100, threadId: "t-1", machine: REMOTE }]);
    const published = h.publishes();
    await h.page(0, [record("a", 1)]);
    expect(h.controller.window(REMOTE, T1).artifacts).toHaveLength(1);
    expect(h.controller.window(null, T1)).toBe(EMPTY_ARTIFACT_WINDOW);
    expect(h.publishes()).toBe(published);
    expect(h.controller.current.scopes).toEqual({});
  });

  it("patches a loaded record, and drops one that was deleted or no longer matches", async () => {
    const h = await paged();
    h.live(record("b", 20, { updatedAtMs: 50, title: "B2" }));
    expect(h.view().artifacts.map((a) => a.title)).toEqual(["d", "B2"]);
    // An older record never replaces a newer one, and what no view can see changes nothing.
    const before = h.view();
    const changes = h.changes();
    h.live(record("b", 20, { updatedAtMs: 30, title: "old" }));
    h.live(record("x", 99, { threadId: "t-2" }));
    h.live(record("x", 99, { threadId: "t-2" }), true);
    expect(h.view()).toBe(before);
    expect(h.changes()).toBe(changes);
    h.live(record("b", 20, { updatedAtMs: 60, threadId: "t-2" }));
    expect(h.ids()).toEqual(["d"]);
    h.live(record("d", 40), true);
    expect(h.view()).toMatchObject({ status: "ready", artifacts: [], hasMore: true });
  });

  it("inserts a new record only inside the loaded range until the window is complete", async () => {
    const h = await paged();
    h.live(record("e", 50));
    h.live(record("c", 30));
    h.live(record("a", 10));
    expect(h.ids()).toEqual(["e", "d", "c", "b"]);
    // The range ends where the page ended, also once its last row is gone.
    h.live(record("b", 20), true);
    h.live(record("b2", 25));
    expect(h.ids()).toEqual(["e", "d", "c", "b2"]);
    h.controller.loadMore(null, T1);
    await h.page(1, [record("c", 30), record("a", 10)]);
    expect(h.ids()).toEqual(["e", "d", "c", "b2", "a"]);
    h.live(record("0", 1));
    expect(h.ids()).toEqual(["e", "d", "c", "b2", "a", "0"]);
  });

  it("moves a record whose place in the source's order changed", async () => {
    const byTitle: ArtifactPageSource = { ...T1, key: "title", compare: (a, b) => (a.title < b.title ? -1 : a.title > b.title ? 1 : 0) };
    const h = harness();
    h.controller.useWindow(null, byTitle, () => {});
    await h.page(0, [record("a", 1), record("b", 2), record("c", 3)], "c1");
    h.live(record("c", 3, { updatedAtMs: 9, title: "0" }));
    expect(h.view(byTitle).artifacts.map((a) => a.artifactId)).toEqual(["c", "a", "b"]);
  });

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

  it("never shows fewer rows than before while it reads back after a reconnect", async () => {
    const h = harness();
    h.controller.useWindow(null, T1, () => {});
    const all = Array.from({ length: 12 }, (_, i) => record("r" + String(i).padStart(2, "0"), 100 - i));
    for (let page = 0; page < 3; page += 1) { await h.page(page, all.slice(page * 4, page * 4 + 4), "c" + String(page)); if (page < 2) h.controller.loadMore(null, T1); }
    h.controller.onClosed();
    h.controller.onOpen();
    for (let page = 0; page < 3; page += 1) {
      await h.page(3 + page, all.slice(page * 4, page * 4 + 4), "d" + String(page));
      expect(h.ids()).toEqual(all.map((a) => a.artifactId));
      expect(h.view().end?.artifactId).toBe("r11");
    }
    expect(h.lists).toHaveLength(6);
  });

  it("names the end of the loaded range, also when a loaded record moved past it", async () => {
    const h = await paged();
    expect(h.view().end?.artifactId).toBe("b");
    const byTitle: ArtifactPageSource = { ...T1, key: "title", compare: (a, b) => (a.title < b.title ? -1 : a.title > b.title ? 1 : 0) };
    h.controller.useWindow(null, byTitle, () => {});
    await h.page(1, [record("a", 1), record("m", 2)], "c1");
    h.live(record("a", 1, { updatedAtMs: 9, title: "z" }));
    expect(h.view(byTitle).artifacts.map((a) => a.title)).toEqual(["m", "z"]);
    expect(h.view(byTitle).end?.title).toBe("m");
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

  it("says why the first page failed, and loadMore or the next view reads it again", async () => {
    const h = harness();
    h.controller.useWindow(null, T1, () => {});
    await h.fail(0, "No answer");
    expect(h.view()).toEqual({ status: "unavailable", artifacts: [], hasMore: false, end: null, reading: false, message: "No answer", reason: "timeout" });
    h.controller.loadMore(null, T1);
    expect(h.view()).toMatchObject({ status: "loading", reading: true, message: null });
    await h.fail(1, "Still none");
    h.controller.useWindow(null, T1, () => {});
    expect(h.lists[2]).toEqual({ type: "artifact_list", limit: 100, threadId: "t-1" });
    await h.page(2, []);
    expect(h.view()).toEqual({ status: "ready", artifacts: [], hasMore: false, end: null, reading: false, message: null });
  });

  it("keeps the rows when a later page fails, and loadMore asks for that page again", async () => {
    const h = await paged();
    h.controller.loadMore(null, T1);
    await h.fail(1, "No answer");
    expect(h.view()).toMatchObject({ status: "ready", hasMore: true, reading: false, message: "No answer" });
    expect(h.ids()).toEqual(["d", "b"]);
    expect(h.lists).toHaveLength(2);
    h.controller.loadMore(null, T1);
    expect(h.lists[2]).toMatchObject({ cursor: "c1" });
    await h.page(2, [record("a", 10)]);
    expect(h.view()).toMatchObject({ hasMore: false, message: null });
    expect(h.ids()).toEqual(["d", "b", "a"]);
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

  it("is unavailable where the host does not serve the machine, or the machine refuses", async () => {
    const h = harness({ artifacts: true });
    h.controller.useWindow(REMOTE, T1, () => {});
    expect(h.controller.window(REMOTE, T1)).toMatchObject({ status: "unavailable", message: null, reading: false });
    h.controller.loadMore(REMOTE, T1);
    expect(h.lists).toEqual([]);
    h.setStatus({ artifacts: true, remoteArtifacts: true });
    await h.page(0, [record("a", 1)]);
    h.error("unavailable", "Mac Studio is offline");
    expect(h.controller.window(REMOTE, T1)).toMatchObject({ status: "unavailable", message: "Mac Studio is offline", artifacts: [{ artifactId: "a" }] });
    const other = threadArtifactSource("t-2");
    h.controller.useWindow(REMOTE, other, () => {});
    expect(h.controller.window(REMOTE, other)).toMatchObject({ status: "unavailable", message: "Mac Studio is offline" });
    expect(h.lists).toHaveLength(1);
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
