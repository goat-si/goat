// GOAT 2 seam (lane F, owner 2026-11-29): the thread-mode title bar controls from GOAT v1, in the owner's order: sidebar
// toggle, back, forward, GOAT logo (v1 puts the logo before back/forward; recorded GOAT 2 delta). Sidebar collapsed: the
// horns only (owner). The sidebar column's own top row keeps the bell and the needs-you count on the right.
// - SidebarTrigger: markup copied verbatim from v1 components/ui/sidebar.tsx:447-469 @916b5cc; GOAT 2 has no v1
//   SidebarProvider, so the open state and the toggle come from GOAT 2's ui-state.
// - back / forward: the lifted v1 HistoryNavigationButtons (v1 navigationHistory over window.history; GOAT 2 records
//   each place the person goes as a history entry, apps/web/src/ui-state/history.ts).
// - logo: v1 SidebarChrome.tsx:221-236 SidebarBrandMark (verbatim) inside v1 SidebarBrand's link classes
//   (SidebarChrome.tsx:146-168, "collapsed" placement); it opens the GOAT bot home.
// Listed in docs/PROVENANCE.md.
import type { HTMLAttributes } from "react";
import { Button } from "../../components/ui/button.tsx";
import { BellIcon, PanelLeftCloseIcon, PanelLeftIcon } from "../../components/solar/index.tsx";
import { HistoryNavigationButtons } from "../../components/sidebar/HistoryNavigationButtons.tsx";
import { GoatWordmark } from "../../components/GoatWordmark.tsx";
import { cn } from "../../lib/utils.ts";

function SidebarTrigger({ isOpen, onToggle }: { isOpen: boolean; onToggle: () => void }) {
  return (
    <Button
      className={cn(
        "size-[var(--workspace-titlebar-control-size)]! [-webkit-app-region:no-drag]",
      )}
      data-sidebar="trigger"
      data-slot="sidebar-trigger"
      aria-pressed={isOpen}
      aria-label="Toggle main sidebar"
      onClick={() => onToggle()}
      size="icon"
      variant="ghost"
    >
      {isOpen ? <PanelLeftCloseIcon className="size-4" /> : <PanelLeftIcon className="size-4" />}
      <span className="sr-only">Toggle Sidebar</span>
    </Button>
  );
}

function SidebarBrandMark({ wordmark }: { wordmark: boolean }) {
  if (!wordmark) return <GoatWordmark aria-hidden className="size-4 shrink-0" />;
  return (
    // Center the visible capitals, without the font's ascender/descender space.
    // Padding keeps ascenders and round-letter overshoot inside the truncation clip.
    <span className="inline-flex min-w-0 items-center gap-1.5 text-sm">
      <GoatWordmark aria-hidden className="size-4 shrink-0" />
      <span
        className={cn(
          // oxlint-disable-next-line shadcn/no-arbitrary-values -- Brand letter spacing follows the approved wordmark.
          "font-brand truncate font-bold tracking-[0.04em] [text-box:trim-both_cap_alphabetic] supports-[text-box:trim-both_cap_alphabetic]:py-1",
          "text-foreground",
        )}
      >
        GOAT
      </span>
    </span>
  );
}

export function ThreadTitlebarControls(props: {
  readonly sidebarOpen: boolean;
  readonly onToggleSidebar: () => void;
  readonly onOpenGoat: () => void;
}) {
  return (
    <div data-thread-titlebar="" className="flex h-[var(--workspace-topbar-height)] items-center gap-1">
      <SidebarTrigger isOpen={props.sidebarOpen} onToggle={props.onToggleSidebar} />
      <HistoryNavigationButtons />
      <a
        href="#"
        aria-label="GOAT"
        data-goat-brand=""
        onClick={(event) => {
          event.preventDefault();
          props.onOpenGoat();
        }}
        className={cn(
          "relative z-10 h-7 w-fit min-w-0 max-w-full shrink-0 items-center overflow-hidden rounded-md px-1.5 outline-hidden ring-ring focus-visible:ring-2 focus-visible:ring-inset",
          "pointer-events-auto flex [-webkit-app-region:no-drag]",
          "text-foreground",
        )}
      >
        <SidebarBrandMark wordmark={props.sidebarOpen} />
      </a>
    </div>
  );
}

/** The bell and the needs-you count at the right of the thread sidebar's top row (owner 2026-11-29, structure/71). */
export function ThreadSidebarBell(props: { readonly count: number; readonly bell: HTMLAttributes<HTMLButtonElement> }) {
  return (
    <div data-thread-sidebar-bell="" className="flex h-[var(--workspace-topbar-height)] items-center justify-end gap-1 pr-3">
      <Button size="icon-sm" variant="ghost" aria-label="Notifications" {...props.bell}>
        <BellIcon className="size-4" />
      </Button>
      {props.count > 0 ? <span className="text-xs tabular-nums text-muted-foreground">{props.count}</span> : null}
    </div>
  );
}
