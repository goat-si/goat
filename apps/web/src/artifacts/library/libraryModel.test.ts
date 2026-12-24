// The Artifacts page's rules: one ordered list over several machines, one set of counts, and which items are drawn.
import { describe, expect, it } from "vitest";
import type { ArtifactFacetsValue, ArtifactRecord } from "@goat2/contracts-rs";
import { holdArrivals, itemAfterKey, itemsGeometry, itemsHeight, itemsInView, scrollToItem } from "./itemsGeometry.ts";
import { machineCountFilter, machineFilter, mergeCounts, mergeLibrary, type LibraryChoice } from "./libraryModel.ts";

const A = { nodeId: "a", name: "Atlas" };
const B = { nodeId: "b", name: "Birch" };
const at = (id: string, updatedAtMs: number) => ({ artifactId: id, updatedAtMs }) as ArtifactRecord;
const newest = (a: ArtifactRecord, b: ArtifactRecord) => b.updatedAtMs - a.updatedAtMs;
const CHOICE: LibraryChoice = { view: "all", query: "", in: "title", kind: "", purpose: "", project: null, machine: "", sort: "updated" };
const facets = (over: Partial<ArtifactFacetsValue>): ArtifactFacetsValue => ({ total: 0, byView: [], byKind: [], byPurpose: [], byProject: [], revision: 1, ...over });

describe("one list over several machines", () => {
  it("shows nothing past the point where a machine may still have an earlier artifact", () => {
    const merged = mergeLibrary([
      { machine: null, artifacts: [at("l9", 9), at("l5", 5)], hasMore: true, end: at("l5", 5) },
      { machine: A, artifacts: [at("a8", 8), at("a3", 3), at("a1", 1)], hasMore: true, end: at("a1", 1) },
      { machine: B, artifacts: [at("b7", 7), at("b2", 2)], hasMore: false, end: null },
    ], newest);
    expect(merged.rows.map((row) => row.artifact.artifactId)).toEqual(["l9", "a8", "b7", "l5"]);
    expect(merged.next).toEqual([null]);
  });

  it("holds back an artifact that moved past the loaded range of its machine", () => {
    const merged = mergeLibrary([
      { machine: null, artifacts: [at("l9", 9), at("moved", 1)], hasMore: true, end: at("l5", 5) },
      { machine: A, artifacts: [at("a8", 8), at("a3", 3)], hasMore: false, end: null },
    ], newest);
    expect(merged.rows.map((row) => row.artifact.artifactId)).toEqual(["l9", "a8"]);
    expect(merged.next).toEqual([null]);
  });

  it("reads on until every artifact of every machine was shown once and in order", () => {
    const stores = [null, A, B].map((machine, m) => ({ machine, all: Array.from({ length: 23 + m * 9 }, (_, i) => at(String(m) + "-" + String(i), 1000 - i * (m + 2))), loaded: 5 }));
    let shown: readonly string[] = [];
    for (let i = 0; i < 100; i += 1) {
      const { rows, next } = mergeLibrary(stores.map((s) => ({ machine: s.machine, artifacts: s.all.slice(0, s.loaded), hasMore: s.loaded < s.all.length, end: s.all[s.loaded - 1] ?? null })), newest);
      const ids = rows.map((row) => row.artifact.artifactId);
      // What was on screen stays where it was.
      expect(ids.slice(0, shown.length)).toEqual(shown);
      shown = ids;
      if (next.length === 0) break;
      for (const store of stores) if (next.includes(store.machine)) store.loaded += 5;
    }
    expect(shown).toHaveLength(23 + 32 + 41);
    expect(new Set(shown).size).toBe(shown.length);
  });

  it("asks a machine only for what the choice leaves of it", () => {
    const project = { key: "Web", title: "Web", ids: { local: "p1", a: "p7" } };
    expect(machineFilter({ ...CHOICE, project }, A)).toMatchObject({ projectId: "p7" });
    expect(machineFilter({ ...CHOICE, project }, B)).toBeNull();
    expect(machineCountFilter({ ...CHOICE, project, kind: "html" }, B)).toEqual({ view: "all", query: "", in: "title", kind: "html", purpose: "" });
    expect(machineFilter({ ...CHOICE, machine: "b" }, null)).toBeNull();
  });
});

