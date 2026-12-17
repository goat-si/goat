import type { ComponentProps } from "react";

import { cn } from "~/lib/utils";

/**
 * A grouped inset card: one step above the surface it sits on, with a hairline border and a row
 * divider between its children. Settings, the bot's home and its library draw the same card.
 */
export function GroupedCard({
  variant = "grouped",
  divided = true,
  radius = "md",
  className,
  ...props
}: ComponentProps<"div"> & {
  variant?: "grouped" | "plain";
  divided?: boolean;
  /** A settings-height group, or the larger corner a panel's cards draw. */
  radius?: "md" | "lg";
}) {
  return (
    <div
      data-slot="grouped-card"
      {...props}
      className={cn(
        "relative overflow-visible text-foreground",
        variant === "grouped"
          ? cn(
              "border border-transparent! bg-[var(--surface-code-well)]! shadow-none! dark:border-[var(--border-subtle)]!",
              radius === "lg" ? "rounded-[14px]" : "rounded-[12px]",
            )
          : "space-y-1",
        variant === "grouped" &&
          divided &&
          "*:not-first:border-t *:not-first:border-[var(--border-subtle)] [&>[data-slot=settings-row]]:rounded-none",
        className,
      )}
    />
  );
}
