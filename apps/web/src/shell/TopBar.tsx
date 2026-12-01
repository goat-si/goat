// Shared 40px top bar across every GOAT 2 screen (BotHome, Threads, Inbox, Usage, Fleet, Settings).
// Reuses v1's ThreadTitlebarControls so every screen gets identical icons, sizing, spacing, disabled-aware
// History Back/Forward, GOAT brand mark, and live Activity/Projects Bell toggle without hand-editing generated paper/parts.tsx.
import type { HTMLAttributes, ReactNode } from "react";
import { ThreadTitlebarControls, V1Boundary } from "@v1/surfaces";
import { useWebT } from "../i18n/index.ts";

export const TOPBAR_HEIGHT = 40;
export const RAIL_WIDTH = 44;
export const TITLEBAR_CONTROLS_LEFT = 91;
export const TITLEBAR_INSET_LEFT = TITLEBAR_CONTROLS_LEFT - RAIL_WIDTH;

export interface SharedTitlebarControlsProps {
  readonly sidebarOpen: boolean;
  readonly sidebarToggleDisabled?: boolean | undefined;
  readonly wordmark: boolean;
  readonly onToggleSidebar: () => void;
  readonly onOpenGoat: () => void;
  readonly onToggleActivity?: (() => void) | undefined;
  readonly activityActive?: boolean | undefined;
  readonly activityShortcutLabel?: string | null | undefined;
  readonly bellCount?: number | undefined;
  readonly width?: number | undefined;
  readonly fill?: boolean | undefined;
  readonly probe?: ReactNode;
}

/** Unified left titlebar control group: Toggle, Back, Forward, GOAT mark, optional Activity/Projects Bell toggle. */
export function SharedTitlebarControls({
  sidebarOpen,
  sidebarToggleDisabled = false,
  wordmark,
  onToggleSidebar,
  onOpenGoat,
  onToggleActivity,
  activityActive = true,
  activityShortcutLabel,
  bellCount,
  width,
  fill = false,
  probe,
}: SharedTitlebarControlsProps) {
  const webT = useWebT();
  const bellAriaLabel =
    bellCount !== undefined && bellCount > 0
      ? webT(activityActive ? "nav.turnOffActivityViewPriority" : "nav.viewActivityPriority", {
          count: bellCount,
        })
      : webT(activityActive ? "nav.turnOffActivityView" : "nav.viewActivity");
  const bellTooltip = activityShortcutLabel ? `${bellAriaLabel} (${activityShortcutLabel})` : bellAriaLabel;
  return (
    <V1Boundary
      style={{
        alignItems: "center",
        display: fill ? "flex" : "contents",
        ...(fill ? { flex: "1 1 0%", minWidth: 0 } : {}),
        ["--workspace-topbar-height" as string]: "28px",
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
        {...(bellCount !== undefined
          ? {
              bell: {
                count: bellCount,
                tooltip: bellTooltip,
                props: {
                  "aria-label": bellAriaLabel,
                  "aria-pressed": activityActive,
                  ...(activityActive ? { "data-pressed": "" } : {}),
                  ...(onToggleActivity ? { onClick: onToggleActivity } : {}),
                } as HTMLAttributes<HTMLButtonElement>,
              },
            }
          : {})}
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
  readonly showBell: boolean;
  readonly bellCount: number;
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
  showBell,
  bellCount,
  onToggleSidebar,
  onOpenGoat,
  onToggleActivity,
  activityActive = true,
  activityShortcutLabel,
  title,
  actions,
}: TopBarProps) {
  return (
    <div
      data-topbar=""
      data-shared-topbar=""
      style={{
        alignItems: "center",
        backgroundColor: "var(--goat2-bg)",
        boxSizing: "border-box",
        display: "flex",
        flexShrink: 0,
        height: TOPBAR_HEIGHT,
        minHeight: TOPBAR_HEIGHT,
        width: "100%",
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
          paddingLeft: 16,
          paddingRight: 12,
          ...(expandedWithSidebar
            ? { width: `calc(${RAIL_WIDTH}px + var(--goat2-sidebar-width, 256px))` }
            : {}),
        }}
      >
        {lights}
        <SharedTitlebarControls
          sidebarOpen={sidebarOpen}
          sidebarToggleDisabled={sidebarToggleDisabled}
          wordmark={expandedWithSidebar}
          fill={expandedWithSidebar}
          onToggleSidebar={onToggleSidebar}
          onOpenGoat={onOpenGoat}
          onToggleActivity={onToggleActivity}
          activityActive={activityActive}
          activityShortcutLabel={activityShortcutLabel}
          bellCount={showBell ? bellCount : undefined}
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
          paddingRight: 20,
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
            gap: 2,
          }}
        >
          {actions}
        </div>
      </div>
    </div>
  );
}
