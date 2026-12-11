import type { ComponentProps } from "react";

import { cn } from "~/lib/utils";

function Shell({
  contextStrip = false,
  className,
  ...props
}: ComponentProps<"div"> & { contextStrip?: boolean }) {
  return (
    <div
      data-slot="composer-shell"
      data-with-context={contextStrip || undefined}
      className={cn(
        "@container/composer-surface group/composer-surface relative isolate mx-auto w-full max-w-(--chat-content-max-width)",
        // GOAT 1's inset for banners attached above the card (ComposerBanner.Attachment width; the dock sets it to 0).
        "[--chat-composer-drawer-inset:1.375rem]",
        className,
      )}
      {...props}
    />
  );
}

function Host({ className, ...props }: ComponentProps<"div">) {
  return (
    <div
      data-slot="composer-host"
      className={cn(
        "relative z-10 w-full rounded-[14px] border border-(--border-bevel-inner) bg-(--surface-bevel-inner)",
        "shadow-[inset_0_1px_0_var(--bevel-highlight),var(--composer-float)]",
        // GOAT 1 parity: with a banner attached above (queue, goal, tasks) the card moves to Main, so the banner sits
        // on top of the card instead of inside it and the card keeps its height.
        "group-has-data-[composer-banner-surface=attached]/composer-surface:border-transparent group-has-data-[composer-banner-surface=attached]/composer-surface:bg-transparent group-has-data-[composer-banner-surface=attached]/composer-surface:shadow-none",
        className,
      )}
      {...props}
    />
  );
}

function Main({ className, ...props }: ComponentProps<"div">) {
  return (
    <div
      data-chat-composer-main-surface="true"
      className={cn(
        "group relative z-10 rounded-[14px]",
        // The same single-layer card as Host; the 1px rim is a ring so moving the card does not shift layout.
        "group-has-data-[composer-banner-surface=attached]/composer-surface:bg-(--surface-bevel-inner) group-has-data-[composer-banner-surface=attached]/composer-surface:shadow-[0_0_0_1px_var(--border-bevel-inner),inset_0_1px_0_var(--bevel-highlight),var(--composer-float)]",
        "group-has-data-[composer-banner-surface=attached]/composer-surface:**:data-[chat-composer-mobile-collapsed=true]:min-h-[calc(1rem+1px)]",
        className,
      )}
      {...props}
    />
  );
}

// Compact sleek sub-tray tucked flush under the 14px tactile composer card (never a tall hanging drawer).
function ContextStrip({ className, ...props }: ComponentProps<"div">) {
  return (
    <div
      data-slot="composer-context-strip"
      className={cn(
        "group/composer-context relative isolate mx-auto -mt-px flex min-h-[26px] w-[calc(100%-28px)] items-center gap-1 overflow-x-clip overflow-y-visible rounded-b-[10px] border border-t-0 border-(--border-bevel-inner) bg-(--surface-sidebar) px-2.5 py-0.5",
        className,
      )}
      {...props}
    />
  );
}

export const ComposerSurface = { Shell, Host, Main, ContextStrip };
