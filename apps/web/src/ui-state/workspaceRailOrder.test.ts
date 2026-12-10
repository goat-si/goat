import { describe, expect, it } from "vitest";
import { DEFAULT_UI, moveRailItem, type UiState } from "./uiState.ts";
import { ACCOUNT_RAIL_DOCK, ACCOUNT_RAIL_ICON, botRailIcon, MAIN_RAIL_ICON, MORE_RAIL_ICON, moveWorkspaceRailIcon, THREADS_RAIL_ICON, workspaceRailOrder } from "./workspaceRailOrder.ts";

describe("workspace rail order", () => {
  const reviewer = botRailIcon("reviewer");
  const old: UiState = { ...DEFAULT_UI, railBots: ["reviewer"], railPrefs: {
    order: ["usage", "other-version", "bot", "usage", "decisions"], shown: ["activity"], hidden: ["memory"],
  } };

  it("retains legacy destination order and hidden/foreign IDs while attaching the original top group", () => {
    expect(workspaceRailOrder(old.railBots, old.railPrefs?.order).slice(0, 8)).toEqual(
      [MAIN_RAIL_ICON, reviewer, THREADS_RAIL_ICON, MORE_RAIL_ICON, "usage", "other-version", "bot", "decisions"],
    );
    expect(workspaceRailOrder([], [THREADS_RAIL_ICON])).toEqual(expect.arrayContaining([MAIN_RAIL_ICON, MORE_RAIL_ICON]));
    const patch = moveWorkspaceRailIcon(old, THREADS_RAIL_ICON, "decisions");
    expect(patch.railPrefs?.hidden).toEqual(["memory"]);
    expect(patch.railPrefs?.shown).toEqual(["activity"]);
    expect(patch.railPrefs?.order.slice(0, 8)).toEqual(
      [MAIN_RAIL_ICON, reviewer, MORE_RAIL_ICON, "usage", "other-version", "bot", "decisions", THREADS_RAIL_ICON],
    );
    expect(patch.railPrefs?.order).toEqual(expect.arrayContaining(["artifacts", "pullRequests", "memory"]));
  });

  it("docks Account on old profiles and preserves every other saved id when it returns to the footer", () => {
    const before = workspaceRailOrder(old.railBots, old.railPrefs?.order);
    expect(before).not.toContain(ACCOUNT_RAIL_ICON);
    const bottom = moveWorkspaceRailIcon(old, "usage", ACCOUNT_RAIL_ICON).railPrefs?.order ?? [];
    expect(bottom.at(-1)).toBe("usage");
    expect(bottom).not.toContain(ACCOUNT_RAIL_ICON);
    const moved = { ...old, ...moveWorkspaceRailIcon(old, ACCOUNT_RAIL_ICON, "usage") };
    const saved = moved.railPrefs?.order ?? [];
    expect(saved[saved.indexOf("usage") - 1]).toBe(ACCOUNT_RAIL_ICON);
    expect(moveWorkspaceRailIcon(moved, ACCOUNT_RAIL_ICON, ACCOUNT_RAIL_DOCK).railPrefs?.order).toEqual(before);
    expect(moveWorkspaceRailIcon(moved, "usage", ACCOUNT_RAIL_DOCK)).toEqual({});
  });

  it("moves destinations in More without moving the icons interleaved with them", () => {
    const saved = { ...old, ...moveWorkspaceRailIcon(old, THREADS_RAIL_ICON, "usage") };
    const sorted = moveRailItem(saved, "decisions", -1).railPrefs?.order ?? [];
    expect(sorted.slice(0, 8)).toEqual([MAIN_RAIL_ICON, reviewer, MORE_RAIL_ICON, "decisions", THREADS_RAIL_ICON, "other-version", "bot", "usage"]);
    // A pin added after a saved reorder stays near Threads without disturbing any saved relative order.
    const added = workspaceRailOrder(["reviewer", "ci"], sorted);
    expect(added.indexOf(botRailIcon("ci"))).toBe(added.indexOf(THREADS_RAIL_ICON) - 1);
    expect(added.filter((id) => id !== botRailIcon("ci"))).toEqual(sorted);
    expect(moveWorkspaceRailIcon(saved, "unknown", "usage")).toEqual({});
    expect(moveWorkspaceRailIcon(saved, "usage", "usage")).toEqual({});
  });
});
