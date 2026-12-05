// GOAT 2 seam (lane F, owner 2026-11-29): the thread-mode title bar controls from GOAT v1, in the owner's order: sidebar
// toggle, back, forward, GOAT logo (v1 puts the logo before back/forward; recorded GOAT 2 delta). Sidebar collapsed: the
// horns only (owner). While the sidebar is open the same row ends with the bell and the needs-you count (owner), so the
// two can never overlap.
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
import { useCallback, useLayoutEffect, useRef, useState, useSyncExternalStore, type ComponentProps, type HTMLAttributes, type ReactNode } from "react";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../components/ui/tooltip.tsx";
import { Button } from "../../components/ui/button.tsx";
import { BellIcon, PanelLeftCloseIcon, PanelLeftIcon } from "../../components/solar/index.tsx";
import { HistoryNavigationButtons } from "../../components/sidebar/HistoryNavigationButtons.tsx";
import { GoatWordmark } from "../../components/GoatWordmark.tsx";
import { observeResize } from "../../lib/observeResize.ts";
import { cn } from "../../lib/utils.ts";
import { useWebT } from "../../../i18n/index.ts";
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
        "size-[var(--workspace-titlebar-control-size)]! [-webkit-app-region:no-drag]",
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
  /** Open sidebar: the row's width (to the sidebar's right edge) and the bell at its end. */
  readonly width?: number | undefined;
  readonly bell?: {
    readonly count: number;
    readonly props: HTMLAttributes<HTMLButtonElement>;
    readonly tooltip?: string | undefined;
  } | undefined;
  /** Whether to show the full GOAT wordmark (defaults to sidebarOpen). */
  readonly wordmark?: boolean | undefined;
  /** Fill available horizontal width inside a flex container (shared TopBar). */
  readonly fill?: boolean | undefined;
  /** Disable the sidebar toggle on screens that have no sidebar (Inbox, Usage). */
  readonly sidebarToggleDisabled?: boolean | undefined;
  /** Width probe copy: inert, no ids. */
  readonly probe?: boolean | undefined;
}) {
  const showWordmark = props.wordmark ?? props.sidebarOpen;
  const t = useWebT();
  if (props.probe) {
    return (
      <div className="flex h-[var(--workspace-topbar-height)] min-w-0 items-center gap-1">
        <span className="size-[var(--workspace-titlebar-control-size)] shrink-0" />
        {hasNavigationApi() ? (
          <div className="flex items-center">
            <span className="size-8 shrink-0 sm:size-7" />
            <span className="size-8 shrink-0 sm:size-7" />
          </div>
        ) : null}
        <span className="inline-flex h-7 w-fit min-w-0 max-w-full shrink-0 items-center overflow-hidden rounded-md px-1.5">
          <SidebarBrandMark wordmark={showWordmark} />
        </span>
        {props.bell ? <ThreadSidebarBell count={props.bell.count} bell={props.bell.props} probe /> : null}
      </div>
    );
  }
  return (
    <div
      data-thread-titlebar=""
      className={cn("flex h-[var(--workspace-topbar-height)] min-w-0 items-center gap-1", props.fill && "w-full")}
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
        <TooltipPopup side="bottom">{t("sidebar.topBar.toggleMainSidebarTooltip")}</TooltipPopup>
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
          "relative z-10 h-7 w-fit min-w-0 max-w-full shrink-0 items-center overflow-hidden rounded-md px-1.5 outline-hidden ring-ring focus-visible:ring-2 focus-visible:ring-inset",
          "pointer-events-auto flex [-webkit-app-region:no-drag]",
          "text-foreground",
        )}
      >
        <SidebarBrandMark wordmark={showWordmark} />
      </a>
      {props.bell ? <ThreadSidebarBell count={props.bell.count} bell={props.bell.props} tooltip={props.bell.tooltip} /> : null}
    </div>
  );
}

