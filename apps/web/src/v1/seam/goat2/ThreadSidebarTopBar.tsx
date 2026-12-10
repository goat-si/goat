// GOAT 2 seam (lane F, owner 2026-11-29): the thread-mode title bar controls from GOAT v1, in the owner's order: sidebar
// toggle, back, forward, GOAT logo (v1 puts the logo before back/forward; recorded GOAT 2 delta). Sidebar collapsed: the
// horns sit beside Forward. Expanding the sidebar anchors the horns to its far edge.
// - SidebarTrigger: markup copied verbatim from v1 components/ui/sidebar.tsx:447-469 @916b5cc, with v1's tooltip
//   wrapper (AppSidebarLayout.tsx:405-418; "Toggle main sidebar (⌘B)"); GOAT 2 has no v1 SidebarProvider, so the open
//   state and the toggle come from GOAT 2's ui-state.
// - back / forward: the lifted v1 HistoryNavigationButtons (v1 navigationHistory over window.history; GOAT 2 records
//   each place the person goes as a history entry, apps/web/src/ui-state/history.ts).
// - width: v1's rule (components/threadSidebarWidth.ts, lifted unchanged): 256px by default and never narrower than
//   the header, measured by an invisible copy of the open row like v1's SidebarBrandWidthProbe (SidebarChrome.tsx:102-137,
//   w-max + pr-3). v1's drag-to-resize and stored width come with AppSidebarLayout; until then the default applies.
// - logo: v1 SidebarChrome.tsx:221-236 SidebarBrandMark (verbatim) inside v1 SidebarBrand's link classes
//   (SidebarChrome.tsx:146-168, "collapsed" placement); it opens the GOAT bot home.
// Listed in docs/PROVENANCE.md.
import { useState, useSyncExternalStore, type ComponentProps, type ReactNode } from "react";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../components/ui/tooltip.tsx";
import { Button } from "../../components/ui/button.tsx";
import { PanelLeftCloseIcon, PanelLeftIcon } from "../../components/solar/index.tsx";
import { HistoryNavigationButtons } from "../../components/sidebar/HistoryNavigationButtons.tsx";
import { GoatWordmark } from "../../components/GoatWordmark.tsx";
import { observeResize } from "../../lib/observeResize.ts";
import { cn } from "../../lib/utils.ts";
import { useWebT } from "../../../i18n/index.ts";
import { modShortcutLabel } from "../../../ui-state/shortcuts.ts";
import {
  clampThreadSidebarWidth,
  resolveInitialThreadSidebarWidth,
  resolveThreadSidebarMaximumWidth,
  resolveThreadSidebarMinimumWidth,
  THREAD_SIDEBAR_WIDTH_STORAGE_KEY,
} from "../../components/threadSidebarWidth.ts";

function SidebarTrigger({ isOpen, onToggle, className, onClick, disabled, ...props }: ComponentProps<typeof Button> & { isOpen: boolean; onToggle: () => void }) {
  const t = useWebT();
  return (
    <Button
      className={cn(
        "size-[var(--chrome-control-size)]! [-webkit-app-region:no-drag]",
        className,
      )}
      data-sidebar="trigger"
      data-slot="sidebar-trigger"
      aria-pressed={isOpen}
      disabled={disabled}
      onClick={(event) => {
        onClick?.(event);
        if (!disabled) onToggle();
      }}
      size="icon"
      variant="ghost"
      {...props}
    >
      {isOpen ? <PanelLeftCloseIcon className="size-4" /> : <PanelLeftIcon className="size-4" />}
      <span className="sr-only">{t("sidebar.topBar.toggleSidebar")}</span>
    </Button>
  );
}

function SidebarBrandMark() {
  return <GoatWordmark aria-hidden className="size-4 shrink-0" />;
}

function hasNavigationApi(): boolean {
  return typeof window !== "undefined" && (window as { navigation?: unknown }).navigation != null;
}

// v1 AppSidebarLayout.tsx:85-92: the viewport width, so the maximum follows window resizes.
function subscribeToViewportWidth(onChange: () => void): () => void {
  window.addEventListener("resize", onChange);
  return () => window.removeEventListener("resize", onChange);
}
function readViewportWidth(): number {
  return window.innerWidth;
}

