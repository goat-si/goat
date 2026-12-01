// Shared 40px top bar across every GOAT 2 screen (BotHome, Threads, Inbox, Usage, Fleet, Settings).
// Reuses v1's ThreadTitlebarControls so every screen gets identical icons, sizing, spacing, disabled-aware
// History Back/Forward, GOAT brand mark, and live Bell without hand-editing generated paper/parts.tsx.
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
  readonly onOpenInbox?: (() => void) | undefined;
  readonly inboxActive?: boolean | undefined;
  readonly bellCount?: number | undefined;
  readonly width?: number | undefined;
  readonly fill?: boolean | undefined;
  readonly probe?: ReactNode;
}

/** Unified left titlebar control group: Toggle, Back, Forward, GOAT mark, optional live Bell. */
export function SharedTitlebarControls({
  sidebarOpen,
  sidebarToggleDisabled = false,
  wordmark,
  onToggleSidebar,
  onOpenGoat,
  onOpenInbox,
  inboxActive = false,
  bellCount,
  width,
  fill = false,
  probe,
}: SharedTitlebarControlsProps) {
  const webT = useWebT();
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
                props: {
                  "aria-label": webT("nav.openInbox"),
                  ...(inboxActive ? { "aria-current": "page" as const } : {}),
                  ...(onOpenInbox ? { onClick: onOpenInbox } : {}),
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
  readonly onOpenInbox?: (() => void) | undefined;
  readonly inboxActive?: boolean | undefined;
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
  onOpenInbox,
  inboxActive = false,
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
          onOpenInbox={onOpenInbox}
          inboxActive={inboxActive}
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
