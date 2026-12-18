import type { MenuAction } from "@react-native-menu/menu";
import type { AppBarMenu, AppBarMenuItem } from "./AppBar.types";

export interface AndroidHeaderOverflowAction {
  readonly accessibilityLabel: string;
  readonly onPress: () => void;
  readonly disabled?: boolean;
  readonly loading?: boolean;
  readonly selected?: boolean;
  readonly subtitle?: string;
  readonly destructive?: boolean;
  readonly overflowOnly?: boolean;
}

export interface AndroidHeaderActionBudgetOptions {
  readonly width: number;
  readonly hasLeading?: boolean;
  readonly leadingSlotCount?: number;
  readonly trailingSlotCount?: number;
  readonly fontScale?: number;
  /** Actual measured/configured icon button width in dp (>= 48dp). */
  readonly slotWidth?: number;
  /**
   * True when `trailingSlotCount` already includes a caller overflow menu; false when collapsing
   * actions will introduce a new overflow trigger slot.
   */
  readonly hasOverflowMenu?: boolean;
}

export const ANDROID_HEADER_MIN_TITLE_WIDTH = 92;

function resolveHeaderSlotWidth(slotWidth?: number): number {
  return Math.max(48, Math.round(slotWidth ?? 48));
}

export function androidHeaderMenuActions(items: ReadonlyArray<AppBarMenuItem>): MenuAction[] {
  return items.flatMap((item): MenuAction[] =>
    "items" in item
      ? item.inline && !item.title
        ? androidHeaderMenuActions(item.items)
        : [
            {
              id: item.id,
              title: item.title ?? "",
              image: item.icon,
              subactions: androidHeaderMenuActions(item.items),
            },
          ]
      : [
          {
            id: item.id,
            title: item.title,
            subtitle: item.subtitle,
            image: item.icon,
            state: item.selected ? "on" : undefined,
            attributes: item.disabled ? { disabled: true } : undefined,
          },
        ],
  );
}

export function findHeaderMenuAction(
  items: ReadonlyArray<AppBarMenuItem>,
  id: string,
): Extract<AppBarMenuItem, { readonly onPress: () => void }> | undefined {
  for (const item of items) {
    if ("items" in item) {
      const action = findHeaderMenuAction(item.items, id);
      if (action) return action;
    } else if (item.id === id) {
      return item;
    }
  }
  return undefined;
}

/**
 * Computes how many inline actions fit beside the title on an Android app bar without
 * crowding the title, accounting for real measured button slot width, leading/trailing chrome,
 * and system font scaling. Returns `0` when ultra-narrow columns must collapse all actions into
 * a single unified overflow menu.
 */
export function resolveAndroidHeaderDirectActionLimit(
  input: AndroidHeaderActionBudgetOptions,
): number {
  const fontScale = Math.max(1, Math.min(input.fontScale ?? 1, 1.4));
  const slotWidth = resolveHeaderSlotWidth(input.slotWidth);
  const leadingSlots = input.leadingSlotCount ?? (input.hasLeading ? 1 : 0);
  const trailingSlots = input.trailingSlotCount ?? 0;
  const chromeWidth = (leadingSlots + trailingSlots) * slotWidth;
  const effectiveWidth = input.width / fontScale - chromeWidth;
  let tierCap = 1;
  if (input.width >= 560 && effectiveWidth >= 420) tierCap = 3;
  else if (input.width >= 420 && effectiveWidth >= 280) tierCap = 2;

  const overflowReserve = input.hasOverflowMenu === false ? slotWidth : 0;
  const minTitleWidth = ANDROID_HEADER_MIN_TITLE_WIDTH * fontScale;
  const availableForDirect = input.width - chromeWidth - overflowReserve - minTitleWidth;
  const physicalCap = Math.max(0, Math.floor(availableForDirect / slotWidth));
  return Math.min(tierCap, physicalCap);
}

