import { describe, expect, it, vi } from "vite-plus/test";
import type { AppBarMenu } from "./AppBar.types";
import {
  mergeAndroidHeaderOverflowMenu,
  resolveAndroidHeaderDirectActionLimit,
  splitAndroidHeaderActions,
} from "./headerMenu.android";

describe("Android header 3-tier action budget & overflow menu merge", () => {
  const fourActions = [
    { accessibilityLabel: "Files", onPress: () => {} },
    { accessibilityLabel: "Terminal", onPress: () => {} },
    { accessibilityLabel: "Git", onPress: () => {} },
    { accessibilityLabel: "History", onPress: () => {}, overflowOnly: true },
  ];

  it.each([
    { label: "hinge 345dp detail", width: 345, hasLeading: true, trailingSlotCount: 1, expectedVisible: 1 },
    { label: "phone 419dp", width: 419, hasLeading: true, trailingSlotCount: 1, expectedVisible: 1 },
    { label: "420dp foldable floor", width: 420, hasLeading: true, trailingSlotCount: 1, expectedVisible: 2 },
    { label: "Fold4 431dp detail", width: 431, hasLeading: true, trailingSlotCount: 1, expectedVisible: 2 },
    { label: "559dp", width: 559, hasLeading: true, trailingSlotCount: 1, expectedVisible: 2 },
    { label: "560dp tablet floor", width: 560, hasLeading: true, trailingSlotCount: 1, expectedVisible: 3 },
    { label: "large fontScale 1.4 at 431dp", width: 431, hasLeading: true, trailingSlotCount: 1, fontScale: 1.4, expectedVisible: 1 },
  ])(
    "splits inline actions cleanly at $label",
    ({ width, hasLeading, trailingSlotCount, fontScale, expectedVisible }) => {
      expect(
        resolveAndroidHeaderDirectActionLimit({ width, hasLeading, trailingSlotCount, fontScale }),
      ).toBe(expectedVisible);
      const { visibleActions, overflowActions } = splitAndroidHeaderActions(fourActions, {
        width,
        hasLeading,
        trailingSlotCount,
        fontScale,
      });
      expect(visibleActions).toHaveLength(expectedVisible);
      expect(overflowActions).toHaveLength(fourActions.length - expectedVisible);
      expect(visibleActions.some((a) => a.overflowOnly)).toBe(false);
    },
  );

  it("caps even 2 inline actions to 1 when effectiveWidth < 180 under tight chrome + large font", () => {
    const twoActions: ReadonlyArray<{
      readonly accessibilityLabel: string;
      readonly onPress: () => void;
      readonly overflowOnly?: boolean;
    }> = [
      { accessibilityLabel: "Files", onPress: () => {} },
      { accessibilityLabel: "Git", onPress: () => {} },
    ];
    const { visibleActions, overflowActions } = splitAndroidHeaderActions(twoActions, {
      width: 340,
      hasLeading: true,
      trailingSlotCount: 2,
      fontScale: 1.4,
    });
    // 340 / 1.4 - 48 - 96 = 98.8 < 180 -> 1 visible + 1 overflow.
    expect(visibleActions).toHaveLength(1);
    expect(overflowActions).toHaveLength(1);
  });

  it("collapses to 0 direct actions + unified overflow on narrow 320dp columns with 66dp scaled buttons", () => {
    const twoActions: ReadonlyArray<{
      readonly accessibilityLabel: string;
      readonly onPress: () => void;
      readonly overflowOnly?: boolean;
    }> = [
      { accessibilityLabel: "Browse mode", onPress: () => {} },
      { accessibilityLabel: "Close terminal", onPress: () => {} },
    ];
    // 320dp split column with Back + Sidebar (2 leading) + Terminal options (1 trailing, hasOverflowMenu: true)
    // and 66dp scaled buttons: 3 * 66 = 198dp chrome, leaving 122dp (< 66 + 92) -> 0 direct + unified menu.
    expect(
      resolveAndroidHeaderDirectActionLimit({
        width: 320,
        leadingSlotCount: 2,
        trailingSlotCount: 1,
        slotWidth: 66,
        hasOverflowMenu: true,
      }),
    ).toBe(0);
    const split = splitAndroidHeaderActions(twoActions, {
      width: 320,
      leadingSlotCount: 2,
      trailingSlotCount: 1,
      slotWidth: 66,
      hasOverflowMenu: true,
    });
    expect(split.visibleActions).toHaveLength(0);
    expect(split.overflowActions).toHaveLength(2);

    // 320dp with 1 leading + 1 trailing + 66dp buttons + fontScale 1.4 also collapses to 0 direct.
    const scaledSplit = splitAndroidHeaderActions(twoActions, {
      width: 320,
      leadingSlotCount: 1,
      trailingSlotCount: 1,
      slotWidth: 66,
      fontScale: 1.4,
      hasOverflowMenu: true,
    });
    expect(scaledSplit.visibleActions).toHaveLength(0);
    expect(scaledSplit.overflowActions).toHaveLength(2);
  });

  it("never wraps a single standalone inline action into an overflow menu", () => {
    const singleAction: ReadonlyArray<{
      readonly accessibilityLabel: string;
      readonly onPress: () => void;
      readonly overflowOnly?: boolean;
    }> = [{ accessibilityLabel: "Refresh", onPress: () => {} }];
    const split = splitAndroidHeaderActions(singleAction, {
      width: 170,
      leadingSlotCount: 0,
      trailingSlotCount: 0,
      slotWidth: 48,
      hasOverflowMenu: false,
    });
    expect(split.visibleActions).toHaveLength(1);
    expect(split.overflowActions).toHaveLength(0);
  });

  it("deduplicates collapsed overflow actions already present in caller menu by handler and selected state", () => {
    const onToggleBrowse = vi.fn();
    const onClose = vi.fn();
    const merged = mergeAndroidHeaderOverflowMenu(
      [
        { accessibilityLabel: "Browse mode", selected: false, onPress: onToggleBrowse },
        { accessibilityLabel: "Close terminal", onPress: onClose },
      ],
      {
        title: "Terminal options",
        icon: "terminal",
        items: [
          { id: "browse", title: "Localized browse", selected: false, onPress: onToggleBrowse },
        ],
      },
    );
    expect(merged.actions.map((a) => a.title)).toEqual(["Close terminal", "Localized browse"]);
  });

  it("remaps overflow and caller menu IDs disjointly so literal o:0 / nested IDs never collide", () => {
    const overflowPress = vi.fn();
    const disabledOverflowPress = vi.fn();
    const loadingOverflowPress = vi.fn();
    const callerConflictingPress = vi.fn();
    const callerDisabledPress = vi.fn();
    const nestedConflictingPress = vi.fn();

    const callerMenu: AppBarMenu = {
      title: "Thread options",
      status: "Active",
      icon: "ellipsis",
      items: [
        {
          id: "o:0",
          title: "Caller colliding o:0",
          subtitle: "Should stay separate",
          selected: true,
          onPress: callerConflictingPress,
        },
        {
          id: "disabled-item",
          title: "Disabled caller",
          disabled: true,
          onPress: callerDisabledPress,
        },
        {
          id: "group-1",
          title: "More",
          items: [
            {
              id: "o:0",
              title: "Nested colliding o:0",
              onPress: nestedConflictingPress,
            },
          ],
        },
      ],
    };

    const merged = mergeAndroidHeaderOverflowMenu(
      [
        {
          accessibilityLabel: "Delete branch",
          subtitle: "Permanent",
          destructive: true,
          selected: true,
          onPress: overflowPress,
        },
        {
          accessibilityLabel: "Disabled action",
          disabled: true,
          onPress: disabledOverflowPress,
        },
        {
          accessibilityLabel: "Loading action",
          loading: true,
          onPress: loadingOverflowPress,
        },
      ],
      callerMenu,
    );

    expect(merged.title).toBe("Active");
    expect(merged.accessibilityLabel).toBe("Thread options");
    expect(merged.icon).toBe("ellipsis");
    expect(merged.actions).toHaveLength(6);
    expect(merged.actions[0]).toMatchObject({
      id: "o:0",
      title: "Delete branch",
      subtitle: "Permanent",
      state: "on",
      attributes: { disabled: false, destructive: true },
    });
    expect(merged.actions[1]?.attributes?.disabled).toBe(true);
    expect(merged.actions[2]?.attributes?.disabled).toBe(true);

    // Dispatch overflow o:0 -> invokes ONLY overflowPress, NOT callerConflictingPress.
    expect(merged.dispatch("o:0")).toBe(true);
    expect(overflowPress).toHaveBeenCalledTimes(1);
    expect(callerConflictingPress).not.toHaveBeenCalled();

    // Disabled and loading overflow actions are ignored by dispatcher.
    expect(merged.dispatch("o:1")).toBe(false);
    expect(merged.dispatch("o:2")).toBe(false);
    expect(disabledOverflowPress).not.toHaveBeenCalled();
    expect(loadingOverflowPress).not.toHaveBeenCalled();

    // Caller item originally named "o:0" has disjoint remapped ID and dispatches cleanly.
    const remappedCallerId = merged.actions[3]?.id ?? "";
    expect(remappedCallerId).not.toBe("o:0");
    expect(merged.dispatch(remappedCallerId)).toBe(true);
    expect(callerConflictingPress).toHaveBeenCalledTimes(1);

    // Disabled caller item is blocked.
    const remappedDisabledCallerId = merged.actions[4]?.id ?? "";
    expect(merged.dispatch(remappedDisabledCallerId)).toBe(false);
    expect(callerDisabledPress).not.toHaveBeenCalled();

    // Nested subaction originally named "o:0" has disjoint remapped ID and dispatches cleanly.
    const nestedId = merged.actions[5]?.subactions?.[0]?.id ?? "";
    expect(nestedId).not.toBe("o:0");
    expect(merged.dispatch(nestedId)).toBe(true);
    expect(nestedConflictingPress).toHaveBeenCalledTimes(1);
  });
});
