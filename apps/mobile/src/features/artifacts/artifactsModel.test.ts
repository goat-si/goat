import { describe, expect, it } from "vite-plus/test";

import { createMemoryKvBackend } from "../../persistence/hot-shell-store";
import {
  ARTIFACT_CACHE_MAX_DETAILS,
  ARTIFACT_CACHE_MAX_TEXT_BYTES,
  ARTIFACT_CACHE_MAX_TEXTS,
  ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES,
  createArtifactCache,
} from "./artifactsCache";
import type { ArtifactDetail, ArtifactRecord, ArtifactVersionRecord } from "./artifactsModel";
import {
  ARTIFACT_MAX_PINNED_VERSIONS,
  artifactSource,
  groupArtifacts,
  pinToggle,
  sandboxDocument,
  selectVersion,
  viewerFor,
} from "./artifactsModel";

const record = (id: string, title: string, updatedAtMs: number): ArtifactRecord => ({
  artifactId: id,
  title,
  kind: "markdown",
  latestVersion: 1,
  latestVersionId: "artv_" + id,
  updatedAtMs,
  createdAtMs: 1,
});

const version = (n: number, pinned = false): ArtifactVersionRecord => ({
  artifactId: "art_a",
  version: n,
  versionId: "artv_" + n,
  contentSha256: "sha" + n,
  rawBytes: 10,
  pinned,
  change: n === 1 ? "create" : "patch",
  createdAtMs: n,
});

describe("artifact list grouping", () => {
  it("puts artifacts with a pinned version first and the rest newest first, filtered by title", () => {
    const list = [record("a", "Alpha plan", 1), record("b", "Beta chart", 3), record("c", "Gamma", 2)];
    const groups = groupArtifacts(list, new Set(["c"]), "");
    expect(groups.pinned.map((r) => r.artifactId)).toEqual(["c"]);
    expect(groups.recent.map((r) => r.artifactId)).toEqual(["b", "a"]);
    const filtered = groupArtifacts(list, new Set(["c"]), "  PLAN ");
    expect(filtered.pinned).toEqual([]);
    expect(filtered.recent.map((r) => r.artifactId)).toEqual(["a"]);
  });

  it("combines the kind filter with title search and recognizes server pin counts", () => {
    const list = [record("a", "Alpha plan", 1), { ...record("b", "Alpha chart", 3), kind: "chart_json", pinnedCount: 1 }];
    const groups = groupArtifacts(list, new Set(), "alpha", "chart_json");
    expect(groups.pinned.map((r) => r.artifactId)).toEqual(["b"]);
    expect(groups.recent).toEqual([]);
  });
});

describe("version switching", () => {
  it("opens the asked version when it still exists, else the newest", () => {
    const versions = [version(3), version(2), version(1)];
    expect(selectVersion(versions, 2)?.version).toBe(2);
    expect(selectVersion(versions, 9)?.version).toBe(3);
    expect(selectVersion(versions, null)?.version).toBe(3);
    expect(selectVersion([], null)).toBeNull();
  });
});

describe("pin control", () => {
  it("pins and unpins while connected and refuses a 26th pin", () => {
    const some = [version(2), version(1, true)];
    expect(pinToggle(some, 2, true)).toEqual({ action: "pin", disabled: false });
    expect(pinToggle(some, 1, true)).toEqual({ action: "unpin", disabled: false });
    const full = Array.from({ length: ARTIFACT_MAX_PINNED_VERSIONS + 1 }, (_, i) =>
      version(i + 1, i < ARTIFACT_MAX_PINNED_VERSIONS),
    );
    expect(pinToggle(full, ARTIFACT_MAX_PINNED_VERSIONS + 1, true)).toEqual({
      action: "pin",
      disabled: true,
      reason: "limit",
    });
    // A pinned one can still be unpinned at the cap.
    expect(pinToggle(full, 1, true)).toEqual({ action: "unpin", disabled: false });
  });

  it("is disabled offline", () => {
    expect(pinToggle([version(1, true)], 1, false)).toEqual({ action: "unpin", disabled: true, reason: "offline" });
    expect(pinToggle([version(1)], 1, false)).toEqual({ action: "pin", disabled: true, reason: "offline" });
  });
});

describe("source badge", () => {
  it("never calls cached text live", () => {
    expect(artifactSource(true, true, null)).toEqual({ kind: "live" });
    expect(artifactSource(true, false, { savedAtMs: 5 })).toEqual({ kind: "cached", savedAtMs: 5 });
    expect(artifactSource(false, true, { savedAtMs: 5 })).toEqual({ kind: "cached", savedAtMs: 5 });
    expect(artifactSource(false, false, null)).toEqual({ kind: "unavailable" });
  });
});