/** The bell and the needs-you count at the right of the thread sidebar's top row (owner 2026-11-29, structure/71). */
function ThreadSidebarBell(props: {
  readonly count: number;
  readonly bell: HTMLAttributes<HTMLButtonElement>;
  readonly tooltip?: string | undefined;
  readonly probe?: boolean | undefined;
}) {
  const t = useWebT();
  const countLabel = props.count === 1 ? t("sidebar.topBar.waitingOne") : t("sidebar.topBar.waitingOther", { count: props.count });
  if (props.probe) {
    return (
      <div className="ml-auto flex shrink-0 items-center gap-1">
        <span className="size-8 sm:size-7" />
        {props.count > 0 ? <span className="text-xs tabular-nums">{props.count}</span> : null}
      </div>
    );
  }
  const button = (
    <Button
      size="icon-sm"
      variant="ghost"
      className="relative top-auto translate-y-0"
      aria-label={t("sidebar.topBar.notifications")}
      {...props.bell}
      aria-describedby={props.count > 0 ? "thread-sidebar-bell-count" : undefined}
    >
      <BellIcon className="size-4" />
    </Button>
  );
  return (
    <div data-thread-sidebar-bell="" className="ml-auto flex shrink-0 items-center gap-1">
      {props.tooltip ? (
        <Tooltip>
          <TooltipTrigger render={button} />
          <TooltipPopup side="bottom">{props.tooltip}</TooltipPopup>
        </Tooltip>
      ) : (
        button
      )}
      {props.count > 0 ? <span id="thread-sidebar-bell-count" aria-label={countLabel} className="text-xs tabular-nums text-muted-foreground">{props.count}</span> : null}
    </div>
  );
}

const DEFAULT_SIDEBAR_WIDTH = resolveInitialThreadSidebarWidth(null);
const SIDEBAR_MIN_FLOOR_PX = 180;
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
  readonly bellCount: number;
  /** Optional minimum width floor (defaults to 180px; shared Bot/Settings chrome passes 208px to match TopLeft). */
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
  const ref = useRef<HTMLDivElement>(null);
  const collapsedRef = useRef<HTMLDivElement>(null);
  const [rowWidth, setRowWidth] = useState(0);
  const [collapsedRowWidth, setCollapsedRowWidth] = useState(0);
  const viewportWidth = useSyncExternalStore(subscribeToViewportWidth, readViewportWidth, () => 1440);
  const storedWidth = useSyncExternalStore(subscribeStoredSidebarWidth, readStoredSidebarWidth, () => null);
  useLayoutEffect(() => {
    const pairs = [
      [ref.current, setRowWidth],
      [collapsedRef.current, setCollapsedRowWidth],
    ] as const;
    const unsubscribes = pairs.flatMap(([el, set]) => {
      if (!el) return [];
      set(el.getBoundingClientRect().width);
      return [
        observeResize(el, ([entry]) => {
          if (entry) set(entry.borderBoxSize[0]?.inlineSize ?? el.offsetWidth);
        }),
      ];
    });
    return () => unsubscribes.forEach((unsubscribe) => unsubscribe());
  }, []);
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
  const setWidth = useCallback(
    (next: number) => {
      if (!Number.isFinite(next)) return;
      writeStoredSidebarWidth(clampThreadSidebarWidth(next, minWidth, maxWidth));
    },
    [minWidth, maxWidth],
  );
  const resetWidth = useCallback(() => {
    writeStoredSidebarWidth(DEFAULT_SIDEBAR_WIDTH);
  }, []);
  const probeClass = "pointer-events-none invisible fixed top-0 left-0 flex w-max items-center pr-3";
  const probe = (
    <>
    <div
      aria-hidden="true"
      data-thread-sidebar-width-probe=""
      inert
      className={probeClass}
      ref={ref}
    >
      <ThreadTitlebarControls
        probe
        sidebarOpen
        onToggleSidebar={() => {}}
        onOpenGoat={() => {}}
        bell={{ count: input.bellCount, props: {} }}
      />
    </div>
    <div aria-hidden="true" data-thread-titlebar-collapsed-probe="" inert className={probeClass} ref={collapsedRef}>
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
