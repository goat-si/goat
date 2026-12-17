import { cva, type VariantProps } from "class-variance-authority";

import { cn } from "~/lib/utils";

// Calm reduced-motion-safe static skeleton surface (INV-10: zero per-bar infinite shimmer loops).
const skeletonVariants = cva("bg-[var(--surface-code-well)] dark:bg-muted-foreground/15", {
  variants: {
    shape: {
      block: "rounded-sm",
      card: "rounded-lg",
      pill: "rounded-full",
    },
  },
  defaultVariants: { shape: "block" },
});

function Skeleton({
  className,
  shape,
  ...props
}: React.ComponentProps<"div"> & VariantProps<typeof skeletonVariants>) {
  return (
    <div className={cn(skeletonVariants({ shape }), className)} data-slot="skeleton" {...props} />
  );
}

export { Skeleton };
