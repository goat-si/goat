import type { ComponentProps } from "react";

import { cn } from "~/lib/utils";
import "./recessedPrecisionChat.css";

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
        "[--chat-composer-drawer-inset:var(--composer-attached-inset,1.375rem)]",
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
        "relative z-10 w-full rounded-(--radius-composer) border border-(--border-bevel-inner) bg-(--surface-bevel-inner)",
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
        "group relative z-10 rounded-[max(0px,calc(var(--radius-composer)-1px))]",
        // The same single-layer card as Host; the 1px rim is a ring so moving the card does not shift layout. The corner is
        // one rim smaller than Host, so the outer edge is --radius-composer in both places.
        "group-has-data-[composer-banner-surface=attached]/composer-surface:bg-(--surface-bevel-inner) group-has-data-[composer-banner-surface=attached]/composer-surface:shadow-[0_0_0_1px_var(--border-bevel-inner),inset_0_1px_0_var(--bevel-highlight),var(--composer-float)]",
        "group-has-data-[composer-banner-surface=attached]/composer-surface:**:data-[chat-composer-mobile-collapsed=true]:min-h-[calc(1rem+1px)]",
        className,
      )}
      {...props}
    />
  );
}

// Compact sub-tray tucked under the composer card (never a tall hanging drawer). It reaches 8px behind the card, so the
// card's round bottom corners never show a gap beside it. The padding gives that reach back, so the row does not move.
function ContextStrip({ className, ...props }: ComponentProps<"div">) {
  return (
    <div
      data-slot="composer-context-strip"
      className={cn(
        "group/composer-context relative isolate mx-auto -mt-2 flex min-h-[calc(25px+--spacing(2))] w-[calc(100%-28px)] items-center gap-1 overflow-x-clip overflow-y-visible rounded-b-[max(0px,calc(var(--radius-composer)-4px))] border border-t-0 border-transparent bg-(--surface-row-hover) px-2.5 pt-[calc(--spacing(2.5)-1px)] pb-0.5",
        className,
      )}
      {...props}
    />
  );
}

export const ComposerSurface = { Shell, Host, Main, ContextStrip };
