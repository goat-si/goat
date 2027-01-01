import { UpdateButton } from "../updates/UpdateButton.tsx";
import { V1Boundary } from "../V1Boundary.tsx";
// Minimal $dev-design window chrome and UX-STATE-01 state panels shared by standalone File, Diff, Terminal,
// and Thread popout windows. Uses semantic CSS variables and goat2-btn / goat2-skeleton-bar classes so no
// unlisted Tailwind classes are introduced outside v1-lift-manifest.json (check-web-flat.mjs).
import type { ReactNode } from "react";
import { HintTooltip } from "../HintTooltip.tsx";
import { FileDiffIcon, FileIcon, MinimizeIcon, RefreshCwIcon, TerminalIcon } from "../components/solar";
import { threadPopoutsBridge } from "../desktop/threadPopouts.ts";
import { useWebT } from "../i18n/index.ts";
import { useMacWindowChromeState, type MacWindowChromeState } from "../lib/windowControlsOverlay.ts";
import "../motion/microMotion.css";
import "./popoutWco.css";
import { DiskPressureBanner } from "../threads/StatusBanners.tsx";
import type { PopoutSurfaceKind } from "./threadPopoutLocation.ts";

/** Space between the macOS window buttons and the title, in window points. */
const MAC_BUTTONS_GAP = 8;

/** The buttons keep their place while the page zooms, so the space beside them grows in CSS px as the page zooms out. */
function macTitleInset(chrome: MacWindowChromeState): number {
  return chrome.fullscreen ? 16 : Math.ceil((chrome.buttonsRightEdge + MAC_BUTTONS_GAP) / chrome.zoomFactor);
}

export function PopoutWindowFrame({
  header,
  surface,
  children,
}: {
  readonly header: ReactNode;
  readonly surface?: PopoutSurfaceKind;
  readonly children: ReactNode;
}) {
  const macChrome = useMacWindowChromeState();
  const platform = threadPopoutsBridge() ? window.goat2Desktop?.platform : undefined;
  const headerHeight =
    platform !== undefined && platform !== "darwin"
      ? "max(40px, var(--native-titlebar-height, 40px))"
      : 40;
  return (
    <div
      data-desktop={platform !== undefined ? "" : undefined}
      data-thread-popout=""
      data-surface-popout={surface}
      style={{
        backgroundColor: "var(--surface-shell)",
        color: "var(--fg-primary)",
        display: "flex",
        flexDirection: "column",
        height: "100%",
        minHeight: 0,
      }}
    >
      <div
        data-topbar=""
        data-chat-header=""
        style={{
          alignItems: "center",
          boxSizing: "border-box",
          display: "flex",
          flexShrink: 0,
          gap: 8,
          height: headerHeight,
          overflow: "hidden",
          paddingLeft:
            platform === "darwin"
              ? macTitleInset(macChrome)
              : "max(16px, calc(var(--workspace-native-controls-left-inset, 0px) + 8px))",
          paddingRight: "max(12px, var(--workspace-native-controls-inset, 12px))",
        }}
      >
        {header}
        <V1Boundary style={{ display: "contents" }}><UpdateButton side="bottom" /></V1Boundary>
      </div>
      <div
        data-main-well=""
        style={{
          backgroundColor: "var(--surface-well)",
          borderTop: "1px solid var(--well-rim-top)",
          display: "flex",
          flex: 1,
          flexDirection: "column",
          minHeight: 0,
          overflow: "clip",
        }}
      >
        <DiskPressureBanner popout />
        {children}
      </div>
    </div>
  );
}

function SurfaceKindIcon({ surface }: { readonly surface: PopoutSurfaceKind }) {
  if (surface === "file") return <FileIcon aria-hidden="true" size={14} />;
  if (surface === "diff") return <FileDiffIcon aria-hidden="true" size={14} />;
  return <TerminalIcon aria-hidden="true" size={14} />;
}

/**
 * Compact $dev-design popout breadcrumb: `[icon] machine · project / thread · target`.
 * Truncates machine and project/thread first so the active file/diff/terminal label stays legible down to 380px.
 */
