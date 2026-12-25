import { describe, expect, it } from "vitest";
import { copyBytes, OFFLINE_CAP_BYTES, OFFLINE_MAX_AGE_MS, planPut, type OfflineEntry } from "./offlinePlan.ts";

const entry = (key: string, bytes: number, use: number, savedAtMs = 0): OfflineEntry => ({
  key, owner: "o", nodeId: "n", machineName: "m", artifactId: key, version: 1, contentSha256: "", title: key, kind: "markdown", savedAtMs, bytes, use, checkedAtMs: 0,
});

describe("what the offline cache keeps", () => {
  it("holds 64 MiB", () => { expect(OFFLINE_CAP_BYTES).toBe(67_108_864); });

  it("fits exactly at the cap and makes room one byte over it", () => {
    const held = [entry("a", 40, 1), entry("b", 30, 2)];
    expect(planPut(held, { key: "c", bytes: 30 }, 0, 100)).toEqual([]);
    expect(planPut(held, { key: "c", bytes: 31 }, 0, 100)).toEqual(["a"]);
  });

  it("drops the least recently used first, equal uses by key, whatever order they come in", () => {
    const held = [entry("d", 25, 9), entry("b", 25, 3), entry("a", 25, 3), entry("c", 25, 5)];
    for (const order of [held, held.toReversed()]) expect(planPut(order, { key: "e", bytes: 60 }, 0, 100)).toEqual(["a", "b", "c"]);
  });

  it("does not count the copy it replaces, and refuses one that is over the cap alone", () => {
    expect(planPut([entry("a", 90, 1), entry("b", 10, 2)], { key: "a", bytes: 90 }, 0, 100)).toEqual([]);
    expect(planPut([entry("a", 90, 1)], { key: "b", bytes: 101 }, 0, 100)).toBeNull();
  });

  it("always drops expired copies", () => {
    expect(planPut([entry("old", 1, 9, 0), entry("new", 1, 1, 1)], { key: "c", bytes: 1 }, OFFLINE_MAX_AGE_MS, 100)).toEqual(["old"]);
  });

  it("counts UTF-8 bytes of the metadata, too", () => {
    const { bytes: _bytes, use: _use, checkedAtMs: _checked, ...meta } = entry("a", 0, 0);
    expect(copyBytes({ ...meta, title: "한" }, 10) - copyBytes({ ...meta, title: "a" }, 10)).toBe(2);
  });
});
