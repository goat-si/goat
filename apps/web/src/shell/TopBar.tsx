// Shared 40px top bar across every GOAT 2 screen (BotHome, Threads, Inbox, Usage, Fleet, Settings).
// Reuses v1's ThreadTitlebarControls so every screen gets identical icons, sizing, spacing, disabled-aware
// History Back/Forward, and right-aligned GOAT logo SVG without hand-editing generated paper/parts.tsx.
import { DiskPressureBanner } from "../threads/StatusBanners.tsx";
import { JoinAsidePlace } from "../onboarding/joinAsidePlace.tsx";
import type { ReactNode } from "react";
import {
  isMacDesktop,
  resolveMacTitlebarControlsLeft,
  useMacWindowChromeState,
  useWindowControlsOverlayInsets,
  type MacTitlebarMetrics,
} from "../lib/windowControlsOverlay.ts";
import { ThreadTitlebarControls, V1Boundary } from "../surfaces.shell.ts";

export const TOPBAR_HEIGHT = 40;
export const RAIL_WIDTH = 44;
const COMPACT_TITLEBAR_CONTROLS_LEFT = 8;
/** The macOS toggle offset at 100% zoom on Tahoe (76 pt buttons edge + 18 pt gap); the live value follows the zoom. */
export const TITLEBAR_CONTROLS_LEFT = resolveMacTitlebarControlsLeft({ zoomFactor: 1 });

export interface TitlebarLeftLayout {
  readonly controlsLeft: number;
  readonly insetLeft: number;
  readonly hasMacTrafficLights: boolean;
}

/**
 * Resolves left-side titlebar control geometry per platform:
 * - macOS Desktop (`hiddenInset`): starts the toggle past the native traffic lights plus an 18 pt gap, in CSS px for
 *   the current zoom (Tahoe at 100%: 94px, `insetLeft = 50`; at 80%: 118px). Native full screen hides the lights, so
 *   the toggle moves to the compact 8px offset.
 * - Windows/Linux Desktop & Web: compact `8px` offset (centers the 28px sidebar toggle directly
 *   above the 44px rail), expanding automatically if a Linux WM places native buttons on the left.
 */
export function getTitlebarLeftLayout(options?: {
  readonly macDesktop?: boolean | undefined;
  readonly wcoLeftInset?: number | undefined;
  /** macOS only: where this macOS's traffic lights end (window points); defaults to Tahoe's. */
  readonly macMetrics?: MacTitlebarMetrics | null | undefined;
  /** macOS only: the page zoom factor; defaults to 1. */
  readonly zoomFactor?: number | undefined;
  /** macOS only: native full screen, where the traffic lights are hidden. */
  readonly fullscreen?: boolean | undefined;
}): TitlebarLeftLayout {
  const macDesktop = options?.macDesktop ?? isMacDesktop();
  if (macDesktop && options?.fullscreen !== true) {
    const controlsLeft = resolveMacTitlebarControlsLeft({ metrics: options?.macMetrics, zoomFactor: options?.zoomFactor });
    return {
      controlsLeft,
      insetLeft: controlsLeft - RAIL_WIDTH,
      hasMacTrafficLights: true,
    };
  }
  const wcoLeft = macDesktop ? 0 : Math.max(0, Math.round(options?.wcoLeftInset ?? 0));
  const controlsLeft = wcoLeft > 0 ? wcoLeft + COMPACT_TITLEBAR_CONTROLS_LEFT : COMPACT_TITLEBAR_CONTROLS_LEFT;
  return {
    controlsLeft,
    insetLeft: controlsLeft - RAIL_WIDTH,
    hasMacTrafficLights: false,
  };
}

export function useTitlebarLeftLayout(): TitlebarLeftLayout {
  const wco = useWindowControlsOverlayInsets();
  const macDesktop = isMacDesktop();
  const macChrome = useMacWindowChromeState();
  return getTitlebarLeftLayout({
    macDesktop,
    wcoLeftInset: wco.visible ? wco.leftInset : 0,
    ...(macDesktop
      ? { macMetrics: macChrome, zoomFactor: macChrome.zoomFactor, fullscreen: macChrome.fullscreen }
      : {}),
  });
}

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
  readonly controlsLeft?: number | undefined;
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
  controlsLeft,
  sidebarOpen,
  sidebarToggleDisabled = false,
  expandedWithSidebar,
  onToggleSidebar,
  onOpenGoat,
  title,
  actions,
}: TopBarProps) {
  const hasLights = lights !== null && lights !== undefined && lights !== false;
  // The toggle starts at controlsLeft (the caller's live titlebar layout). The traffic-light placeholder sits over the
  // native buttons out of the flow, so it never decides where the toggle lands (it did: 16 + 52 + 23 = a fixed 91px).
  const left = controlsLeft ?? (hasLights ? TITLEBAR_CONTROLS_LEFT : COMPACT_TITLEBAR_CONTROLS_LEFT);
  return (
    <>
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
      }}
    >
      <div
        data-topleft=""
        style={{
          alignItems: "center",
          boxSizing: "border-box",
          display: "flex",
          flexShrink: 0,
          height: "100%",
          paddingLeft: left,
          paddingRight: 12,
          position: "relative",
          ...(expandedWithSidebar
            ? { width: `calc(${RAIL_WIDTH}px + var(--goat2-sidebar-width, 236px))` }
            : {}),
        }}
      >
        {hasLights ? (
          <div
            data-topbar-lights=""
            style={{
              alignItems: "center",
              bottom: 0,
              display: "flex",
              left: 16,
              pointerEvents: "none",
              position: "absolute",
              top: 0,
            }}
          >
            {lights}
          </div>
        ) : null}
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
          paddingRight: "max(20px, var(--workspace-native-controls-inset, 0px))",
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
          <JoinAsidePlace />
          {actions}
        </div>
      </div>
    </div>
    <DiskPressureBanner />
    </>
  );
}