describe("viewer choice", () => {
  it("sends html and svg to the sandbox, charts to the native chart and the rest to text", () => {
    expect(viewerFor("html")).toBe("sandboxed_html");
    expect(viewerFor("svg")).toBe("sandboxed_html");
    expect(viewerFor("chart_json")).toBe("chart");
    expect(viewerFor("markdown")).toBe("markdown");
    expect(viewerFor("mermaid")).toBe("source");
    expect(viewerFor("code")).toBe("source");
    expect(viewerFor("react")).toBe("source");
    expect(sandboxDocument("svg", "<svg/>")).toContain("<body");
    expect(sandboxDocument("html", "<p>x</p>")).toBe("<p>x</p>");
  });
});

describe("offline cache", () => {
  const detail = (pinned: boolean): ArtifactDetail => ({
    artifact: record("art_a", "A", 1),
    versions: [version(1, pinned)],
  });

  it("keeps list, versions and texts per machine and knows which artifacts are pinned", () => {
    const kv = createMemoryKvBackend();
    const cache = createArtifactCache(kv, "env-1");
    const other = createArtifactCache(kv, "env-2");
    cache.writeList([record("art_a", "A", 1)], 100);
    cache.writeDetail(detail(true), 100);
    cache.writeText("art_a", "artv_1", "sha1", "hello", 100);
    expect(cache.readList()).toEqual({ value: [record("art_a", "A", 1)], savedAtMs: 100 });
    expect(cache.readText("art_a", "artv_1", "sha1")).toEqual({ value: "hello", savedAtMs: 100 });
    // Another hash of the same version id is a different text.
    expect(cache.readText("art_a", "artv_1", "sha2")).toBeNull();
    expect(cache.pinnedIds([record("art_a", "A", 1)])).toEqual(new Set(["art_a"]));
    expect(other.readList()).toBeNull();
    cache.writeDetail(detail(false), 101);
    expect(cache.pinnedIds([record("art_a", "A", 1)])).toEqual(new Set());
  });

  it("evicts a deleted detail opened directly without a list, and fences a late write", () => {
    const kv = createMemoryKvBackend();
    const cache = createArtifactCache(kv, "env");
    cache.writeDetail(detail(true), 100);
    cache.writeText("art_a", "artv_1", "sha1", "private", 100);
    cache.remove("art_a");
    expect(cache.readDetail("art_a")).toBeNull();
    expect(cache.readText("art_a", "artv_1", "sha1")).toBeNull();
    cache.clear();
    cache.writeDetail(detail(true), 101);
    expect(createArtifactCache(kv, "env").readDetail("art_a")).toBeNull();
  });

  it("evicts the least recently cached texts past the cap", () => {
    const kv = createMemoryKvBackend();
    const cache = createArtifactCache(kv, "env");
    for (let i = 0; i <= ARTIFACT_CACHE_MAX_TEXTS; i++) cache.writeText("art_a", "artv_" + i, "sha", "t" + i, i);
    expect(cache.readText("art_a", "artv_0", "sha")).toBeNull();
    expect(cache.readText("art_a", "artv_1", "sha")?.value).toBe("t1");
    expect(cache.readText("art_a", "artv_" + ARTIFACT_CACHE_MAX_TEXTS, "sha")?.value).toBe("t" + ARTIFACT_CACHE_MAX_TEXTS);
  });

  it("drops the cached versions and texts of an artifact the machine no longer lists", () => {
    const kv = createMemoryKvBackend();
    const cache = createArtifactCache(kv, "env");
    const other = createArtifactCache(kv, "env-2");
    const detailOf = (id: string): ArtifactDetail => ({ artifact: record(id, id, 1), versions: [version(1, true)] });
    cache.writeList([record("art_a", "A", 1), record("art_b", "B", 1)], 100);
    for (const id of ["art_a", "art_b"]) {
      cache.writeDetail(detailOf(id), 100);
      cache.writeText(id, "artv_1", "sha1", "text of " + id, 100);
    }
    other.writeList([record("art_a", "A", 1)], 100);
    other.writeDetail(detailOf("art_a"), 100);

    // art_a was deleted on the machine: the next live list leaves it out.
    cache.writeList([record("art_b", "B", 1)], 200, { complete: true });
    expect(cache.readDetail("art_a")).toBeNull();
    expect(cache.readText("art_a", "artv_1", "sha1")).toBeNull();
    expect(cache.readDetail("art_b")?.value).toEqual(detailOf("art_b"));
    expect(cache.readText("art_b", "artv_1", "sha1")?.value).toBe("text of art_b");
    expect(cache.pinnedIds([record("art_b", "B", 1)])).toEqual(new Set(["art_b"]));
    // Another machine's copies are its own.
    expect(other.readDetail("art_a")?.value).toEqual(detailOf("art_a"));
    // The freed text slot is not counted against the cap any more.
    for (let i = 2; i <= ARTIFACT_CACHE_MAX_TEXTS; i++) cache.writeText("art_b", "artv_" + i, "sha", "t" + i, 300 + i);
    expect(cache.readText("art_b", "artv_1", "sha1")?.value).toBe("text of art_b");
  });

  it("keeps every cached copy when the list read stopped before the last page", () => {
    const kv = createMemoryKvBackend();
    const cache = createArtifactCache(kv, "env");
    const detailOf = (id: string): ArtifactDetail => ({ artifact: record(id, id, 1), versions: [version(1)] });
    cache.writeList([record("art_a", "A", 1), record("art_b", "B", 1)], 100, { complete: true });
    cache.writeDetail(detailOf("art_a"), 100);
    cache.writeText("art_a", "artv_1", "sha1", "text of art_a", 100);
    // A list cut at the page cap leaves out artifacts that still exist on the machine.
    cache.writeList([record("art_b", "B", 1)], 200, { complete: false });
    // They stay listed offline (after what the read returned), so their copies stay reachable and prunable.
    expect(cache.readList()?.value).toEqual([record("art_b", "B", 1), record("art_a", "A", 1)]);
    expect(cache.readDetail("art_a")?.value).toEqual(detailOf("art_a"));
    expect(cache.readText("art_a", "artv_1", "sha1")?.value).toBe("text of art_a");
    // A later complete read that still leaves art_a out removes its copies.
    cache.writeList([record("art_b", "B", 1)], 300, { complete: true });
    expect(cache.readList()?.value).toEqual([record("art_b", "B", 1)]);
    expect(cache.readDetail("art_a")).toBeNull();
    expect(cache.readText("art_a", "artv_1", "sha1")).toBeNull();
  });

  it("survives a store that throws", () => {
    const broken = {
      getStringSync: () => {
        throw new Error("io");
      },
      setStringSync: () => {
        throw new Error("io");
      },
      deleteKeySync: () => undefined,
      clearAllSync: () => undefined,
    };
    const cache = createArtifactCache(broken, "env");
    expect(() => cache.writeList([], 1)).not.toThrow();
    expect(cache.readList()).toBeNull();
  });
});


