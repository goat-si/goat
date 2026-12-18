import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";
import { makeThreadShellFixture } from "../../test-fixtures";
import { buildThreadListV2ListItems, threadListV2ListItemsAreEqual } from "./threadListV2ListItems";
import type { ThreadListV2Item } from "./threadListV2Types";

describe("thread list item dividers", () => {
  it("shows a divider before another row but not before a section marker or the end", () => {
    const environmentId = EnvironmentId.make("environment-1");
    const row = (id: string): ThreadListV2Item => ({
      thread: makeThreadShellFixture({ environmentId, id: ThreadId.make(id), title: id }),
      variant: "card",
      snoozed: false,
      pinned: false,
      wokeAt: null,
      isLast: false,
    });
    const items = buildThreadListV2ListItems({
      items: [row("first"), row("before-marker"), row("last")],
      pendingTasks: [],
      launchMarkers: [
        { afterIndex: 1, entry: { kind: "launch-more", parentKey: "parent", depth: 0, hidden: 2 } },
      ],
    });
    const dividers = items.flatMap((item) =>
      item.type === "v2-thread" ? [[item.item.thread.id, item.showTrailingDivider]] : [],
    );
    expect(dividers).toEqual([
      ["first", true],
      ["before-marker", false],
      ["last", false],
    ]);
  });

  it("ignores minute-only timeLabel/snoozePresetMinute drift on expanded launch child rows so offscreen children skip re-renders", () => {
    const environmentId = EnvironmentId.make("environment-1");
    const childThread = makeThreadShellFixture({
      environmentId,
      id: ThreadId.make("child-1"),
      title: "Child 1",
    });
    const rootThread = makeThreadShellFixture({
      environmentId,
      id: ThreadId.make("root-1"),
      title: "Root 1",
    });
    const childItem = (timeLabel: string, snoozePresetMinute: string) => ({
      type: "v2-thread" as const,
      key: `v2-thread:${environmentId}:child-1`,
      item: {
        thread: childThread,
        variant: "card" as const,
        snoozed: false,
        pinned: false,
        wokeAt: null,
        isLast: false,
        depth: 1,
      },
      snoozeWakeLabelText: undefined,
      timeLabel,
      snoozePresetMinute,
      showTrailingDivider: true,
      hasQueuedMessages: false,
      canMoveUp: false,
      canMoveDown: false,
    });
    const rootItem = (timeLabel: string) => ({
      type: "v2-thread" as const,
      key: `v2-thread:${environmentId}:root-1`,
      item: {
        thread: rootThread,
        variant: "card" as const,
        snoozed: false,
        pinned: false,
        wokeAt: null,
        isLast: false,
        depth: 0,
      },
      snoozeWakeLabelText: undefined,
      timeLabel,
      snoozePresetMinute: "2026-12-18T12:00:00.000Z",
      showTrailingDivider: true,
      hasQueuedMessages: false,
      canMoveUp: false,
      canMoveDown: false,
    });

    // Expanded launch child row (depth > 0) owns its own visibility-gated clock: minute-only drift stays equal.
    expect(
      threadListV2ListItemsAreEqual(
        childItem("1m", "2026-12-18T12:00:00.000Z"),
        childItem("2m", "2026-12-18T12:01:00.000Z"),
      ),
    ).toBe(true);
    // Snooze wake label minute drift on expanded launch child row also stays equal offscreen.
    expect(
      threadListV2ListItemsAreEqual(
        { ...childItem("1m", ""), snoozeWakeLabelText: "Wakes in 29m" },
        { ...childItem("1m", ""), snoozeWakeLabelText: "Wakes in 28m" },
      ),
    ).toBe(true);
    // Top-level row (depth === 0) still updates on timeLabel and snoozeWakeLabelText changes.
    expect(threadListV2ListItemsAreEqual(rootItem("1m"), rootItem("2m"))).toBe(false);
    expect(
      threadListV2ListItemsAreEqual(
        { ...rootItem("1m"), snoozeWakeLabelText: "Wakes in 29m" },
        { ...rootItem("1m"), snoozeWakeLabelText: "Wakes in 28m" },
      ),
    ).toBe(false);
  });
});
