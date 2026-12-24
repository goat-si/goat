import { cva, type VariantProps } from "class-variance-authority";

import { cn } from "~/lib/utils";
import "./empty.css";

const emptySizeClassName = {
  compact:
    "min-h-64 gap-4 p-6 md:p-10 [&_[data-slot=empty-media]]:mb-0 [&_[data-slot=empty-title]]:text-[1.0625rem] [&_[data-slot=empty-title]]:leading-6 [&_[data-slot=empty-description]]:text-[max(12px,0.8125rem)] [&_[data-slot=empty-description]]:leading-[1.125rem]",
  default: "gap-6 p-6 md:p-12",
  hero: "gap-6 p-6 md:p-12 [&_[data-slot=empty-title]]:text-2xl sm:[&_[data-slot=empty-title]]:text-3xl",
} as const;

function Empty({
  className,
  size = "default",
  ...props
}: React.ComponentProps<"div"> & { size?: keyof typeof emptySizeClassName }) {
  return (
    <div
      className={cn(
        "flex min-w-0 flex-1 flex-col items-center justify-center text-balance text-center",
        emptySizeClassName[size],
        className,
      )}
      data-slot="empty"
      {...props}
    />
  );
}

function EmptyHeader({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div
      className={cn("flex max-w-sm flex-col items-center text-center", className)}
      data-slot="empty-header"
      {...props}
    />
  );
}

const emptyMediaVariants = cva(
  "flex shrink-0 items-center justify-center [&_svg]:pointer-events-none [&_svg]:shrink-0",
  {
    defaultVariants: {
      variant: "default",
    },
    variants: {
      variant: {
        default: "bg-transparent",
        icon: "text-(--fg-faint) [&_svg:not([class*='size-'])]:size-6",
      },
    },
  },
);

function EmptyMedia({
  className,
  variant = "default",
  children,
  ...props
}: React.ComponentProps<"div"> & VariantProps<typeof emptyMediaVariants>) {
  return (
    <div
      className={cn("mb-4", emptyMediaVariants({ variant }), className)}
      data-slot="empty-media"
      data-variant={variant}
      {...props}
    >
      {children}
    </div>
  );
}

function EmptyTitle({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div className={cn("font-semibold text-xl", className)} data-slot="empty-title" {...props} />
  );
}

function EmptyDescription({ className, ...props }: React.ComponentProps<"p">) {
  return (
    <div
      className={cn(
        "text-muted-foreground text-[max(12px,0.875rem)] [&>a:hover]:text-primary [&>a]:underline [&>a]:underline-offset-4 [[data-slot=empty-title]+&]:mt-1 [[data-slot=empty-description]+&]:mt-1",
        className,
      )}
      data-slot="empty-description"
      {...props}
    />
  );
}

function EmptyContent({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div
      className={cn(
        "flex w-full min-w-0 max-w-sm flex-col items-center gap-4 text-balance text-[max(12px,0.875rem)]",
        className,
      )}
      data-slot="empty-content"
      {...props}
    />
  );
}

/**
 * The one empty state of a page (inbox, threads, terminals, artifacts, media): a face or an icon, a name, one sentence
 * and at most one next action below them. No tile, no frame: the page around it keeps its shape (DESIGN.md PHIL-04).
 */
function EmptyState({
  icon,
  title,
  titleAs: Title = "p",
  description,
  wide = false,
  children,
  className,
  ...props
}: Omit<React.ComponentProps<"div">, "title"> & {
  icon: React.ReactNode;
  title: React.ReactNode;
  titleAs?: "p" | "h1" | "h2";
  description?: React.ReactNode;
  /** Room for an action that wraps, such as Media's three ideas. */
  wide?: boolean;
  /** The next action. */
  children?: React.ReactNode;
}) {
  return (
    <div data-slot="empty-state" data-wide={wide ? "" : undefined} className={cn("goat2-empty", className)} {...props}>
      <span data-slot="empty-media" className="goat2-empty-icon">
        {icon}
      </span>
      <Title data-slot="empty-title" className="goat2-empty-title">
        {title}
      </Title>
      {description ? (
        <p data-slot="empty-description" className="goat2-empty-sentence">
          {description}
        </p>
      ) : null}
      {children ? <div className="goat2-empty-action">{children}</div> : null}
    </div>
  );
}

/** The line an empty list shows inside its own frame, where its first row would start. */
function EmptyList({ className, ...props }: React.ComponentProps<"p">) {
  return (
    <p
      role="status"
      data-slot="empty-list"
      className={cn("goat2-empty-list", className)}
      {...props}
    />
  );
}

export { Empty, EmptyState, EmptyList, EmptyHeader, EmptyTitle, EmptyDescription, EmptyContent, EmptyMedia };