describe("list paging", () => {
  it("reads every page with the host's page size and stops at the last one", async () => {
    const { Effect } = await import("effect");
    const { ARTIFACT_LIST_MAX_PAGES, readAllArtifactPages } = await import("./artifactsModel");
    const asked: Array<string | null> = [];
    const pages: Record<string, { artifacts: ArtifactRecord[]; nextCursor?: string }> = {
      first: { artifacts: [record("a", "A", 1)], nextCursor: "c1" },
      c1: { artifacts: [record("b", "B", 1)], nextCursor: "c2" },
      c2: { artifacts: [record("c", "C", 1)] },
    };
    const { records: all, complete } = await Effect.runPromise(
      readAllArtifactPages((cursor) => {
        asked.push(cursor);
        return Effect.succeed(pages[cursor ?? "first"]);
      }),
    );
    expect(all.map((r) => r.artifactId)).toEqual(["a", "b", "c"]);
    expect(complete).toBe(true);
    expect(asked).toEqual([null, "c1", "c2"]);
    // A host that never ends the list is read at most the store's 2,000 artifacts deep.
    let calls = 0;
    const capped = await Effect.runPromise(
      readAllArtifactPages(() => {
        calls++;
        return Effect.succeed({ artifacts: [], nextCursor: "again" });
      }),
    );
    expect(calls).toBe(ARTIFACT_LIST_MAX_PAGES);
    expect(capped.complete).toBe(false);
  });
});

describe("malformed list answers", () => {
  it("fails instead of showing an empty live list", async () => {
    const { Effect, Exit } = await import("effect");
    const { readAllArtifactPages } = await import("./artifactsModel");
    for (const answer of [null, {}, { artifacts: "x" }, "nope"]) {
      const exit = await Effect.runPromiseExit(readAllArtifactPages(() => Effect.succeed(answer)));
      expect(Exit.isFailure(exit)).toBe(true);
    }
  });
});

