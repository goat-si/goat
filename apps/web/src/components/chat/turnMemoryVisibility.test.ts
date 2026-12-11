import { describe, expect, it } from "vitest";
import { selectTimelineMemoryKeys } from "./turnMemoryVisibility.ts";

describe("timeline memory visibility", () => {
  it("prioritizes newest visible turns over newer buffered turns and excludes distant turns", () => {
    const rows = ["distant", "older", "visible-old", "visible-new", "near-new", "distant-new"];
    expect(selectTimelineMemoryKeys(rows, { start: 2, end: 3 }, { start: 1, end: 4 }, (row) => row))
      .toEqual(["visible-new", "visible-old", "near-new", "older"]);
  });

  it("ignores non-memory rows and handles unmeasured ranges", () => {
    expect(selectTimelineMemoryKeys([null, "turn"], { start: null, end: null }, { start: 0, end: 1 }, (row) => row))
      .toEqual(["turn"]);
    expect(selectTimelineMemoryKeys(["turn"], { start: null, end: null }, { start: null, end: null }, (row) => row))
      .toEqual([]);
  });
});
