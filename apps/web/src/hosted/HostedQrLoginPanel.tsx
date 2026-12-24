// Inline 60s Mobile QR Temporary Web Sign-In panel mounted inside CloudAuthGate on hosted web.
// Strictly memory-only (driven by hostedQrAuth.ts external store, ZERO useEffect).
import { useShallow } from "zustand/react/shallow";
import { QRCodeSvg } from "../components/ui/qr-code.tsx";
import {
  ALERT_BOX,
  BORDER,
  CODE_WELL,
  COMPACT_BTN,
  DANGER,
  FONT,
  INK,
  MONO,
  MUTED,
  SECONDARY_BTN,
  SUBTLE_BOX,
} from "../auth/authGateStyles.ts";
import { useWebT } from "../i18n/index.ts";
import { StatusPill } from "../settings/projects/styles.tsx";
import { LockIcon, RefreshCwIcon } from "../solarEntry.ts";
import {
  hostedQrAuthStore,
  useHostedQrLoginStore,
} from "./hostedQrAuth.ts";

export interface HostedQrLoginPanelProps {
  readonly onBack?: () => void;
}

function formatSecondsCountdown(expiresAtMs: number, nowMs: number): string {
  const remainingSec = Math.max(0, Math.ceil((expiresAtMs - nowMs) / 1000));
  const mins = Math.floor(remainingSec / 60);
  const secs = remainingSec % 60;
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

function displayOriginHost(origin: string | null): string {
  if (!origin) return "app.trygoat.ai";
  try {
    return new URL(origin).host || origin;
  } catch {
    return origin;
  }
}

export function HostedQrLoginPanel({ onBack }: HostedQrLoginPanelProps) {
  const tr = useWebT();
  const qr = useHostedQrLoginStore(useShallow((snapshot) => ({
    phase: snapshot.phase,
    qrUri: snapshot.qrUri,
    numberMatch: snapshot.numberMatch,
    origin: snapshot.origin,
    expiresAtMs: snapshot.expiresAtMs,
    nowMs: snapshot.nowMs,
    error: snapshot.error,
  })));

  const expired = qr.phase === "expired" || (qr.expiresAtMs !== null && qr.nowMs >= qr.expiresAtMs);
  const needsRestart = qr.phase === "expired" || qr.phase === "denied" || qr.phase === "burned" || qr.phase === "error";
  const originHost = displayOriginHost(qr.origin);

  const handleBack = () => {
    hostedQrAuthStore.cancel();
    onBack?.();
  };

  return (
    <div data-hosted-qr-panel="" className="goat2-onb-well" style={SUBTLE_BOX}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
        <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, color: INK }}>
          {tr("hosted.qrTitle")}
        </span>
        <StatusPill label={tr("hosted.qrReadOnlyBadge")} tone="muted" />
      </div>

      <p style={{ margin: 0, fontFamily: FONT, fontSize: 12.5, lineHeight: "18px", color: MUTED }}>
        {tr("hosted.qrSubtitle")}
      </p>

      {qr.phase === "starting" ? (
        <div
          data-hosted-qr-loading=""
          role="status"
          style={{
            backgroundColor: CODE_WELL,
            border: `1px solid ${BORDER}`,
            borderRadius: "var(--radius-control)",
            padding: 20,
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            gap: 8,
            fontFamily: FONT,
            fontSize: 12.5,
            color: MUTED,
          }}
        >
          <RefreshCwIcon size={14} data-spin="" />
          <span>{tr("hosted.qrStarting")}</span>
        </div>
      ) : null}

      {qr.phase === "pending" && qr.qrUri !== null && !expired ? (
        <div
          data-hosted-qr-card=""
          style={{
            backgroundColor: CODE_WELL,
            border: `1px solid ${BORDER}`,
            borderRadius: "var(--radius-control)",
            padding: 14,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            gap: 12,
          }}
        >
          <div
            data-hosted-qr-value={qr.qrUri}
            style={{
              backgroundColor: "#FFFFFF",
              border: `1px solid ${BORDER}`,
              borderRadius: "var(--radius-control)",
              padding: 10,
              lineHeight: 0,
            }}
          >
            <QRCodeSvg
              value={qr.qrUri}
              size={168}
              level="M"
              marginSize={1}
              title={tr("hosted.qrCodeTitle")}
            />
          </div>

          {qr.numberMatch ? (
            <div
              data-hosted-qr-number-plate=""
              style={{
                width: "100%",
                backgroundColor: "var(--onb-bevel-inner, var(--surface-well))",
                border: `1px solid ${BORDER}`,
                borderRadius: "var(--radius-control)",
                padding: "10px 12px",
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                gap: 4,
                boxSizing: "border-box",
              }}
            >
              <span style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: MUTED, textAlign: "center" }}>
                {tr("hosted.qrNumberMatchPrompt")}
              </span>
              <output
                data-hosted-qr-number-match=""
                style={{
                  fontFamily: MONO,
                  fontSize: 28,
                  fontWeight: 600,
                  letterSpacing: "0.18em",
                  fontVariantNumeric: "tabular-nums",
                  color: INK,
                }}
              >
                {qr.numberMatch}
              </output>
            </div>
          ) : null}

          <div
            style={{
              width: "100%",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              flexWrap: "wrap",
            }}
          >
            <span
              data-hosted-qr-origin=""
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 5,
                fontFamily: MONO,
                fontSize: 12,
                color: MUTED,
              }}
            >
              <LockIcon size={12} />
              <span>{originHost}</span>
            </span>

            {qr.expiresAtMs !== null ? (
              <span
                role="timer"
                aria-live="off"
                data-hosted-qr-timer=""
                style={{
                  fontFamily: MONO,
                  fontSize: 12,
                  fontVariantNumeric: "tabular-nums",
                  color: MUTED,
                }}
              >
                {tr("authGate.expiresIn", { time: formatSecondsCountdown(qr.expiresAtMs, qr.nowMs) })}
              </span>
            ) : null}
          </div>
        </div>
      ) : null}

      {needsRestart ? (
        <div role="alert" data-hosted-qr-status={qr.phase} style={ALERT_BOX}>
          {qr.phase === "expired"
            ? tr("hosted.qrExpired")
            : qr.phase === "denied"
              ? tr("hosted.qrDenied")
              : qr.phase === "burned"
                ? tr("hosted.qrBurned")
                : (qr.error ?? tr("hosted.qrErrorFallback"))}
        </div>
      ) : null}

      <p
        data-hosted-qr-warning=""
        style={{
          margin: 0,
          fontFamily: FONT,
          fontSize: 12,
          lineHeight: "17px",
          color: MUTED,
        }}
      >
        {tr("hosted.qrSecurityNote")}
      </p>

      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
        <button
          type="button"
          className="goat2-onb-btn-secondary"
          data-hosted-qr-refresh=""
          disabled={qr.phase === "starting"}
          onClick={() => void hostedQrAuthStore.start()}
          style={{
            ...COMPACT_BTN,
            ...(expired ? { color: DANGER } : {}),
          }}
        >
          <RefreshCwIcon size={13} />
          <span>{tr("hosted.qrRefreshAction")}</span>
        </button>

        <button
          type="button"
          className="goat2-onb-btn-secondary"
          data-hosted-qr-back=""
          onClick={handleBack}
          style={{ ...SECONDARY_BTN, width: "auto", minHeight: 34, padding: "6px 12px", fontSize: 12 }}
        >
          {tr("authGate.meshJoinDismiss")}
        </button>
      </div>
    </div>
  );
}