export function ThreadTitlebarControls(props: {
  readonly sidebarOpen: boolean;
  readonly onToggleSidebar: () => void;
  readonly onOpenGoat: () => void;
  /** Open sidebar: the row's width (to the sidebar's right edge) so the GOAT logo aligns flush to the sidebar edge. */
  readonly width?: number | undefined;
  /** Retained for caller compatibility; topbar brand renders logo SVG only (no text wordmark). */
  readonly wordmark?: boolean | undefined;
  /** Fill available horizontal width inside a flex container (shared TopBar). */
  readonly fill?: boolean | undefined;
  /** Disable the sidebar toggle on screens that have no sidebar (Inbox, Usage). */
  readonly sidebarToggleDisabled?: boolean | undefined;
  /** Width probe copy: inert, no ids. */
  readonly probe?: boolean | undefined;
}) {
  const alignLogoEnd = Boolean(props.fill || props.width !== undefined || props.sidebarOpen);
  const t = useWebT();
  if (props.probe) {
    return (
      <div className="flex h-[var(--workspace-topbar-height)] min-w-0 items-center gap-[var(--chrome-control-gap)]">
        <span className="size-[var(--chrome-control-size)] shrink-0" />
        {hasNavigationApi() ? (
          <div className="flex items-center gap-[var(--chrome-control-gap)]">
            <span className="size-[var(--chrome-control-size)] shrink-0" />
            <span className="size-[var(--chrome-control-size)] shrink-0" />
          </div>
        ) : null}
        <span className={cn("inline-flex size-[var(--chrome-control-size)] justify-center min-w-0 max-w-full shrink-0 items-center overflow-hidden rounded-md", alignLogoEnd && "ml-auto")}>
          <SidebarBrandMark />
        </span>
      </div>
    );
  }
  return (
    <div
      data-thread-titlebar=""
      className={cn("flex h-[var(--workspace-topbar-height)] min-w-0 items-center gap-[var(--chrome-control-gap)]", props.fill && "w-full")}
      style={props.width ? { width: props.width } : undefined}
    >
      <Tooltip>
        <TooltipTrigger
          render={
            <SidebarTrigger
              isOpen={props.sidebarOpen}
              disabled={props.sidebarToggleDisabled}
              onToggle={props.onToggleSidebar}
              aria-label={t("sidebar.topBar.toggleMainSidebar")}
            />
          }
        />
        <TooltipPopup side="bottom">{t("sidebar.topBar.toggleMainSidebarTooltip", { shortcut: modShortcutLabel("B") })}</TooltipPopup>
      </Tooltip>
      {/* The lifted navigationHistory reads the Navigation API (Electron's Chromium has it); without it there is no
          back / forward (v1: "Only for Electron"). */}
      {hasNavigationApi() ? (
        <div data-topbar-history="" className="contents">
          <HistoryNavigationButtons />
        </div>
      ) : null}
      <a
        href="#"
        aria-label={t("sidebar.topBar.openGoatBot")}
        data-goat-brand=""
        onClick={(event) => {
          event.preventDefault();
          props.onOpenGoat();
        }}
        className={cn(
          "relative z-10 size-[var(--chrome-control-size)] justify-center min-w-0 max-w-full shrink-0 items-center overflow-hidden rounded-md outline-hidden ring-ring focus-visible:ring-2 focus-visible:ring-inset",
          "pointer-events-auto flex [-webkit-app-region:no-drag]",
          "text-foreground hover:bg-accent",
          alignLogoEnd && "ml-auto",
        )}
      >
        <SidebarBrandMark />
      </a>
    </div>
  );
}

const DEFAULT_SIDEBAR_WIDTH = resolveInitialThreadSidebarWidth(null);
const SIDEBAR_MIN_FLOOR_PX = 168;
const SIDEBAR_MAX_CEILING_PX = 480;

const sidebarWidthListeners = new Set<() => void>();
let memoryFallbackSidebarWidth: number | null = null;
let storageWriteFailed = false;

function emitSidebarWidthChange(): void {
  for (const listener of sidebarWidthListeners) listener();
}

function subscribeStoredSidebarWidth(listener: () => void): () => void {
  sidebarWidthListeners.add(listener);
  const onStorage = (event: StorageEvent) => {
    if (event.key === null || event.key === THREAD_SIDEBAR_WIDTH_STORAGE_KEY) listener();
  };
  if (typeof window !== "undefined") window.addEventListener("storage", onStorage);
  return () => {
    sidebarWidthListeners.delete(listener);
    if (typeof window !== "undefined") window.removeEventListener("storage", onStorage);
  };
}

function readStoredSidebarWidth(): number | null {
  if (typeof window === "undefined") return memoryFallbackSidebarWidth;
  try {
    const raw = window.localStorage.getItem(THREAD_SIDEBAR_WIDTH_STORAGE_KEY);
    if (raw !== null && raw.trim() !== "") {
      const parsed = Number(raw);
      if (Number.isFinite(parsed)) {
        storageWriteFailed = false;
        return parsed;
      }
    }
    return storageWriteFailed ? memoryFallbackSidebarWidth : null;
  } catch {
    return memoryFallbackSidebarWidth;
  }
}