describe("one set of counts", () => {
  const title = (_: unknown, id: string) => ({ p1: "Web", p7: "Web", p2: "Host", p3: "Host" })[id] ?? null;
  const parts = [
    { machine: null, facets: facets({ total: 4, byKind: [{ value: "html", count: 3 }, { value: "code", count: 1 }], byProject: [{ value: "p1", count: 2 }, { value: "p2", count: 1 }, { value: "p3", count: 1 }] }) },
    { machine: A, facets: facets({ total: 5, byKind: [{ value: "code", count: 5 }], byProject: [{ value: "p7", count: 4 }, { value: "gone", count: 1 }] }) },
  ];

  it("adds machines up and joins a project with one title across them", () => {
    const counts = mergeCounts(parts, CHOICE, title);
    expect(counts.total).toBe(9);
    expect(counts.byKind).toEqual([{ value: "code", count: 6 }, { value: "html", count: 3 }]);
    expect(counts.projects.map((p) => [p.title, p.count, p.ids])).toEqual([["Web", 6, { local: "p1", a: "p7" }], ["Host", 1, { local: "p2" }], ["Host", 1, { local: "p3" }]]);
  });

  it("keeps the other machines and projects countable while one is chosen", () => {
    const one = mergeCounts(parts, { ...CHOICE, machine: "a" }, title);
    expect([one.total, [...one.byMachine]]).toEqual([5, [["local", 4], ["a", 5]]]);
    const host = mergeCounts(parts, { ...CHOICE, project: { key: "Host", title: "Host", ids: { local: "p2" } } }, title);
    expect(host.byMachine.get("a")).toBe(0);
    expect(host.total).toBe(4);
    expect(host.projects.find((p) => p.title === "Web")?.count).toBe(6);
  });
});

describe("what arrives while the person is further down", () => {
  const of = (...keys: string[]) => keys.map((key) => ({ key }));
  const seen = new Set(["b", "c", "d"]);

  it("waits when it came in between seen items, and shows what follows them", () => {
    expect(holdArrivals(of("new", "b", "newer", "c", "d", "next page"), seen, [])).toEqual({ items: of("b", "c", "d", "next page"), arrived: 2 });
  });

  it("keeps waiting when the first seen item goes, and never hides the item in use", () => {
    expect(holdArrivals(of("new", "c", "d"), seen, [])).toEqual({ items: of("c", "d"), arrived: 1 });
    expect(holdArrivals(of("open", "new", "b", "d"), seen, [null, "open"])).toEqual({ items: of("open", "b", "d"), arrived: 1 });
  });
});

describe("items on screen", () => {
  it("draws at most sixty of 100,000, at any place and in every layout", () => {
    for (const layout of ["grid", "list", "side"] as const) {
      const geometry = itemsGeometry(layout, layout === "side" ? 220 : 1180);
      const height = itemsHeight(geometry, 100_000);
      for (const top of [0, height / 3, height - 900]) {
        const { from, to } = itemsInView(geometry, 100_000, top, 900);
        expect(to - from).toBeGreaterThan(0);
        expect(to - from).toBeLessThanOrEqual(60);
      }
      expect(itemsInView(geometry, 100_000, height - 900, 900).to).toBe(100_000);
    }
  });

  it("moves by item, row and page, and stays inside the list", () => {
    const geometry = itemsGeometry("grid", 700);
    expect(geometry.columns).toBe(3);
    const go = (index: number, key: string) => itemAfterKey(geometry, 11, index, key, 400);
    expect([go(4, "ArrowRight"), go(4, "ArrowDown"), go(4, "ArrowUp"), go(1, "ArrowUp"), go(8, "ArrowDown"), go(4, "Home"), go(4, "End"), go(4, "a")]).toEqual([5, 7, 1, 1, 10, 0, 10, null]);
    expect(itemAfterKey(itemsGeometry("list", 700), 11, 4, "ArrowRight", 400)).toBeNull();
    const stride = geometry.height + geometry.gap;
    expect(scrollToItem(geometry, 9, 0, 400)).toBe(3 * stride + geometry.height - 400);
    expect(scrollToItem(geometry, 0, 500, 400)).toBe(0);
  });
});
