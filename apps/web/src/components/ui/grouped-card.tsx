import type { ComponentProps } from "react";

import { cn } from "~/lib/utils";

/**
 * A grouped card: one step lighter than the page floor it sits on, without a border. A hairline divides its children
 * and starts at their text (--card-inset is the rows' own side padding). It is painted, so rows keep their position
 * and their 1px.
 */
export function GroupedCard({
  variant = "grouped",
  divided = true,
  className,
  ...props
}: ComponentProps<"div"> & {
  variant?: "grouped" | "plain";
  divided?: boolean;
}) {
  return (
    <div
      data-slot="grouped-card"
      {...props}
      className={cn(
        "relative overflow-visible text-foreground",
        variant === "grouped"
          ? "rounded-(--radius-card) bg-(--surface-card) [outline:var(--card-outline)] -outline-offset-1"
          : "space-y-1",
        variant === "grouped" &&
          divided &&
          "[--card-inset:0.75rem] sm:[--card-inset:1rem] *:not-first:border-t *:not-first:border-t-transparent! *:not-first:[background-image:linear-gradient(var(--border-subtle),var(--border-subtle))] *:not-first:[background-origin:border-box] *:not-first:[background-position:top_center] *:not-first:[background-repeat:no-repeat] *:not-first:[background-size:calc(100%-2*var(--card-inset))_1px] [&>[data-slot=settings-row]]:rounded-none",
        className,
      )}
    />
  );
}