export function SurfacePopoutBreadcrumb({
  surface,
  machineLabel,
  contextLabel,
  targetLabel,
  fullTooltip,
}: {
  readonly surface: PopoutSurfaceKind;
  readonly machineLabel: string | null;
  readonly contextLabel: string | null;
  readonly targetLabel: string;
  readonly fullTooltip: string;
}) {
  return (
    <HintTooltip label={fullTooltip}>
      <div
        data-surface-popout-breadcrumb=""
        style={{
          alignItems: "center",
          display: "flex",
          flex: "1 1 0%",
          fontSize: 13,
          gap: 6,
          lineHeight: "18px",
          minWidth: 0,
          overflow: "hidden",
          whiteSpace: "nowrap",
        }}
      >
        <span
          style={{
            alignItems: "center",
            color: "var(--fg-secondary)",
            display: "inline-flex",
            flexShrink: 0,
          }}
        >
          <SurfaceKindIcon surface={surface} />
        </span>
        {machineLabel ? (
          <>
            <span
              data-surface-popout-machine=""
              style={{
                color: "var(--fg-muted)",
                flex: "0 2 auto",
                fontWeight: 500,
                maxWidth: 112,
                minWidth: 0,
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
            >
              {machineLabel}
            </span>
            <span aria-hidden="true" style={{ color: "var(--fg-faint)", flexShrink: 0 }}>
              ·
            </span>
          </>
        ) : null}
        {contextLabel ? (
          <>
            <span
              data-surface-popout-context=""
              style={{
                color: "var(--fg-muted)",
                flex: "0 2 auto",
                minWidth: 0,
                overflow: "hidden",
                textOverflow: "ellipsis",
              }}
            >
              {contextLabel}
            </span>
            <span aria-hidden="true" style={{ color: "var(--fg-faint)", flexShrink: 0 }}>
              ·
            </span>
          </>
        ) : null}
        <span
          data-surface-popout-target=""
          style={{
            color: "var(--fg-primary)",
            flex: "0 1 auto",
            fontWeight: 600,
            minWidth: 48,
            overflow: "hidden",
            textOverflow: "ellipsis",
          }}
        >
          {targetLabel}
        </span>
      </div>
    </HintTooltip>
  );
}

/** Neutral status pill in the popout header (FE-COLOR-RESTRAINT-01: monochrome ink + subtle border). */
export function SurfacePopoutStatusPill({ label, state }: { readonly label: string; readonly state: string }) {
  return (
    <span
      data-surface-popout-pill={state}
      style={{
        alignItems: "center",
        border: "1px solid var(--border-subtle)",
        borderRadius: 999,
        color: "var(--fg-secondary)",
        display: "inline-flex",
        flexShrink: 1,
        fontSize: 12,
        fontWeight: 500,
        gap: 6,
        height: 22,
        lineHeight: "16px",
        maxWidth: 160,
        minWidth: 0,
        overflow: "hidden",
        padding: "0 8px",
        whiteSpace: "nowrap",
      }}
    >
      <span
        aria-hidden="true"
        style={{
          backgroundColor: "var(--fg-muted)",
          borderRadius: 999,
          flexShrink: 0,
          height: 6,
          width: 6,
        }}
      />
      <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>{label}</span>
    </span>
  );
}

/** Return-to-main-window header icon button (works on both Electron Desktop dock and Web opener focus/close). */
export function ReturnToMainButton({ onReturn }: { readonly onReturn: () => void }) {
  const t = useWebT();
  const label = t("popout.dock");
  return (
    <HintTooltip label={label}>
      <button
        type="button"
        className="goat2-btn goat2-btn--icon"
        data-popout-return-main=""
        data-thread-popout-dock=""
        aria-label={label}
        onClick={onReturn}
        style={{ flexShrink: 0 }}
      >
        <MinimizeIcon aria-hidden="true" size={16} />
      </button>
    </HintTooltip>
  );
}

function loadingMessageKey(surface: PopoutSurfaceKind) {
  if (surface === "file") return "popout.surface.loading.file" as const;
  if (surface === "diff") return "popout.surface.loading.diff" as const;
  return "popout.surface.loading.terminal" as const;
}

function notFoundMessageKey(surface: PopoutSurfaceKind) {
  if (surface === "file") return "popout.surface.notFound.file" as const;
  if (surface === "diff") return "popout.surface.notFound.diff" as const;
  return "popout.surface.notFound.terminal" as const;
}

function SurfaceLoadingSkeleton({ surface }: { readonly surface: PopoutSurfaceKind }) {
  const rows =
    surface === "diff"
      ? ["38%", "78%", "64%", "86%", "52%", "70%"]
      : surface === "terminal"
        ? ["44%", "68%", "30%", "56%"]
        : ["46%", "82%", "74%", "90%", "60%", "78%", "42%"];
  return (
    <div
      aria-hidden="true"
      style={{
        display: "flex",
        flexDirection: "column",
        gap: 10,
        maxWidth: 520,
        width: "100%",
      }}
    >
      {rows.map((width, index) => (
        <span
          key={index}
          className="goat2-skeleton-bar"
          style={{
            height: index === 0 ? 14 : 11,
            width,
          }}
        />
      ))}
    </div>
  );
}

export function SurfacePopoutState({
  kind,
  surface,
  message,
  onRetry,
  onReturnToMain,
  onClose,
}: {
  readonly kind: "loading" | "disconnected" | "refused" | "not-found" | "error";
  readonly surface: PopoutSurfaceKind;
  readonly message?: string;
  readonly onRetry?: () => void;
  readonly onReturnToMain?: () => void;
  readonly onClose?: () => void;
}) {
  const t = useWebT();
  if (kind === "loading") {
    const label = t(loadingMessageKey(surface));
    return (
      <div
        role="status"
        aria-live="polite"
        aria-busy="true"
        data-surface-popout-state="loading"
        style={{
          alignItems: "center",
          color: "var(--fg-muted)",
          display: "flex",
          flex: 1,
          flexDirection: "column",
          fontSize: 13,
          gap: 18,
          justifyContent: "center",
          lineHeight: "18px",
          padding: 28,
        }}
      >
        <div data-goat-skeleton-delay="" style={{ alignItems: "center", display: "flex", flexDirection: "column", gap: 18, width: "100%" }}>
          <SurfaceLoadingSkeleton surface={surface} />
          <p style={{ margin: 0 }}>{label}</p>
        </div>
      </div>
    );
  }

  const title =
    kind === "disconnected" ? t("popout.surface.disconnected.title") : null;
  const body =
    message ??
    (kind === "disconnected"
      ? t("popout.surface.disconnected.body")
      : kind === "refused"
        ? t("popout.refused")
        : t(notFoundMessageKey(surface)));

  return (
    <div
      role={kind === "error" || kind === "refused" ? "alert" : "status"}
      data-surface-popout-state={kind}
      data-thread-popout-state={kind === "not-found" ? "unavailable" : kind}
      style={{
        alignItems: "center",
        color: "var(--fg-muted)",
        display: "flex",
        flex: 1,
        flexDirection: "column",
        fontSize: 13,
        gap: 12,
        justifyContent: "center",
        lineHeight: "18px",
        padding: 24,
        textAlign: "center",
      }}
    >
      <span
        style={{
          alignItems: "center",
          border: "1px solid var(--border-subtle)",
          borderRadius: 999,
          color: "var(--fg-secondary)",
          display: "inline-flex",
          height: 36,
          justifyContent: "center",
          width: 36,
        }}
      >
        <SurfaceKindIcon surface={surface} />
      </span>
      {title ? (
        <p style={{ color: "var(--fg-primary)", fontWeight: 600, margin: 0 }}>{title}</p>
      ) : null}
      <p style={{ margin: 0, maxWidth: 380 }}>{body}</p>
      <div style={{ display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "center", paddingTop: 4 }}>
        {onRetry ? (
          <button
            type="button"
            className="goat2-btn goat2-btn--sm"
            data-surface-popout-retry=""
            onClick={onRetry}
            style={{ alignItems: "center", display: "inline-flex", gap: 6 }}
          >
            <RefreshCwIcon aria-hidden="true" size={13} />
            {t("popout.surface.retry")}
          </button>
        ) : null}
        {onReturnToMain ? (
          <button
            type="button"
            className="goat2-btn goat2-btn--sm"
            data-surface-popout-return=""
            onClick={onReturnToMain}
          >
            {t("popout.dock")}
          </button>
        ) : null}
        {onClose ? (
          <button
            type="button"
            className="goat2-btn goat2-btn--sm"
            data-surface-popout-close=""
            onClick={onClose}
          >
            {t("popout.closeWindow")}
          </button>
        ) : null}
      </div>
    </div>
  );
}