describe("offline cache byte budget", () => {
  it("keeps one machine's texts under the total byte budget, newest kept", () => {
    const kv = createMemoryKvBackend();
    const cache = createArtifactCache(kv, "env");
    const big = "b".repeat(300 * 1024);
    for (let i = 0; i < 5; i++) cache.writeText("art_a", "artv_" + i, "sha", big + i, i);
    // Five 300 KiB texts do not fit 1 MiB: the oldest two went.
    expect(cache.readText("art_a", "artv_0", "sha")).toBeNull();
    expect(cache.readText("art_a", "artv_1", "sha")).toBeNull();
    for (const i of [2, 3, 4]) expect(cache.readText("art_a", "artv_" + i, "sha")?.value).toBe(big + i);
    let stored = 0;
    for (let i = 0; i < 5; i++) stored += kv.getStringSync("artifacts:v1:env:text:art_a:artv_" + i + ":sha")?.length ?? 0;
    expect(stored).toBeLessThanOrEqual(1024 * 1024);
    expect(ARTIFACT_CACHE_MAX_TOTAL_TEXT_BYTES).toBe(1024 * 1024);
  });

  it("does not cache a text past the per-text limit", () => {
    const cache = createArtifactCache(createMemoryKvBackend(), "env");
    cache.writeText("art_a", "artv_1", "sha", "x".repeat(ARTIFACT_CACHE_MAX_TEXT_BYTES + 1), 1);
    expect(cache.readText("art_a", "artv_1", "sha")).toBeNull();
  });

  it("counts texts from an index without sizes at the largest size", () => {
    const kv = createMemoryKvBackend();
    // An older version wrote the index without sizes.
    const oldKeys = ["artv_old1", "artv_old2"].map((id) => "artifacts:v1:env:text:art_a:" + id + ":sha");
    for (const key of oldKeys) kv.setStringSync(key, JSON.stringify({ value: "old", savedAtMs: 1 }));
    kv.setStringSync("artifacts:v1:env:text-index", JSON.stringify({ keys: oldKeys }));
    const cache = createArtifactCache(kv, "env");
    cache.writeText("art_a", "artv_new", "sha", "n".repeat(1024), 2);
    expect(cache.readText("art_a", "artv_new", "sha")).not.toBeNull();
    // Counted at 512 KiB each, two old texts and the new one are over the 1 MiB budget.
    expect(cache.readText("art_a", "artv_old1", "sha")).toBeNull();
    expect(cache.readText("art_a", "artv_old2", "sha")?.value).toBe("old");
  });

  it("keeps sizes when an artifact's copies are removed", () => {
    const kv = createMemoryKvBackend();
    const cache = createArtifactCache(kv, "env");
    cache.writeText("art_a", "artv_1", "sha", "a", 1);
    cache.writeText("art_b", "artv_1", "sha", "b", 2);
    cache.remove("art_a");
    const index = JSON.parse(kv.getStringSync("artifacts:v1:env:text-index") ?? "{}");
    expect(index.keys).toEqual(["artifacts:v1:env:text:art_b:artv_1:sha"]);
    expect(index.sizes).toEqual([JSON.stringify({ value: "b", savedAtMs: 2 }).length]);
  });

  it("keeps the most recently written details of a machine", () => {
    const kv = createMemoryKvBackend();
    const cache = createArtifactCache(kv, "env");
    const detailOf = (id: string): ArtifactDetail => ({ artifact: record(id, id, 1), versions: [version(1)] });
    for (let i = 0; i <= ARTIFACT_CACHE_MAX_DETAILS; i++) cache.writeDetail(detailOf("art_" + i), i);
    expect(cache.readDetail("art_0")).toBeNull();
    expect(cache.readDetail("art_1")?.value).toEqual(detailOf("art_1"));
    // Writing art_1 again makes art_2 the oldest.
    cache.writeDetail(detailOf("art_1"), 100);
    cache.writeDetail(detailOf("art_new"), 101);
    expect(cache.readDetail("art_1")).not.toBeNull();
    expect(cache.readDetail("art_2")).toBeNull();
    expect(JSON.parse(kv.getStringSync("artifacts:v1:env:details") ?? "[]")).toHaveLength(ARTIFACT_CACHE_MAX_DETAILS);
  });

  it("measures Korean texts in UTF-8 bytes", () => {
    const kv = createMemoryKvBackend();
    const cache = createArtifactCache(kv, "env");
    // 200,000 three-byte characters are 600,000 bytes: past the 512 KiB per-text limit.
    cache.writeText("art_a", "artv_big", "sha", "가".repeat(200_000), 1);
    expect(cache.readText("art_a", "artv_big", "sha")).toBeNull();
    // Three texts of 360,000 bytes each are past the 1 MiB machine budget: the oldest goes.
    for (let i = 0; i < 3; i++) cache.writeText("art_a", "artv_" + i, "sha", "나".repeat(120_000), i);
    expect(cache.readText("art_a", "artv_0", "sha")).toBeNull();
    expect(cache.readText("art_a", "artv_2", "sha")).not.toBeNull();
  });

  it("measures the stored text, so escaping cannot push it past the budget", () => {
    const kv = createMemoryKvBackend();
    const cache = createArtifactCache(kv, "env");
    // 500,000 newlines are 500,000 bytes of text but about 1 MB once escaped for storage.
    cache.writeText("art_a", "artv_lines", "sha", "\n".repeat(500_000), 1);
    expect(cache.readText("art_a", "artv_lines", "sha")).toBeNull();
  });
});
