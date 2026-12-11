// Renders automatic Pen 2 mesh join progress inside CloudAuthGate (and Settings > Account):
// joining, pending_approval (with short verification code + full fingerprint), waiting_for_online_member,
// conflict_non_solo (fail-closed T2 protection), refused, and expired.
import { useState } from "react";
import { CheckIcon, CopyIcon, RefreshCwIcon } from "../solarEntry.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { StatusPill } from "../settings/projects/styles.tsx";
import {
  ALERT_BOX,
  BORDER,
  CODE_WELL,
  COMPACT_BTN,
  FONT,
  INK,
  MONO,
  MUTED,
  PRIMARY_BTN,
  QUIET_BTN,
  SECONDARY_BTN,
  SUBTLE_BOX,
  SUCCESS_BOX,
} from "./authGateStyles.ts";
import type { CloudAccountMeshJoinInfo, CloudAuthProvider } from "./cloudAccountCodec.ts";

export interface AccountMeshJoinPanelProps {
  readonly meshJoin: CloudAccountMeshJoinInfo;
  readonly busy?: boolean;
  readonly onRetryStatus: () => void;
  readonly onRetrySignIn: (provider: CloudAuthProvider) => void;
  readonly onCancel: () => void;
}

function blockerCopyKey(blocker: string | null): WebTranslationKey {
  switch (blocker) {
    case "multi_member_mesh":
      return "authGate.meshJoinBlockerMultiMember";
    case "paired_devices":
    case "paired_devices_or_active_pairing":
      return "authGate.meshJoinBlockerPairedDevices";
    case "already_account_bound":
      return "authGate.meshJoinBlockerAccountBound";
    case "active_join_invite":
    case "active_code_join":
      return "authGate.meshJoinBlockerActiveJoin";
    default:
      return "authGate.meshJoinBlockerGeneric";
  }
}

