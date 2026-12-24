// A two-line thread row drawn in the arrangement of layout.sidebarRowSlots. Loaded only when there is one. The status and
// the row's actions are not items: they always end the first line.
import type { ReactNode } from "react";
import { cn } from "../lib/utils";
import { readRowSlots, ROW_SLOT_LINES, type RowSlotItemId } from "./sidebarRowSlots.ts";

export type SidebarRowSlotValues = Readonly<Partial<Record<RowSlotItemId, (option: string | null) => ReactNode>>>;

export default function SidebarRowSlotLines(props: {
  readonly slots: unknown;
  readonly values: SidebarRowSlotValues;
  readonly status: ReactNode;
  /** The usual row, for a value that is no arrangement at all. */
  readonly fallback: ReactNode;
}) {
  const slots = readRowSlots(props.slots);
  if (!slots) return props.fallback;
  const lines = ROW_SLOT_LINES.filter((line) => slots[line].length > 0 || (line !== "top" && slots.keep.includes(line)));
  return lines.map((line, index) => (
    <div
      key={line}
      data-sidebar-row-line={line}
      className={cn(
        // Facts are quiet on every line. The title brings its own ink and size.
        "flex min-w-0 items-center gap-1.5 text-xs text-secondary-label",
        index === 0 ? "min-h-5" : "mt-0.5 min-h-4",
        // A line without a value to show takes no height, unless the arrangement keeps it.
        index > 0 && !(line !== "top" && slots.keep.includes(line)) && "[&:not(:has([data-sidebar-row-item]:not(:empty)))]:hidden",
      )}
    >
      <div className="flex min-w-0 flex-1 items-center gap-1.5">
        {slots[line].map((item, position) =>
          item.id === "spacer" ? (
            // oxlint-disable-next-line react/no-array-index-key -- spacers are alike and only their place tells them apart
            <span key={`spacer-${position}`} aria-hidden className="min-w-0 flex-1" />
          ) : (
            <span
              key={item.id}
              data-sidebar-row-item={item.id}
              className={cn(
                "inline-flex min-w-0 items-center gap-1.5 empty:hidden",
                item.id === "title" && "flex-[1_1_60%] [&>span]:text-sm",
                // Important, because sidebar.css keeps every row title on one line.
                item.id === "title" && item.option === "wrap" && "[&>span[dir]]:whitespace-normal! [&>span[dir]]:wrap-anywhere",
              )}
            >
              {props.values[item.id]?.(item.option)}
            </span>
          ),
        )}
      </div>
      {index === 0 ? props.status : null}
    </div>
  ));
}
