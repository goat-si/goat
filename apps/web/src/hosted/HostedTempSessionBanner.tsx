// Compact recessed neutral read-only banner shown while authenticated via an ephemeral
// temporary web QR session (`mode === "temporary_web_session"`). ZERO accent bars, ZERO useEffect.
import { useSyncExternalStore } from "react";
import { visibleInterval } from "../lib/visibleInterval.ts";
import { useWebT } from "../i18n/index.ts";
import { LockIcon } from "../solarEntry.ts";

let bannerClockNowMs = Date.now();
const bannerClockListeners = new Set<() => void>();
let stopBannerClock: (() => void) | null = null;

function subscribeBannerClock(listener: () => void): () => void {
  bannerClockListeners.add(listener);
  if (bannerClockListeners.size === 1) {
    bannerClockNowMs = Date.now();
    stopBannerClock = visibleInterval(() => {
      bannerClockNowMs = Date.now();
      for (const l of bannerClockListeners) l();
    }, 1000);
  }
  return () => {
    bannerClockListeners.delete(listener);
    if (bannerClockListeners.size === 0) {
      stopBannerClock?.();
      stopBannerClock = null;
    }
  };
}

function noopSubscribeBannerClock(): () => void {
  return () => {};
}

function getBannerClockNowMs(): number {
  return bannerClockNowMs;
}

const FONT = '"SF Pro", system-ui, sans-serif';
const MONO = "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace";
const INK = "var(--fg-primary, var(--goat2-ink, #0F0F10))";
const MUTED = "var(--fg-muted, var(--goat2-muted, #5C5C62))";
const SURFACE = "var(--surface-code-well, var(--goat2-surface-subtle, #F7F7F8))";
const BORDER = "var(--border-subtle, var(--goat2-border, rgba(0, 0, 0, 0.08)))";
const BUTTON_BG = "var(--surface-bevel-inner, var(--goat2-surface, #FFFFFF))";

export interface HostedTempSessionBannerProps {
  readonly expiresAtMs: number;
  readonly nowMs?: number;
  readonly origin?: string | null;
  readonly onEndSession: () => void;
}

export function formatTempSessionRemaining(expiresAtMs: number, nowMs: number): string {
  const remainingSec = Math.max(0, Math.ceil((expiresAtMs - nowMs) / 1000));
  const hours = Math.floor(remainingSec / 3600);
  const mins = Math.floor((remainingSec % 3600) / 60);
  const secs = remainingSec % 60;
  if (hours > 0) {
    return `${hours}h ${String(mins).padStart(2, "0")}m`;
  }
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

export function HostedTempSessionBanner({
  expiresAtMs,
  nowMs,
  onEndSession,
}: HostedTempSessionBannerProps) {
  const tr = useWebT();
  const fallbackNow = useSyncExternalStore(
    nowMs === undefined ? subscribeBannerClock : noopSubscribeBannerClock,
    getBannerClockNowMs,
    getBannerClockNowMs,
  );
  const currentNow = nowMs ?? fallbackNow;
  const remaining = formatTempSessionRemaining(expiresAtMs, currentNow);

  return (
    <div
      role="status"
      data-hosted-temp-session-banner=""
      style={{
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 12,
        flexWrap: "wrap",
        padding: "7px 14px",
        backgroundColor: SURFACE,
        borderBottom: `1px solid ${BORDER}`,
        fontFamily: FONT,
        fontSize: 12.5,
        color: INK,
        flexShrink: 0,
      }}
    >
      <div style={{ display: "inline-flex", alignItems: "center", gap: 8, minWidth: 0, flexWrap: "wrap" }}>
        <LockIcon size={13} style={{ color: MUTED, flexShrink: 0 }} />
        <span data-hosted-temp-session-label="" style={{ fontWeight: 500, color: INK }}>
          {tr("hosted.tempSessionBannerTitle")}
        </span>
        <span aria-hidden="true" style={{ color: MUTED }}>
          ·
        </span>
        <span
          role="timer"
          aria-live="off"
          data-hosted-temp-session-timer=""
          style={{
            fontFamily: MONO,
            fontSize: 12,
            fontVariantNumeric: "tabular-nums",
            color: MUTED,
          }}
        >
          {tr("hosted.tempSessionTimeLeft", { time: remaining })}
        </span>
      </div>

      <button
        type="button"
        data-hosted-temp-session-end=""
        onClick={onEndSession}
        style={{
          padding: "4px 10px",
          minHeight: 26,
          borderRadius: "calc(var(--radius-mark) + 1px)",
          border: `1px solid ${BORDER}`,
          backgroundColor: BUTTON_BG,
          color: INK,
          fontFamily: FONT,
          fontSize: 12,
          fontWeight: 500,
          cursor: "pointer",
        }}
      >
        {tr("hosted.tempSessionEndAction")}
      </button>
    </div>
  );
}