export function AccountMeshJoinPanel({
  meshJoin,
  busy = false,
  onRetryStatus,
  onRetrySignIn,
  onCancel,
}: AccountMeshJoinPanelProps) {
  const tr = useWebT();
  const [copiedId, setCopiedId] = useState(false);

  const handleCopyCode = async (value: string) => {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(value);
        setCopiedId(true);
      }
    } catch {
      setCopiedId(false);
    }
  };

  if (meshJoin.state === "joined") {
    return (
      <div data-auth-gate-mesh-join="joined" role="status" style={SUCCESS_BOX}>
        {tr("authGate.meshJoinJoined")}
      </div>
    );
  }

  if (meshJoin.state === "joining") {
    return (
      <div
        data-auth-gate-mesh-join="joining"
        className="goat2-onb-well"
        style={SUBTLE_BOX}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 550, color: INK }}>
            {tr("authGate.meshJoinJoiningTitle")}
          </span>
          <StatusPill label={tr("authGate.meshJoinStatusConnecting")} tone="warn" dot />
        </div>
        <p style={{ margin: 0, fontFamily: FONT, fontSize: 12, lineHeight: "18px", color: MUTED }}>
          {tr("authGate.meshJoinJoiningHint")}
        </p>
        <div style={{ display: "flex", justifyContent: "flex-end" }}>
          <button
            type="button"
            className="goat2-onb-btn-quiet"
            data-mesh-join-cancel=""
            disabled={busy}
            onClick={onCancel}
            style={{ ...QUIET_BTN, fontSize: 12, minHeight: 32 }}
          >
            {tr("onboarding.action.cancel")}
          </button>
        </div>
      </div>
    );
  }

  if (meshJoin.state === "pending_approval") {
    const shortCode = meshJoin.requestId ?? meshJoin.fingerprint?.slice(0, 9) ?? "";
    return (
      <div
        data-auth-gate-mesh-join="pending_approval"
        className="goat2-onb-well"
        style={SUBTLE_BOX}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
          <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, color: INK }}>
            {tr("authGate.meshJoinPendingTitle")}
          </span>
          <StatusPill label={tr("authGate.meshJoinStatusPending")} tone="warn" dot />
        </div>

        <p style={{ margin: 0, fontFamily: FONT, fontSize: 12.5, lineHeight: "18px", color: MUTED }}>
          {meshJoin.queuedBy
            ? tr("authGate.meshJoinPendingQueuedBy", { machine: meshJoin.queuedBy })
            : tr("authGate.meshJoinPendingHint")}
        </p>

        {shortCode ? (
          <div
            data-mesh-join-code-plate=""
            style={{
              backgroundColor: CODE_WELL,
              border: `1px solid ${BORDER}`,
              borderRadius: 10,
              padding: "12px 14px",
              display: "flex",
              flexDirection: "column",
              gap: 6,
            }}
          >
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
              <span style={{ fontFamily: FONT, fontSize: 11.5, fontWeight: 550, color: MUTED }}>
                {tr("authGate.meshJoinVerificationCodeLabel")}
              </span>
              <button
                type="button"
                className="goat2-onb-btn-secondary"
                data-mesh-join-copy=""
                onClick={() => void handleCopyCode(meshJoin.fingerprint ?? shortCode)}
                style={{ ...COMPACT_BTN, minHeight: 28, padding: "4px 8px" }}
              >
                {copiedId ? <CheckIcon size={12} /> : <CopyIcon size={12} />}
                <span>{copiedId ? tr("settings.account.copiedAction") : tr("settings.account.copyCodeAction")}</span>
              </button>
            </div>
            <output
              data-mesh-join-request-id=""
              style={{
                fontFamily: MONO,
                fontSize: 22,
                fontWeight: 600,
                letterSpacing: "0.08em",
                fontVariantNumeric: "tabular-nums",
                color: INK,
              }}
            >
              {shortCode}
            </output>
            {meshJoin.fingerprint ? (
              <div
                data-mesh-join-fingerprint=""
                style={{
                  fontFamily: MONO,
                  fontSize: 11,
                  lineHeight: "16px",
                  color: MUTED,
                  overflowWrap: "anywhere",
                }}
              >
                {meshJoin.fingerprint}
              </div>
            ) : null}
          </div>
        ) : null}

        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
          <button
            type="button"
            className="goat2-onb-btn-secondary"
            data-mesh-join-refresh=""
            disabled={busy}
            onClick={onRetryStatus}
            style={COMPACT_BTN}
          >
            <RefreshCwIcon size={13} />
            <span>{tr("authGate.meshJoinCheckNow")}</span>
          </button>
          <button
            type="button"
            className="goat2-onb-btn-quiet"
            data-mesh-join-cancel=""
            disabled={busy}
            onClick={onCancel}
            style={{ ...QUIET_BTN, fontSize: 12, minHeight: 32 }}
          >
            {tr("onboarding.action.cancel")}
          </button>
        </div>
      </div>
    );
  }

  if (meshJoin.state === "waiting_for_online_member") {
    return (
      <div
        data-auth-gate-mesh-join="waiting_for_online_member"
        className="goat2-onb-well"
        style={SUBTLE_BOX}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
          <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, color: INK }}>
            {tr("authGate.meshJoinWaitingTitle")}
          </span>
          <StatusPill label={tr("authGate.meshJoinStatusWaiting")} tone="warn" dot />
        </div>
        <p style={{ margin: 0, fontFamily: FONT, fontSize: 12.5, lineHeight: "18px", color: MUTED }}>
          {tr("authGate.meshJoinWaitingHint")}
        </p>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
          <button
            type="button"
            className="goat2-onb-btn-secondary"
            data-mesh-join-refresh=""
            disabled={busy}
            onClick={onRetryStatus}
            style={COMPACT_BTN}
          >
            <RefreshCwIcon size={13} />
            <span>{tr("authGate.meshJoinCheckNow")}</span>
          </button>
          <button
            type="button"
            className="goat2-onb-btn-quiet"
            data-mesh-join-cancel=""
            disabled={busy}
            onClick={onCancel}
            style={{ ...QUIET_BTN, fontSize: 12, minHeight: 32 }}
          >
            {tr("onboarding.action.cancel")}
          </button>
        </div>
      </div>
    );
  }

  if (meshJoin.state === "conflict_non_solo") {
    return (
      <div
        data-auth-gate-mesh-join="conflict_non_solo"
        style={{ display: "flex", flexDirection: "column", gap: 12 }}
      >
        <div role="alert" style={ALERT_BOX}>
          <div style={{ fontWeight: 600, marginBottom: 4 }}>
            {tr("authGate.meshJoinConflictTitle")}
          </div>
          <div>{tr(blockerCopyKey(meshJoin.blocker))}</div>
        </div>
        <button
          type="button"
          className="goat2-onb-btn-secondary"
          data-mesh-join-cancel=""
          disabled={busy}
          onClick={onCancel}
          style={SECONDARY_BTN}
        >
          {tr("authGate.meshJoinDismiss")}
        </button>
      </div>
    );
  }

  // refused | expired
  return (
    <div
      data-auth-gate-mesh-join={meshJoin.state}
      style={{ display: "flex", flexDirection: "column", gap: 12 }}
    >
      <div role="alert" style={ALERT_BOX}>
        <div style={{ fontWeight: 600, marginBottom: 4 }}>
          {meshJoin.state === "expired"
            ? tr("authGate.meshJoinExpiredTitle")
            : tr("authGate.meshJoinRefusedTitle")}
        </div>
        <div>
          {meshJoin.reason ??
            (meshJoin.state === "expired"
              ? tr("authGate.meshJoinExpiredHint")
              : tr("authGate.meshJoinRefusedHint"))}
        </div>
      </div>
      <div style={{ display: "flex", gap: 8 }}>
        {meshJoin.requiresSignIn || meshJoin.canRetry ? (
          <button
            type="button"
            className="goat2-onb-btn-primary"
            data-mesh-join-retry-signin=""
            disabled={busy}
            onClick={() => onRetrySignIn("google")}
            style={PRIMARY_BTN}
          >
            {tr("authGate.meshJoinSignInAgain")}
          </button>
        ) : null}
        <button
          type="button"
          className="goat2-onb-btn-secondary"
          data-mesh-join-cancel=""
          disabled={busy}
          onClick={onCancel}
          style={SECONDARY_BTN}
        >
          {tr("authGate.meshJoinDismiss")}
        </button>
      </div>
    </div>
  );
}
