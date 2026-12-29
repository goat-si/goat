import { describe, expect, it } from "vitest";
import { comparesVisually } from "./artifactPresentation.ts";

describe("comparesVisually", () => {
  it("offers a side-by-side preview for kinds that have one", () => {
    for (const kind of ["markdown", "svg", "mermaid", "chart_json"]) expect(comparesVisually(kind)).toBe(true);
    expect(comparesVisually("code")).toBe(false);
    // One live render per artifact and connection: two HTML frames would cut the first one's storage bridge.
    expect(comparesVisually("html")).toBe(false);
  });
});
