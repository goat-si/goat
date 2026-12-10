// Shared 40px top bar across every GOAT 2 screen (BotHome, Threads, Inbox, Usage, Fleet, Settings).
// Reuses v1's ThreadTitlebarControls so every screen gets identical icons, sizing, spacing, disabled-aware
// History Back/Forward, and right-aligned GOAT logo SVG without hand-editing generated paper/parts.tsx.
import type { ReactNode } from "react";
import { CHROME_EDGE_INSET, useTitlebarControlsLeft, useTitlebarRightInset } from "./titlebarGeometry.ts";
import { ThreadTitlebarControls, V1Boundary } from "@v1/surfaces";

export const TOPBAR_HEIGHT = 40;
export const RAIL_WIDTH = 44;

export interface SharedTitlebarControlsProps {
  readonly sidebarOpen: boolean;
  readonly sidebarToggleDisabled?: boolean | undefined;
  readonly wordmark?: boolean | undefined;
  readonly onToggleSidebar: () => void;
  readonly onOpenGoat: () => void;
  /** Deprecated: topbar bell removed (Activity toggle lives in Threads sidebar row 2). */
  readonly onToggleActivity?: (() => void) | undefined;
  readonly activityActive?: boolean | undefined;
  readonly activityShortcutLabel?: string | null | undefined;
  readonly bellCount?: number | undefined;
  readonly width?: number | undefined;
  readonly fill?: boolean | undefined;
  readonly probe?: ReactNode;
}

/** Unified left titlebar control group: Toggle, Back, Forward, and right-aligned GOAT logo SVG. */
export function SharedTitlebarControls({
  sidebarOpen,
  sidebarToggleDisabled = false,
  wordmark = false,
  onToggleSidebar,
  onOpenGoat,
  width,
  fill = false,
  probe,
}: SharedTitlebarControlsProps) {
  return (
    <V1Boundary
      style={{
        alignItems: "center",
        display: fill ? "flex" : "contents",
        ...(fill ? { flex: "1 1 0%", minWidth: 0 } : {}),
        ["--workspace-topbar-height" as string]: "var(--chrome-control-size)",
      }}
    >
      {probe}
      <ThreadTitlebarControls
        sidebarOpen={sidebarOpen}
        sidebarToggleDisabled={sidebarToggleDisabled}
        wordmark={wordmark}
        fill={fill}
        onToggleSidebar={onToggleSidebar}
        onOpenGoat={onOpenGoat}
        {...(width !== undefined ? { width } : {})}
      />
    </V1Boundary>
  );
}

/** Single-line screen title for the shared TopBar right section. */
export function TopBarTitle({ children }: { readonly children: ReactNode }) {
  return (
    <span
      style={{
        color: "var(--goat2-ink)",
        fontFamily: '"SF Pro", system-ui, sans-serif',
        fontSize: 14,
        fontWeight: 600,
        lineHeight: "18px",
        overflow: "hidden",
        textOverflow: "ellipsis",
        whiteSpace: "nowrap",
      }}
    >
      {children}
    </span>
  );
}

export interface TopBarProps {
  readonly lights: ReactNode;
  readonly sidebarOpen: boolean;
  readonly sidebarToggleDisabled?: boolean | undefined;
  readonly expandedWithSidebar: boolean;
  /** Deprecated: topbar bell removed; accepted optionally for caller compatibility. */
  readonly showBell?: boolean | undefined;
  /** Deprecated: topbar bell removed; accepted optionally for caller compatibility. */
  readonly bellCount?: number | undefined;
  readonly onToggleSidebar: () => void;
  readonly onOpenGoat: () => void;
  readonly onToggleActivity?: (() => void) | undefined;
  readonly activityActive?: boolean | undefined;
  readonly activityShortcutLabel?: string | null | undefined;
  readonly title: ReactNode;
  readonly actions?: ReactNode;
}

/** Shared 40px TopBar rendered by every P.Frame screen (BotHome, Inbox, Usage, Fleet, Settings). */
export function TopBar({
  lights,
  sidebarOpen,
  sidebarToggleDisabled = false,
  expandedWithSidebar,
  onToggleSidebar,
  onOpenGoat,
  title,
  actions,
}: TopBarProps) {
  const controlsLeft = useTitlebarControlsLeft();
  const rightInset = useTitlebarRightInset();
  return (
    <div
      data-topbar=""
      data-shared-topbar=""
      style={{
        alignItems: "center",
        backgroundColor: "var(--surface-shell)",
        boxSizing: "border-box",
        display: "flex",
        flexShrink: 0,
        height: TOPBAR_HEIGHT,
        minHeight: TOPBAR_HEIGHT,
        width: "100%",
        paddingRight: rightInset,
      }}
    >
      <div
        data-topleft=""
        style={{
          alignItems: "center",
          boxSizing: "border-box",
          display: "flex",
          flexShrink: 0,
          gap: 23,
          height: "100%",
          paddingLeft: lights ? 16 : controlsLeft,
          paddingRight: 12,
          ...(expandedWithSidebar
            ? { width: `calc(${RAIL_WIDTH}px + var(--goat2-sidebar-width, 236px))` }
            : {}),
        }}
      >
        {lights}
        <SharedTitlebarControls
          sidebarOpen={sidebarOpen}
          sidebarToggleDisabled={sidebarToggleDisabled}
          wordmark={false}
          fill={expandedWithSidebar}
          onToggleSidebar={onToggleSidebar}
          onOpenGoat={onOpenGoat}
        />
      </div>
      <div
        data-top-right=""
        style={{
          alignItems: "center",
          boxSizing: "border-box",
          display: "flex",
          flex: "1 1 0%",
          gap: 8,
          height: "100%",
          justifyContent: "space-between",
          minWidth: 0,
          paddingLeft: 16,
          paddingRight: CHROME_EDGE_INSET,
        }}
      >
        <div
          data-top-title=""
          style={{
            alignItems: "center",
            display: "flex",
            minWidth: 0,
            overflow: "hidden",
            whiteSpace: "nowrap",
          }}
        >
          {title}
        </div>
        <div
          data-top-actions=""
          style={{
            alignItems: "center",
            display: "flex",
            flexShrink: 0,
            gap: "var(--chrome-control-gap)",
          }}
        >
          {actions}
        </div>
      </div>
    </div>
  );
}
