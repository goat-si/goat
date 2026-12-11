import { describe, expect, it } from "vitest";
import type { ArtifactRecord } from "@goat2/contracts-rs";
import { filterArtifacts } from "./artifactFilters.ts";

const record = (id: string, title: string, kind: string, createdAtMs: number, updatedAtMs: number, starred = false) => ({ artifactId: id, title, kind, createdAtMs, updatedAtMs, starred, projectId: "p" }) as ArtifactRecord;
const rows = [record("a", "Zulu", "html", 1, 4, true), record("b", "Alpha", "markdown", 3, 2), record("c", "Beta", "html", 2, 3, true)];

describe("artifact filtering and sorting", () => {
  it("combines query, kind, project and star filters", () => {
    expect(filterArtifacts(rows, { query: "be", kind: "html", project: "p", starred: true, sort: "updated" }).map((a) => a.artifactId)).toEqual(["c"]);
    expect(filterArtifacts(rows, { query: "", kind: "html", project: "other", starred: false, sort: "updated" })).toEqual([]);
  });
  it("sorts by updated, created, title and kind without mutating the feed", () => {
    const ids = (sort: "updated" | "created" | "title" | "kind") => filterArtifacts(rows, { query: "", kind: "", project: "", starred: false, sort }).map((a) => a.artifactId);
    expect(ids("updated")).toEqual(["a", "c", "b"]);
    expect(ids("created")).toEqual(["b", "c", "a"]);
    expect(ids("title")).toEqual(["b", "c", "a"]);
    expect(ids("kind")).toEqual(["c", "a", "b"]);
    expect(rows.map((a) => a.artifactId)).toEqual(["a", "b", "c"]);
  });
});
