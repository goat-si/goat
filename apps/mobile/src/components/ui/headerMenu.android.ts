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
 * crowding the title, accounting for leading/trailing chrome slots and system font scaling.
 */
export function resolveAndroidHeaderDirectActionLimit(
  input: AndroidHeaderActionBudgetOptions,
): number {
  const fontScale = Math.max(1, Math.min(input.fontScale ?? 1, 1.4));
  const leadingSlots = input.leadingSlotCount ?? (input.hasLeading ? 1 : 0);
  const chromeWidth = leadingSlots * 48 + (input.trailingSlotCount ?? 0) * 48;
  const effectiveWidth = input.width / fontScale - chromeWidth;
  if (input.width >= 560 && effectiveWidth >= 420) return 3;
  if (input.width >= 420 && effectiveWidth >= 280) return 2;
  if (effectiveWidth < 180) return 1;
  return 1;
}

export function splitAndroidHeaderActions<Action extends { readonly overflowOnly?: boolean }>(
  actions: ReadonlyArray<Action>,
  widthOrOptions: boolean | AndroidHeaderActionBudgetOptions,
) {
  const inline = actions.filter((action) => !action.overflowOnly);
  let directCount: number;
  if (typeof widthOrOptions === "boolean") {
    directCount = actions.length > 2 ? (widthOrOptions ? 3 : 1) : inline.length;
  } else {
    const fontScale = Math.max(1, Math.min(widthOrOptions.fontScale ?? 1, 1.4));
    const leadingSlots = widthOrOptions.leadingSlotCount ?? (widthOrOptions.hasLeading ? 1 : 0);
    const chromeWidth = leadingSlots * 48 + (widthOrOptions.trailingSlotCount ?? 0) * 48;
    const effectiveWidth = widthOrOptions.width / fontScale - chromeWidth;
    if (effectiveWidth < 180) {
      directCount = Math.min(inline.length, 1);
    } else if (actions.length <= 2) {
      directCount = inline.length;
    } else {
      directCount = resolveAndroidHeaderDirectActionLimit(widthOrOptions);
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
  const overflowMenuActions: MenuAction[] = overflowActions.map((action, index) => {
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
