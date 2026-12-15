import { describe, expect, it } from "vite-plus/test";

import type { RosterModel, RosterRow } from "./contract.ts";
import { estimateRosterHeight, rosterSections } from "./layout.ts";

const entries = [
  { id: "main", kind: "main" as const },
  ...Array.from({ length: 10 }, (_, index) => ({ id: `b${index + 1}`, kind: "member" as const })),
];
const ids = (list: ReadonlyArray<{ readonly id: string }>) => list.map((entry) => entry.id);

describe("rosterSections", () => {
  it("pins main and the first three bots before any choice, in roster order", () => {
    const sections = rosterSections(entries, null, false);
    expect(ids(sections.pinned)).toEqual(["main", "b1", "b2"]);
    expect(ids(sections.visibleUnpinned)).toEqual(["b3", "b4", "b5", "b6", "b7", "b8"]);
    expect(sections.hiddenCount).toBe(2);
    expect(sections.collapsible).toBe(true);
    expect(sections.canPinMore).toBe(true);
  });

  it("keeps roster order for saved pins, caps the grid at six and keeps main first", () => {
    const sections = rosterSections(entries, ["b9", "b2", "b7", "b1", "b5", "b3", "b4"], true);
    expect(ids(sections.pinned)).toEqual(["main", "b1", "b2", "b3", "b4", "b5"]);
    expect(sections.canPinMore).toBe(false);
    expect(ids(sections.visibleUnpinned)).toEqual(["b6", "b7", "b8", "b9", "b10"]);
    expect(sections.hiddenCount).toBe(0);
  });

  it("treats an empty saved list as a choice: only main stays pinned", () => {
    expect(ids(rosterSections(entries, [], false).pinned)).toEqual(["main"]);
  });

  it("does not offer Show more for six or fewer unpinned bots", () => {
    const sections = rosterSections(entries.slice(0, 9), null, false);
    expect(sections.collapsible).toBe(false);
    expect(sections.hiddenCount).toBe(0);
  });
});

function row(id: string, section: RosterRow["section"], overrides: Partial<RosterRow> = {}): RosterRow {
  return {
    id,
    section,
    name: id,
    subtitle: "Member bot",
    showSubtitle: false,
    status: "plain",
    label: `Open ${id}`,
    needsYouDot: false,
    avatar: {
      size: section === "pinned" ? 66 : 34,
      frame: { radius: 17, fill: "#f3f3f3", inset: null, ring: null },
      content: { kind: "picture", text: "A", fontSize: 17, color: "#000000", opacity: 1 },
      photo: null,
    },
    pin: null,
    unpin: null,
    ...overrides,
  };
}

function model(rows: ReadonlyArray<RosterRow>, fontScale = 1): RosterModel {
  return {
    epoch: "e",
    populated: true,
    source: "live",
    fontScale,
    theme: {
      screen: "#fff", groupedCard: "#eee", foreground: "#000", foregroundMuted: "#555", border: "#ddd",
      rowHover: "#eee", attention: "#00f", statusOnline: "#0a0", icon: "#000", iconMuted: "#555",
    },
    pinIcon: [],
    listHeader: rows.some((item) => item.section === "list") ? "Bots" : null,
    more: null,
    rows,
  };
}

describe("estimateRosterHeight", () => {
  it("reserves the unpin gap and target once per grid line, and the more target below the list", () => {
    const unpin = { label: "Unpin", text: "Unpin" };
    const grid = model(Array.from({ length: 6 }, (_, i) => row(String(i), "pinned", { unpin })));
    expect(estimateRosterHeight(grid, 320)).toBe(32 + 2 * (76 + 17 + 4 + 48) + 16);
    const list = model([row("b6", "list")]);
    const more = { label: "…" };
    expect(estimateRosterHeight({ ...list, more }, 390) - estimateRosterHeight(list, 390)).toBe(8 + 48);
    const large = model([row("b1", "pinned", { unpin }), ...list.rows], 3);
    expect(estimateRosterHeight({ ...large, more }, 390) - estimateRosterHeight(model(list.rows, 3), 390))
      .toBe(76 + 17 * 3 + 4 + (17 * 3 + 10) + 8 + (19 * 3 + 18));
  });

  it("reserves the empty grid's padding", () => {
    expect(estimateRosterHeight(model([]), 390)).toBe(32);
  });

  it("grows with rows, wrapped grid lines and font scale", () => {
    const three = model([row("main", "pinned"), row("b1", "pinned"), row("b2", "pinned")]);
    const six = model([...three.rows, row("b3", "pinned"), row("b4", "pinned"), row("b5", "pinned")]);
    const listed = model([...three.rows, row("b6", "list"), row("b7", "list", { status: "needsYou" })]);
    expect(estimateRosterHeight(six, 390)).toBeGreaterThan(estimateRosterHeight(three, 390));
    expect(estimateRosterHeight(listed, 390)).toBeGreaterThanOrEqual(estimateRosterHeight(three, 390) + 128);
    expect(estimateRosterHeight(model(listed.rows, 2), 390)).toBeGreaterThan(estimateRosterHeight(listed, 390));
  });
});
