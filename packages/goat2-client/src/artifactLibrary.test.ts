// The artifact library through ArtifactsFeedController: filtered pages (artifact_query), counts (artifact_facets) and
// the host's rules for what belongs to a view and in which order.
import { describe, expect, it } from "vitest";
import type { ArtifactRecord, ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { ARTIFACT_FACETS_DELAY_MS } from "./artifactFacets.ts";
import { browseArtifacts, libraryFilterKey, libraryMatch, libraryOrder, librarySource, type ArtifactLibraryFilter } from "./artifactLibrary.ts";
import { ArtifactsFeedController, servesArtifactLibrary, type HostStatusFeedEvent } from "./artifactsFeed.ts";
import type { HostStatusFrame } from "./remoteCaps.ts";
import type { CommandResult } from "./wire.ts";

const REMOTE = { nodeId: "studio-node", name: "Mac Studio" };

function record(id: string, over: Partial<ArtifactRecord> = {}): ArtifactRecord {
  return {
    artifactId: id, title: id, kind: "html", status: "active", latestVersion: 1, latestVersionId: "v-" + id, purpose: "other",
    capabilities: { ai: false, storage: false, offlineSnapshot: false, share: false }, origin: "local", createdAtMs: 1, updatedAtMs: 1, ...over,
  };
}

function harness(status: Record<string, unknown> = { artifacts: true, artifactLibrary: true, remoteArtifacts: true, remoteArtifactLibrary: true }) {
  const sent: ClientFrame[] = [];
  const reads: Array<{ readonly frame: Record<string, unknown>; readonly answer: (result: CommandResult) => void }> = [];
  let statusCb: ((s: HostStatusFrame | null, e: HostStatusFeedEvent) => void) | null = null;
  let n = 0;
  const timers = new Set<{ readonly run: () => void; readonly ms: number }>();
  const controller = new ArtifactsFeedController(
    (f) => sent.push(f),
    (p) => p + "-" + String(++n),
    { watch: (cb) => { statusCb = cb; return () => { statusCb = null; }; } },
    (frame) => new Promise((resolve) => { reads.push({ frame: frame as unknown as Record<string, unknown>, answer: resolve }); }),
    { setTimeout: (run, ms) => { const timer = { run, ms }; timers.add(timer); return timer; }, clearTimeout: (timer) => { timers.delete(timer as never); } },
  );
  controller.watch(() => {});
  controller.onOpen();
  statusCb!({ type: "host_status", subId: "s", ...status } as unknown as HostStatusFrame, "status");
  const of = (type: string) => reads.filter((r) => r.frame.type === type);
  const settle = async (type: string, nth: number, result: Record<string, unknown>) => {
    of(type)[nth]!.answer({ type: "command_result", reqId: "r", ...result } as unknown as CommandResult);
    for (let i = 0; i < 4; i += 1) await Promise.resolve();
  };
  const subId = () => (sent.filter((f) => f.type === "subscribe_artifacts").at(-1) as { subId: string }).subId;
  return {
    controller, sent,
    /** Runs the timers now waiting, and says after how long each would have. */
    elapse: () => { const due = [...timers]; timers.clear(); for (const timer of due) timer.run(); return due.map((timer) => timer.ms); },
    asked: (type: string) => of(type).map((r) => r.frame),
    page: (nth: number, items: ArtifactRecord[], nextCursor?: string) => settle("artifact_query", nth, { ok: true, value: { artifactQuery: { items, revision: 1, ...(nextCursor ? { nextCursor } : {}) } } }),
    count: (nth: number, total: number) => settle("artifact_facets", nth, { ok: true, value: { artifactFacets: { total, byView: [], byKind: [], byPurpose: [], byProject: [], revision: 1 } } }),
    fail: (type: string, nth: number, reason: string) => settle(type, nth, { ok: false, error: { code: "unavailable", reason, message: "No", retryable: true } }),
    live: (artifact: ArtifactRecord, deleted = false) => controller.onFrame({ type: "artifact_updated", subId: subId(), artifact, ...(deleted ? { deleted: true } : {}) } as unknown as HostFrame),
    resync: () => controller.onFrame({ type: "error", subId: subId(), code: "artifacts_resync", message: "" } as unknown as HostFrame),
  };
}

const ids = (artifacts: readonly ArtifactRecord[]) => artifacts.map((a) => a.artifactId);

describe("artifact library pages", () => {
  it("asks artifact_query for one page of the filter, and for the next one with its cursor", async () => {
    const h = harness();
    const source = librarySource({ view: "starred", query: "  release Plan ", kind: "html" });
    h.controller.useWindow(REMOTE, source, () => {});
    expect(h.asked("artifact_query")).toEqual([{ type: "artifact_query", view: "starred", query: "release Plan", kind: "html", sort: "updated", limit: 40, machine: REMOTE }]);
    await h.page(0, [record("a", { title: "Release plan", starred: true })], "c1");
    h.controller.loadMore(REMOTE, source);
    expect(h.asked("artifact_query")[1]).toMatchObject({ view: "starred", cursor: "c1" });
    expect(h.asked("artifact_list")).toEqual([]);
  });

  it("follows a live change by the view's rule: in when starred, out when archived", async () => {
    const h = harness();
    const source = librarySource({ view: "starred" });
    h.controller.useWindow(null, source, () => {});
    await h.page(0, [record("a", { starred: true, updatedAtMs: 5 })]);
    h.live(record("b", { updatedAtMs: 9 }));
    expect(ids(h.controller.window(null, source).artifacts)).toEqual(["a"]);
    h.live(record("b", { starred: true, updatedAtMs: 9 }));
    expect(ids(h.controller.window(null, source).artifacts)).toEqual(["b", "a"]);
    h.live(record("b", { starred: true, updatedAtMs: 9, archivedAtMs: 10 }));
    expect(ids(h.controller.window(null, source).artifacts)).toEqual(["a"]);
  });

  it("shows what the host chose for a page even where its title rule and this one differ", async () => {
    const h = harness();
    const source = librarySource({ query: "plan" });
    h.controller.useWindow(null, source, () => {});
    await h.page(0, [record("a", { title: "Something the host matched" })]);
    expect(ids(h.controller.window(null, source).artifacts)).toEqual(["a"]);
  });

  it("names why a page failed, and reads only the first page again after a resync", async () => {
    const h = harness();
    const source = librarySource({});
    h.controller.useWindow(REMOTE, source, () => {});
    await h.fail("artifact_query", 0, "remote_outdated");
    expect(h.controller.window(REMOTE, source)).toMatchObject({ status: "unavailable", reason: "remote_outdated" });
    h.controller.loadMore(REMOTE, source);
    await h.page(1, [record("a")], "c1");
    expect(h.controller.window(REMOTE, source).reason).toBeUndefined();
    h.controller.loadMore(REMOTE, source);
    await h.page(2, [record("b", { updatedAtMs: 0 })], "c2");
    h.resync();
    expect(h.asked("artifact_query").map((f) => f.cursor)).toEqual([undefined, undefined, "c1", undefined]);
  });
});

describe("a search in contents", () => {
  const source = librarySource({ query: "budget", in: "content" });

  it("asks the host for contents only with words to look for, and apart from the same words in titles", () => {
    expect(source.request(null, null)).toMatchObject({ query: "budget", in: "content" });
    expect(librarySource({ query: " ", in: "content" }).request(null, null)).not.toHaveProperty("in");
    expect(libraryFilterKey({ query: "budget", in: "content" })).not.toBe(libraryFilterKey({ query: "budget" }));
    expect(libraryFilterKey({ query: "", in: "content" })).toBe(libraryFilterKey({}));
  });

  it("keeps what the host listed while the rest of the filter fits, and adds nothing the host did not list", async () => {
    const h = harness();
    h.controller.useWindow(null, source, () => {});
    await h.page(0, [record("listed", { title: "Notes", updatedAtMs: 5 })]);
    const shown = () => h.controller.window(null, source).artifacts.map((a) => a.title);
    h.live(record("new", { title: "budget", updatedAtMs: 9 }));
    expect(shown()).toEqual(["Notes"]);
    h.live(record("listed", { title: "Renamed", updatedAtMs: 6 }));
    expect(shown()).toEqual(["Renamed"]);
    h.live(record("listed", { title: "Renamed", updatedAtMs: 6, archivedAtMs: 7 }));
    expect(shown()).toEqual([]);
    // Undoing the archive.
    h.live(record("listed", { title: "Renamed", updatedAtMs: 6 }));
    expect(shown()).toEqual(["Renamed"]);
    h.live(record("listed", { updatedAtMs: 6 }), true);
    h.live(record("listed", { updatedAtMs: 8 }));
    expect(shown()).toEqual([]);
  });
});

describe("a machine that cannot answer", () => {
  it("is remembered as too old until it is tried again or its feed starts anew", async () => {
    const h = harness();
    h.controller.useWindow(REMOTE, librarySource({}), () => {});
    const serves = () => servesArtifactLibrary(h.controller.current, REMOTE);
    await h.fail("artifact_query", 0, "remote_outdated");
    expect([serves(), servesArtifactLibrary(h.controller.current, null)]).toEqual([false, true]);
    h.controller.retry(REMOTE);
    expect(serves()).toBe(true);
    await h.fail("artifact_query", 1, "remote_outdated");
    h.resync();
    expect(serves()).toBe(true);
  });

  it("is asked for a few counts at once, and again for those it was too busy for", async () => {
    const h = harness();
    const filters = Array.from({ length: 7 }, (_, i): ArtifactLibraryFilter => ({ projectId: "p" + String(i) }));
    for (const filter of filters) h.controller.useFacets(null, filter, () => {});
    expect(h.asked("artifact_facets")).toHaveLength(4);
    await h.fail("artifact_facets", 0, "busy");
    expect(h.asked("artifact_facets")).toHaveLength(5);
    for (let nth = 1; nth < 7; nth += 1) await h.count(nth, nth);
    expect(h.controller.facets(null, filters[0]!).status).toBe("loading");
    expect(h.elapse()).toEqual([ARTIFACT_FACETS_DELAY_MS]);
    expect(h.asked("artifact_facets").slice(7)).toEqual([{ type: "artifact_facets", projectId: "p0" }]);
    await h.count(7, 9);
    expect(h.controller.facets(null, filters[0]!).facets?.total).toBe(9);
  });
});

describe("counts while artifacts keep changing", () => {
  it("finishes the round on its way and takes its answers before it counts again", async () => {
    const h = harness();
    const filters = Array.from({ length: 6 }, (_, i): ArtifactLibraryFilter => ({ projectId: "p" + String(i) }));
    for (const filter of filters) h.controller.useFacets(null, filter, () => {});
    for (let nth = 0; nth < 6; nth += 1) {
      h.live(record("n" + String(nth)));
      h.elapse();
      await h.count(nth, nth + 1);
    }
    expect(h.asked("artifact_facets")).toHaveLength(6);
    expect(filters.map((filter) => h.controller.facets(null, filter).facets?.total)).toEqual([1, 2, 3, 4, 5, 6]);
    expect(h.elapse()).toEqual([ARTIFACT_FACETS_DELAY_MS]);
    expect(h.asked("artifact_facets")).toHaveLength(10);
  });
});

describe("retrying a machine", () => {
  it("shows who chose a purpose even when the purpose stays the same", async () => {
    const h = harness();
    const source = librarySource({});
    h.controller.useWindow(null, source, () => {});
    await h.page(0, [record("a", { purpose: "plan", purposeSource: "rule" })]);
    h.live(record("a", { purpose: "plan", purposeSource: "person" }));
    expect(h.controller.window(null, source).artifacts[0]?.purposeSource).toBe("person");
  });

  it("reads the held pages and counts again when no view lists the machine", () => {
    const h = harness();
    h.controller.useWindow(null, librarySource({}), () => {});
    h.controller.useFacets(null, {}, () => {});
    h.controller.retry(null);
    expect([h.asked("artifact_query").length, h.asked("artifact_facets").length, h.asked("artifact_list").length]).toEqual([2, 2, 0]);
  });
});

describe("artifact library counts", () => {
  it("reads each filter once for all its views, and once more after a burst of changes", async () => {
    const h = harness();
    const filter: ArtifactLibraryFilter = { kind: "html" };
    let changes = 0;
    const releases = [h.controller.useFacets(null, filter, () => { changes += 1; }), h.controller.useFacets(null, { kind: "html", query: " " }, () => {})];
    expect(h.asked("artifact_facets")).toEqual([{ type: "artifact_facets", kind: "html" }]);
    await h.count(0, 3);
    expect(h.controller.facets(null, filter)).toMatchObject({ status: "ready", facets: { total: 3 } });
    for (let i = 0; i < 20; i += 1) h.live(record("n" + String(i)));
    expect(h.asked("artifact_facets")).toHaveLength(1);
    expect(h.elapse()).toEqual([ARTIFACT_FACETS_DELAY_MS]);
    expect(h.asked("artifact_facets")).toHaveLength(2);
    // The counts stay on screen while they are read again.
    expect(h.controller.facets(null, filter).facets?.total).toBe(3);
    await h.count(1, 23);
    expect(h.controller.facets(null, filter).facets?.total).toBe(23);
    expect(changes).toBe(2);
    h.live(record("late"));
    for (const release of releases) release();
    expect(h.elapse()).toEqual([]);
    expect(h.asked("artifact_facets")).toHaveLength(2);
    expect(h.sent.at(-1)).toMatchObject({ type: "unsubscribe" });
  });

  it("drops the answer to a read a newer one replaced, and keeps the counts when a read fails", async () => {
    const h = harness();
    h.controller.useFacets(null, {}, () => {});
    h.resync();
    await h.count(0, 1);
    expect(h.controller.facets(null, {}).status).toBe("loading");
    await h.count(1, 2);
    h.live(record("a"));
    h.elapse();
    await h.fail("artifact_facets", 2, "timeout");
    expect(h.controller.facets(null, {})).toMatchObject({ status: "unavailable", facets: { total: 2 }, message: "No" });
  });
});

describe("artifact library rules", () => {
  it("knows which machines the connected host serves the library for", () => {
    const old = harness({ artifacts: true, remoteArtifacts: true }).controller.current;
    expect([servesArtifactLibrary(old, null), servesArtifactLibrary(old, REMOTE)]).toEqual([false, false]);
    const local = harness({ artifacts: true, artifactLibrary: true, remoteArtifacts: true }).controller.current;
    expect([servesArtifactLibrary(local, null), servesArtifactLibrary(local, REMOTE)]).toEqual([true, false]);
    const both = harness().controller.current;
    expect([servesArtifactLibrary(both, null), servesArtifactLibrary(both, REMOTE)]).toEqual([true, true]);
  });

  it("finds every word of a title in any order, whatever its case, width or composition", () => {
    const found = (query: string, title: string) => libraryMatch({ query })(record("a", { title }));
    expect(found("plan release", "Release Plan v2")).toBe(true);
    expect(found("plan budget", "Release Plan v2")).toBe(false);
    expect(found("ＰＬＡＮ", "release plan")).toBe(true);
    expect(found("배포".normalize("NFD"), "재배포 계획")).toBe(true);
    expect(libraryFilterKey({ query: "b  a a" })).toBe(libraryFilterKey({ query: "A b", view: "all", kind: "" }));
  });

  it("orders titles by code point and ties by id, and each view by its own time", () => {
    const sorted = (artifacts: ArtifactRecord[], ...order: Parameters<typeof libraryOrder>) => ids(artifacts.toSorted(libraryOrder(...order)));
    // U+FF5E sorts before U+1F600 as code points and as UTF-8, and after it as UTF-16 units.
    expect(sorted([record("1", { title: "\u{1F600}" }), record("2", { title: "\uFFFD" }), record("4", { title: "a" }), record("3", { title: "A" })], "all", "title")).toEqual(["3", "4", "2", "1"]);
    const a = record("a", { updatedAtMs: 9, lastOpenedAtMs: 1, archivedAtMs: 5, createdAtMs: 2 });
    const b = record("b", { updatedAtMs: 1, lastOpenedAtMs: 9, archivedAtMs: 5, createdAtMs: 1 });
    expect(sorted([a, b], "all", "updated")).toEqual(["a", "b"]);
    expect(sorted([a, b], "opened", "updated")).toEqual(["b", "a"]);
    expect(sorted([a, b], "archived", "updated")).toEqual(["b", "a"]);
    expect(sorted([a, b], "opened", "created")).toEqual(["a", "b"]);
  });

  it("browses a plain list as the library would, each count leaving its own filter out", () => {
    const list = [
      record("a", { projectId: "p1", starred: true, updatedAtMs: 3 }),
      record("b", { projectId: "p1", kind: "code", purpose: "code", updatedAtMs: 2 }),
      record("c", { projectId: "p2", archivedAtMs: 4 }),
      record("d", { projectId: "p2", updatedAtMs: 1, lastOpenedAtMs: 8 }),
    ];
    const { artifacts, facets } = browseArtifacts(list, { kind: "html" }, "updated");
    expect(ids(artifacts)).toEqual(["a", "d"]);
    expect(facets).toMatchObject({
      total: 2,
      byView: [{ value: "all", count: 2 }, { value: "opened", count: 1 }, { value: "starred", count: 1 }, { value: "archived", count: 1 }],
      byKind: [{ value: "html", count: 2 }, { value: "code", count: 1 }],
      byPurpose: [{ value: "other", count: 2 }],
      byProject: [{ value: "p1", count: 1 }, { value: "p2", count: 1 }],
    });
  });
});