function writeStoredSidebarWidth(width: number): void {
  const rounded = Math.round(width);
  memoryFallbackSidebarWidth = rounded;
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(THREAD_SIDEBAR_WIDTH_STORAGE_KEY, String(rounded));
      storageWriteFailed = false;
    } catch {
      // Private mode / quota errors keep the in-memory fallback so dragging doesn't snap back.
      storageWriteFailed = true;
    }
  }
  emitSidebarWidthChange();
}

/**
 * Persisted, clamped second-sidebar width shared across Threads, Bots, and Settings (G23 Item B / Issue #1):
 * reads/writes `chat_thread_sidebar_width` via lifted `threadSidebarWidth.ts`, keeping v1's 640px main-content
 * reserve (`resolveThreadSidebarMaximumWidth`, capped at 480px) and never narrower than `minWidth` floor or the
 * measured title-bar row.
 */
export function useThreadSidebarWidth(input: {
  /** Space before the row inside the sidebar column (the traffic-light inset). */
  readonly insetLeft: number;
  /** The rail's width; the sidebar and main pane share the viewport minus the rail (v1 AppSidebarLayout.tsx:464). */
  readonly railWidth: number;
  /** Deprecated: topbar bell has been removed; accepted optionally for caller compatibility. */
  readonly bellCount?: number | undefined;
  /** Optional minimum width floor (defaults to 168px). */
  readonly minWidth?: number;
}): {
  readonly width: number;
  readonly minWidth: number;
  readonly maxWidth: number;
  readonly setWidth: (next: number) => void;
  readonly resetWidth: () => void;
  readonly collapsedInset: number;
  readonly probe: ReactNode;
} {
  const [rowWidth, setRowWidth] = useState(0);
  const [collapsedRowWidth, setCollapsedRowWidth] = useState(0);
  const viewportWidth = useSyncExternalStore(subscribeToViewportWidth, readViewportWidth, () => 1440);
  const storedWidth = useSyncExternalStore(subscribeStoredSidebarWidth, readStoredSidebarWidth, () => null);
  const minFloor = input.minWidth ?? SIDEBAR_MIN_FLOOR_PX;
  const minWidth = Math.max(
    minFloor,
    resolveThreadSidebarMinimumWidth(rowWidth === 0 ? 0 : input.insetLeft + rowWidth),
  );
  const maxWidth = Math.min(
    SIDEBAR_MAX_CEILING_PX,
    resolveThreadSidebarMaximumWidth(viewportWidth - input.railWidth, minWidth),
  );
  const width = clampThreadSidebarWidth(resolveInitialThreadSidebarWidth(storedWidth), minWidth, maxWidth);
  const setWidth = (next: number) => {
      if (!Number.isFinite(next)) return;
      writeStoredSidebarWidth(clampThreadSidebarWidth(next, minWidth, maxWidth));
    };
  const resetWidth = () => {
    writeStoredSidebarWidth(DEFAULT_SIDEBAR_WIDTH);
  };
  const measureRow = (element: HTMLDivElement | null) => {
    if (element === null) return;
    setRowWidth(element.getBoundingClientRect().width);
    const stop = observeResize(element, ([entry]) => {
      if (entry) setRowWidth(entry.borderBoxSize[0]?.inlineSize ?? element.offsetWidth);
    });
    return stop;
  };
  const measureCollapsed = (element: HTMLDivElement | null) => {
    if (element === null) return;
    setCollapsedRowWidth(element.getBoundingClientRect().width);
    const stop = observeResize(element, ([entry]) => {
      if (entry) setCollapsedRowWidth(entry.borderBoxSize[0]?.inlineSize ?? element.offsetWidth);
    });
    return stop;
  };
  const probeClass = "pointer-events-none invisible fixed top-0 left-0 flex w-max items-center pr-3";
  const probe = (
    <>
    <div
      aria-hidden="true"
      data-thread-sidebar-width-probe=""
      inert
      className={probeClass}
      ref={measureRow}
    >
      <ThreadTitlebarControls
        probe
        sidebarOpen
        onToggleSidebar={() => {}}
        onOpenGoat={() => {}}
      />
    </div>
    <div aria-hidden="true" data-thread-titlebar-collapsed-probe="" inert className={probeClass} ref={measureCollapsed}>
      <ThreadTitlebarControls probe sidebarOpen={false} onToggleSidebar={() => {}} onOpenGoat={() => {}} />
    </div>
    </>
  );
  return {
    width,
    minWidth,
    maxWidth,
    setWidth,
    resetWidth,
    collapsedInset: input.insetLeft + collapsedRowWidth + 12,
    probe,
  };
}
