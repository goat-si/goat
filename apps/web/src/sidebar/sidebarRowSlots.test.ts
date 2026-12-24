import { describe, expect, it } from "vitest";
import { DEFAULT_ROW_SLOTS, readRowSlots, rowSlotsToLayout } from "./sidebarRowSlots.ts";

describe("sidebar row slots", () => {
  it("reads the shared example and writes it back the same", () => {
    const layout = {
      top: ["projectIcon", "projectName", "spacer", "time"],
      middle: ["title:wrap"],
      bottom: ["environment", "spacer", "terminals", "subagents", "pullRequest", "issues", "agents"],
      hidden: ["branch:compact"],
      keep: ["bottom"],
    };
    expect(rowSlotsToLayout(readRowSlots(layout)!)).toEqual(layout);
    expect(readRowSlots({ bottom: ["environment:wide"], middle: ["title"] })?.bottom).toEqual([{ id: "environment", option: "wide" }]);
  });

  it("always shows the title, once", () => {
    expect(readRowSlots({ top: ["time"], hidden: ["title"] })?.middle.map((item) => item.id)).toEqual(["title"]);
    expect(readRowSlots({ top: ["title", "title"], middle: ["title"] })).toMatchObject({ top: [{ id: "title" }], middle: [] });
  });

  it("leaves out what it does not know", () => {
    expect(readRowSlots({ top: ["title", "avatar", 4], keep: ["top", "middle"] })).toMatchObject({ top: [{ id: "title" }], keep: ["middle"] });
    const spacers = readRowSlots({ top: ["title", ...Array.from({ length: 9 }, () => "spacer")], hidden: ["spacer"] });
    expect(spacers?.top).toHaveLength(7);
    expect(spacers?.hidden).toEqual([]);
  });

  it.each([null, undefined, "top", {}, { top: [] }, { top: ["nothing"] }])("is no arrangement: %j", (raw) => {
    expect(readRowSlots(raw)).toBeNull();
  });

  it("starts the editor from every item exactly once", () => {
    const { keep: _keep, ...lines } = DEFAULT_ROW_SLOTS;
    const ids = Object.values(lines).flat().map((item) => item.id).filter((id) => id !== "spacer");
    expect(new Set(ids).size).toBe(ids.length);
    expect(ids).toHaveLength(11);
  });
});