export function splitAndroidHeaderActions<Action extends { readonly overflowOnly?: boolean }>(
  actions: ReadonlyArray<Action>,
  widthOrOptions: boolean | AndroidHeaderActionBudgetOptions,
) {
  const inline = actions.filter((action) => !action.overflowOnly);
  const hasOverflowOnly = inline.length < actions.length;
  let directCount: number;
  if (typeof widthOrOptions === "boolean") {
    directCount = actions.length > 2 ? (widthOrOptions ? 3 : 1) : inline.length;
  } else {
    const fontScale = Math.max(1, Math.min(widthOrOptions.fontScale ?? 1, 1.4));
    const slotWidth = resolveHeaderSlotWidth(widthOrOptions.slotWidth);
    const leadingSlots = widthOrOptions.leadingSlotCount ?? (widthOrOptions.hasLeading ? 1 : 0);
    const trailingSlots = widthOrOptions.trailingSlotCount ?? 0;
    const chromeWidth = (leadingSlots + trailingSlots) * slotWidth;
    const effectiveWidth = widthOrOptions.width / fontScale - chromeWidth;
    const minTitleWidth = ANDROID_HEADER_MIN_TITLE_WIDTH * fontScale;
    const createsNewOverflowSlot = widthOrOptions.hasOverflowMenu === false;

    if (inline.length === 0) {
      directCount = 0;
    } else if (inline.length === 1 && !hasOverflowOnly && createsNewOverflowSlot) {
      // Never wrap a single inline action in a standalone overflow button: both take one slot.
      directCount = 1;
    } else {
      const tierCap =
        actions.length <= 2
          ? effectiveWidth < 180
            ? 1
            : inline.length
          : resolveAndroidHeaderDirectActionLimit(widthOrOptions);
      const maxCandidate = Math.min(inline.length, tierCap);
      directCount = 0;
      for (let candidate = maxCandidate; candidate >= 1; candidate -= 1) {
        const needsNewOverflow =
          createsNewOverflowSlot && (candidate < inline.length || hasOverflowOnly);
        const actionSlots = candidate + (needsNewOverflow ? 1 : 0);
        if (widthOrOptions.width - chromeWidth - actionSlots * slotWidth >= minTitleWidth) {
          directCount = candidate;
          break;
        }
      }
    }
  }
  const visibleActions = inline.slice(0, directCount);
  return {
    visibleActions,
    overflowActions: actions.filter((action) => !visibleActions.includes(action)),
  };
}

/**
 * Merges collapsed Android header actions into an optional trailing overflow `AppBarMenu`
 * using disjoint generated IDs (`o:<n>` and `m:<n>`) so arbitrary caller IDs (including
 * nested subactions or literal `"o:0"` strings) can never collide or invoke disabled actions.
 */
export function mergeAndroidHeaderOverflowMenu(
  overflowActions: ReadonlyArray<AndroidHeaderOverflowAction>,
  menu?: AppBarMenu,
): {
  readonly actions: MenuAction[];
  readonly title: string | undefined;
  readonly accessibilityLabel: string;
  readonly icon: AppBarMenu["icon"];
  readonly dispatch: (eventId: string) => boolean;
} {
  const handlers = new Map<string, () => void>();
  const callerEntries: Array<{ readonly onPress: () => void; readonly selected: boolean }> = [];
  const collectCallerEntries = (items: ReadonlyArray<AppBarMenuItem>) => {
    for (const item of items) {
      if ("items" in item) {
        collectCallerEntries(item.items);
      } else {
        callerEntries.push({ onPress: item.onPress, selected: Boolean(item.selected) });
      }
    }
  };
  if (menu) {
    collectCallerEntries(menu.items);
  }
  const dedupedOverflowActions = overflowActions.filter(
    (action) =>
      !callerEntries.some(
        (entry) =>
          entry.onPress === action.onPress && entry.selected === Boolean(action.selected),
      ),
  );
  const overflowMenuActions: MenuAction[] = dedupedOverflowActions.map((action, index) => {
    const id = `o:${index}`;
    const isDisabled = Boolean(action.disabled || action.loading);
    if (!isDisabled) {
      handlers.set(id, action.onPress);
    }
    return {
      id,
      title: action.accessibilityLabel,
      subtitle: action.subtitle,
      state: action.selected ? "on" : undefined,
      attributes: {
        disabled: isDisabled,
        destructive: Boolean(action.destructive),
      },
    };
  });

  let seq = 0;
  const remapItems = (items: ReadonlyArray<AppBarMenuItem>): MenuAction[] =>
    items.flatMap((item): MenuAction[] => {
      if ("items" in item) {
        if (item.inline && !item.title) {
          return remapItems(item.items);
        }
        const groupId = `g:${seq++}`;
        return [
          {
            id: groupId,
            title: item.title ?? "",
            image: item.icon,
            subactions: remapItems(item.items),
          },
        ];
      }
      const id = `m:${seq++}`;
      if (!item.disabled) {
        handlers.set(id, item.onPress);
      }
      return [
        {
          id,
          title: item.title,
          subtitle: item.subtitle,
          image: item.icon,
          state: item.selected ? "on" : undefined,
          attributes: item.disabled ? { disabled: true } : undefined,
        },
      ];
    });

  const callerMenuActions = menu ? remapItems(menu.items) : [];
  return {
    actions: [...overflowMenuActions, ...callerMenuActions],
    title: menu ? (menu.status ?? menu.title) : undefined,
    accessibilityLabel: menu?.title ?? "More actions",
    icon: menu?.icon ?? "ellipsis",
    dispatch: (eventId: string) => {
      const handler = handlers.get(eventId);
      if (!handler) return false;
      handler();
      return true;
    },
  };
}
