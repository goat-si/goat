// Shared host client helpers (Part 3 Wave 6A).
import { describe, expect, it } from "vitest";
import { WORKSPACE_WATCH_DIRS_MAX, capWatch, newId } from "./clientSharedTypes.ts";

describe("capWatch", () => {
  it("dedupes and sorts, keeping the folders nearest the root past the limit", () => {
    expect(capWatch(["b", "a", "b"])).toEqual(["a", "b"]);
    const deep = Array.from({ length: WORKSPACE_WATCH_DIRS_MAX }, (_, i) => "x/y/" + i);
    const capped = capWatch([...deep, "", "top"]);
    expect(capped).toHaveLength(WORKSPACE_WATCH_DIRS_MAX);
    expect(capped).toContain("");
    expect(capped).toContain("top");
  });
});

describe("newId", () => {
  it("never repeats within a session", () => {
    const ids = new Set(Array.from({ length: 1000 }, () => newId()));
    expect(ids.size).toBe(1000);
  });
});
