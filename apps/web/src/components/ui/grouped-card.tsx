import type { ComponentProps } from "react";

import { cn } from "~/lib/utils";

/** Paint dividers at the text inset so they take no space and leave rows in place. */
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
