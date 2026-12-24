// Renders automatic Pen 2 mesh join progress inside CloudAuthGate (and Settings > Account):
// joining, pending_approval (with 90s mobile QR + independent 6-digit verification code + desktop fallback),
// waiting_for_online_member, conflict_non_solo (fail-closed T2 protection), refused, and expired. Every state that
// waits for or lost another computer also offers the ways on without it (MeshJoinRecoveryLadder.tsx).
import "./recessedOnboarding.css";
import { useState, useSyncExternalStore } from "react";
import { QRCodeSvg } from "../components/ui/qr-code.tsx";
import { CheckIcon, CopyIcon, ExternalLinkIcon, RefreshCwIcon } from "../solarEntry.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { StatusPill } from "../settings/projects/styles.tsx";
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
  PRIMARY_BTN,
  QUIET_BTN,
  SECONDARY_BTN,
  SUBTLE_BOX,
  SUCCESS_BOX,
} from "./authGateStyles.ts";
import { hasDesktopOpener, openInDesktopBrowser } from "./browserTab.ts";
import {
  FLEET_RESET_HELP_URL,
  type CloudAccountMeshJoinInfo,
  type CloudAuthProvider,
  type CloudMeshJoinRefusalCode,
} from "./cloudAccountCodec.ts";
import { isReplaceRunning, useDeviceReplacement, withdrawDeviceReplacement } from "./deviceReplacementStore.ts";
import { FleetResetRung, HubChoice, MeshJoinRecoveryLadder } from "./MeshJoinRecoveryLadder.tsx";
import { ReplaceProgressCard } from "./ReplaceProgressCard.tsx";
import { formatRemaining, useSecond } from "./recoveryTime.ts";
import { buildSafeMeshJoinQrUri } from "./meshJoinQrUri.ts";

export interface AccountMeshJoinPanelProps {
  readonly meshJoin: CloudAccountMeshJoinInfo;
  readonly busy?: boolean;
  readonly nowMs?: number;
  readonly preferredProvider?: CloudAuthProvider;
  readonly qrError?: string | null;
  readonly onRetryStatus: () => void;
  readonly onRefreshQr?: () => void;
  readonly onRetrySignIn: (provider: CloudAuthProvider) => void;
  readonly onUseLocalWhileWaiting?: (() => void) | undefined;
  readonly onCancel: () => void;
}

let fallbackClockNowMs = Date.now();
const fallbackClockListeners = new Set<() => void>();
let fallbackClockTimer: ReturnType<typeof setInterval> | null = null;

function subscribeFallbackClock(listener: () => void): () => void {
  fallbackClockListeners.add(listener);
  if (fallbackClockListeners.size === 1) {
    fallbackClockNowMs = Date.now();
    fallbackClockTimer = setInterval(() => {
      fallbackClockNowMs = Date.now();
      for (const l of fallbackClockListeners) l();
    }, 1000);
  }
  return () => {
    fallbackClockListeners.delete(listener);
    if (fallbackClockListeners.size === 0 && fallbackClockTimer !== null) {
      clearInterval(fallbackClockTimer);
      fallbackClockTimer = null;
    }
  };
}

function noopSubscribeClock(): () => void {
  return () => {};
}

function getFallbackClockNowMs(): number {
  return fallbackClockNowMs;
}

function formatSixDigitCode(code: string): string {
  const digits = code.replace(/\D/g, "");
  if (digits.length === 6) {
    return `${digits.slice(0, 3)} ${digits.slice(3, 6)}`;
  }
  return code;
}

function formatQrCountdown(expiresAtMs: number, nowMs: number): string {
  const remainingSec = Math.max(0, Math.ceil((expiresAtMs - nowMs) / 1000));
  const mins = Math.floor(remainingSec / 60);
  const secs = remainingSec % 60;
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

function blockerCopyKey(blocker: string | null): WebTranslationKey {
  switch (blocker) {
    case "multi_member_mesh":
      return "authGate.meshJoinBlockerMultiMember";
    case "multi_member_mesh_bound":
      return "authGate.meshJoinBlockerMultiMemberBound";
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

function refusalCopyKey(code: CloudMeshJoinRefusalCode | undefined): WebTranslationKey | null {
  switch (code) {
    case "denied_by_member":
      return "authGate.recovery.deniedHint";
    case "revoked":
      return "authGate.recovery.revokedHint";
    case "not_member":
      return "authGate.recovery.notMemberHint";
    case "binding_mismatch":
      return "authGate.recovery.bindingHint";
    case "account_deleting":
      return "authGate.recovery.deletingHint";
    default:
      return null;
  }
}

/** After a denial: why the wait is that long, and how the computer that declined can end it. */
function DenialHelp({ untilMs }: { readonly untilMs: number | undefined }) {
  const tr = useWebT();
  const nowMs = useSecond();
  if (untilMs !== undefined && untilMs <= nowMs) return null;
  return (
    <div data-mesh-join-denied-help="" className="goat2-onb-well" style={SUBTLE_BOX}>
      <p style={HELP_TEXT}>{tr(untilMs === undefined ? "authGate.recovery.deniedNoTime" : "authGate.recovery.deniedRule")}</p>
      <p style={HELP_TEXT}>
        {tr("authGate.recovery.deniedUnblock", {
          section: tr("settings.account.recovery.blockedTitle"),
          action: tr("settings.account.recovery.unblock"),
        })}
      </p>
    </div>
  );
}

/** How long the denial still lasts. Its own clock: nowMs stands still while no sign-in is pending. */
function DenialCountdown({ untilMs }: { readonly untilMs: number }) {
  const tr = useWebT();
  const remainingMs = untilMs - useSecond();
  return (
    <div role="timer" aria-live="off" data-mesh-join-denied-timer="" style={{ marginTop: 6, fontWeight: 600, fontVariantNumeric: "tabular-nums" }}>
      {remainingMs > 0
        ? tr("authGate.recovery.deniedWait", { time: formatRemaining(tr, remainingMs, true) })
        : tr("authGate.recovery.deniedOver")}
    </div>
  );
}

const HELP_TEXT = { margin: 0, fontFamily: FONT, fontSize: 12.5, lineHeight: "18px", color: MUTED } as const;
const STATE_STACK = { display: "flex", flexDirection: "column", gap: 20 } as const;

export function AccountMeshJoinPanel(props: AccountMeshJoinPanelProps) {
  const tr = useWebT();
  const replacement = useDeviceReplacement();
  const moving = isReplaceRunning(replacement.status) && replacement.status?.phase !== "armed";
  // The choice to move the Hub here belongs to this join: leaving the join withdraws it first.
  const cancel = () => {
    if (replacement.busy === null && !isReplaceRunning(replacement.status)) {
      props.onCancel();
      return;
    }
    void withdrawDeviceReplacement().then((withdrawn) => {
      if (withdrawn) props.onCancel();
    });
  };
  return (
    <div data-mesh-join-surface="" className="goat2-onb-copy" style={{ display: "flex", flexDirection: "column", gap: 16 }}>
      {moving ? <ReplaceProgressCard fleet={null} hideArmed /> : null}
      {replacement.actionError !== null && !moving ? (
        <div role="alert" data-mesh-join-hub-error="" style={ALERT_BOX}>{tr("authGate.recovery.hubSaveFailed")}</div>
      ) : null}
      <MeshJoinState {...props} onCancel={cancel} />
    </div>
  );
}

function MeshJoinState({
  meshJoin,
  busy = false,
  nowMs,
  preferredProvider = "google",
  qrError = null,
  onRetryStatus,
  onRefreshQr,
  onRetrySignIn,
  onUseLocalWhileWaiting,
  onCancel,
}: AccountMeshJoinPanelProps) {
  const tr = useWebT();
  const [copiedId, setCopiedId] = useState(false);
  const [showOtherWays, setShowOtherWays] = useState(false);
  const fallbackNowMs = useSyncExternalStore(
    nowMs === undefined ? subscribeFallbackClock : noopSubscribeClock,
    getFallbackClockNowMs,
    getFallbackClockNowMs,
  );
  const currentNowMs = nowMs ?? fallbackNowMs;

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
          <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, color: INK }}>
            {tr("authGate.meshJoinJoiningTitle")}
          </span>
          <StatusPill label={tr("authGate.meshJoinStatusConnecting")} tone="info" dot />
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
    const qrExpiresAt = typeof meshJoin.qrExpiresAt === "number" ? meshJoin.qrExpiresAt : null;
    const qrExpired = qrExpiresAt !== null && currentNowMs >= qrExpiresAt;
    const qrRemainingSec = qrExpiresAt !== null ? Math.max(0, Math.ceil((qrExpiresAt - currentNowMs) / 1000)) : null;
    const qrUri = !qrExpired ? buildSafeMeshJoinQrUri(meshJoin, currentNowMs) : null;
    const hasQrSection = qrUri !== null || (qrExpired && Boolean(meshJoin.qrChallenge));
    const formattedVerifyCode = !qrExpired && meshJoin.qrVerifyCode ? formatSixDigitCode(meshJoin.qrVerifyCode) : null;
    const showQrRefreshCta =
      onRefreshQr !== undefined && (qrExpired || (qrRemainingSec !== null && qrRemainingSec <= 25) || hasQrSection);
    return (
      <div data-auth-gate-mesh-join="pending_approval" style={{ ...STATE_STACK, gap: 12 }}>
      <div className="goat2-onb-well" style={SUBTLE_BOX}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
          <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, color: INK }}>
            {tr("authGate.meshJoinPendingTitle")}
          </span>
          <StatusPill label={tr("authGate.meshJoinStatusPending")} tone="warn" dot />
        </div>

        <p style={{ margin: 0, fontFamily: FONT, fontSize: 12.5, lineHeight: "18px", color: MUTED }}>
          {hasQrSection
            ? tr("authGate.meshJoinQrScanHint")
            : meshJoin.queuedBy
              ? tr("authGate.meshJoinPendingQueuedBy", { machine: meshJoin.queuedBy })
              : tr("authGate.meshJoinPendingHint")}
        </p>

        {hasQrSection ? (
          <div
            data-mesh-join-qr-card=""
            style={{
              backgroundColor: CODE_WELL,
              border: `1px solid ${BORDER}`,
              borderRadius: "var(--radius-control)",
              padding: 14,
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              gap: 10,
            }}
          >
            {qrUri !== null ? (
              <div
                data-mesh-join-qr-value={qrUri}
                style={{
                  backgroundColor: "#FFFFFF",
                  border: `1px solid ${BORDER}`,
                  borderRadius: "var(--radius-control)",
                  padding: 10,
                  lineHeight: 0,
                }}
              >
                <QRCodeSvg
                  value={qrUri}
                  size={164}
                  level="M"
                  marginSize={1}
                  title={tr("authGate.meshJoinQrTitle")}
                />
              </div>
            ) : (
              <div
                data-mesh-join-qr-expired=""
                role="status"
                style={{
                  width: 184,
                  height: 184,
                  borderRadius: "var(--radius-control)",
                  border: `1px dashed ${BORDER}`,
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                  textAlign: "center",
                  padding: 14,
                  boxSizing: "border-box",
                  fontFamily: FONT,
                  fontSize: 12.5,
                  color: DANGER,
                }}
              >
                {tr("authGate.meshJoinQrExpired")}
              </div>
            )}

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
              {qrExpiresAt !== null ? (
                <span
                  role="timer"
                  aria-live="off"
                  data-mesh-join-qr-timer=""
                  style={{
                    fontFamily: MONO,
                    fontSize: 12,
                    fontVariantNumeric: "tabular-nums",
                    color: qrExpired ? DANGER : MUTED,
                  }}
                >
                  {qrExpired
                    ? tr("authGate.meshJoinQrExpired")
                    : tr("authGate.expiresIn", { time: formatQrCountdown(qrExpiresAt, currentNowMs) })}
                </span>
              ) : null}

              {showQrRefreshCta ? (
                <button
                  type="button"
                  className="goat2-onb-btn-secondary"
                  data-mesh-join-qr-refresh=""
                  disabled={busy}
                  onClick={onRefreshQr}
                  style={{ ...COMPACT_BTN, minHeight: 30, padding: "4px 10px" }}
                >
                  <RefreshCwIcon size={12} />
                  <span>{tr("authGate.meshJoinQrRefresh")}</span>
                </button>
              ) : null}
            </div>
            {qrError ? (
              <div role="alert" data-mesh-join-qr-error="" style={{ ...ALERT_BOX, width: "100%", boxSizing: "border-box" }}>
                {qrError}
              </div>
            ) : null}
          </div>
        ) : null}

        {formattedVerifyCode ? (
          <div
            data-mesh-join-verify-code-plate=""
            style={{
              backgroundColor: CODE_WELL,
              border: `1px solid ${BORDER}`,
              borderRadius: "var(--radius-control)",
              padding: "12px 14px",
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              gap: 6,
            }}
          >
            <span style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: MUTED, textAlign: "center" }}>
              {tr("authGate.meshJoinQrVerifyCodePrompt")}
            </span>
            <output
              data-mesh-join-verify-code=""
              style={{
                fontFamily: MONO,
                fontSize: 24,
                fontWeight: 600,
                letterSpacing: "0.14em",
                fontVariantNumeric: "tabular-nums",
                color: INK,
              }}
            >
              {formattedVerifyCode}
            </output>
          </div>
        ) : null}

        {shortCode ? (
          <div
            data-mesh-join-code-plate=""
            style={{
              backgroundColor: CODE_WELL,
              border: `1px solid ${BORDER}`,
              borderRadius: "var(--radius-control)",
              padding: "12px 14px",
              display: "flex",
              flexDirection: "column",
              gap: 6,
            }}
          >
            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
              <span style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: MUTED }}>
                {tr("authGate.meshJoinVerificationCodeLabel")}
              </span>
              <button
                type="button"
                className="goat2-onb-btn-secondary"
                data-mesh-join-copy=""
                onClick={() => void handleCopyCode(shortCode)}
                style={{ ...COMPACT_BTN, minHeight: 32, padding: "4px 10px" }}
              >
                {copiedId ? <CheckIcon size={12} /> : <CopyIcon size={12} />}
                <span>{copiedId ? tr("settings.account.copiedAction") : tr("settings.account.copyCodeAction")}</span>
              </button>
            </div>
            <output
              data-mesh-join-request-id=""
              style={{
                fontFamily: MONO,
                fontSize: hasQrSection ? 14 : 22,
                fontWeight: 600,
                letterSpacing: "0.08em",
                fontVariantNumeric: "tabular-nums",
                color: INK,
                overflowWrap: "anywhere",
              }}
            >
              {shortCode}
            </output>
            {meshJoin.fingerprint ? (() => {
              const groups = meshJoin.fingerprint.trim().split(/\s+/);
              const isTenGroups = groups.length === 10;
              return (
                <div
                  data-mesh-join-fingerprint=""
                  style={
                    isTenGroups
                      ? {
                          display: "grid",
                          gridTemplateColumns: "repeat(5, max-content)",
                          gap: "2px 10px",
                          fontFamily: MONO,
                          fontSize: 12,
                          lineHeight: "16px",
                          color: MUTED,
                        }
                      : {
                          fontFamily: MONO,
                          fontSize: 12,
                          lineHeight: "16px",
                          color: MUTED,
                          overflowWrap: "anywhere",
                        }
                  }
                >
                  {isTenGroups
                    ? groups.map((group, idx) => (
                        <span key={`${idx}-${group}`}>
                          {group}
                          {idx < groups.length - 1 ? " " : ""}
                        </span>
                      ))
                    : meshJoin.fingerprint}
                </div>
              );
            })() : null}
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
        <HubChoice />
        <button
          type="button"
          className="goat2-onb-btn-quiet"
          data-mesh-join-other-ways=""
          aria-expanded={showOtherWays}
          onClick={() => setShowOtherWays((shown) => !shown)}
          style={{ ...QUIET_BTN, fontSize: 12, minHeight: 32, alignSelf: "center" }}
        >
          {tr("authGate.recovery.pendingToggle")}
        </button>
        {showOtherWays ? <MeshJoinRecoveryLadder meshJoin={meshJoin} provider={preferredProvider} hubChoice={false} /> : null}
      </div>
    );
  }

  if (meshJoin.state === "waiting_for_online_member") {
    return (
      <div data-auth-gate-mesh-join="waiting_for_online_member" style={STATE_STACK}>
      <div className="goat2-onb-well" style={SUBTLE_BOX}>
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
          <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, color: INK }}>
            {tr("authGate.meshJoinWaitingTitle")}
          </span>
          <StatusPill label={tr("authGate.meshJoinStatusWaiting")} tone="warn" dot />
        </div>
        <p style={{ margin: 0, fontFamily: FONT, fontSize: 12.5, lineHeight: "18px", color: MUTED }}>
          {tr(meshJoin.listedHostCount === 0 ? "authGate.recovery.listedNone" : "authGate.meshJoinWaitingHint")}
        </p>
        {meshJoin.listedHostCount ? (
          <p data-mesh-join-listed-hosts="" style={{ margin: 0, fontFamily: FONT, fontSize: 12, lineHeight: "18px", color: MUTED }}>
            {tr("authGate.recovery.listed", { count: meshJoin.listedHostCount })}
          </p>
        ) : null}
        {meshJoin.listedHostCount === 0 ? null : <p data-mesh-join-phone-note="" style={{ ...HELP_TEXT, fontSize: 12 }}>{tr("authGate.recovery.waitingPhone")}</p>}
        {onUseLocalWhileWaiting ? (
          <button
            type="button"
            className="goat2-onb-btn-primary"
            data-mesh-join-use-local=""
            onClick={onUseLocalWhileWaiting}
            style={PRIMARY_BTN}
          >
            {tr("authGate.startOnThisComputer")}
          </button>
        ) : null}
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
          <button
            type="button"
            className="goat2-onb-btn-secondary"
            data-mesh-join-retry-signin={meshJoin.requiresSignIn ? "" : undefined}
            data-mesh-join-refresh={meshJoin.requiresSignIn ? undefined : ""}
            disabled={busy}
            onClick={meshJoin.requiresSignIn ? () => onRetrySignIn(preferredProvider) : onRetryStatus}
            style={COMPACT_BTN}
          >
            <RefreshCwIcon size={13} />
            <span>{meshJoin.requiresSignIn ? tr("authGate.meshJoinSignInAgain") : tr("authGate.meshJoinCheckNow")}</span>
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
        <MeshJoinRecoveryLadder meshJoin={meshJoin} provider={preferredProvider} />
      </div>
    );
  }

  if (meshJoin.state === "conflict_non_solo") {
    // #6233: a fleet of several machines while the account holds another fleet. The way to keep this fleet is a fleet
    // reset where the login service has it (#7089), else a support request, then signing in again.
    const canReset = meshJoin.fleetResetSupported === true && meshJoin.blocker !== "multi_member_mesh_bound" && meshJoin.blocker !== "already_account_bound";
    const registeredFleet = meshJoin.blocker === "multi_member_mesh" && !canReset ? meshJoin.targetMeshId : null;
    const unknownBlocker = blockerCopyKey(meshJoin.blocker) === "authGate.meshJoinBlockerGeneric";
    // A bound fleet of several machines has to be left first; every other blocker can be cleared and tried again.
    const canSignInAgain = meshJoin.blocker !== "multi_member_mesh_bound";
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
        {registeredFleet !== null ? (
          <div data-mesh-join-keep-fleet="" className="goat2-onb-well" style={SUBTLE_BOX}>
            <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, color: INK }}>
              {tr("authGate.meshJoinKeepFleetTitle")}
            </span>
            <p style={{ margin: 0, fontFamily: FONT, fontSize: 12.5, lineHeight: "18px", color: MUTED }}>
              {tr("authGate.meshJoinKeepFleetHint")}
            </p>
            <div
              style={{
                backgroundColor: CODE_WELL,
                border: `1px solid ${BORDER}`,
                borderRadius: "var(--radius-control)",
                padding: "10px 12px",
                display: "flex",
                flexDirection: "column",
                gap: 6,
              }}
            >
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
                <span style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: MUTED }}>
                  {tr("authGate.meshJoinRegisteredFleetLabel")}
                </span>
                <button
                  type="button"
                  className="goat2-onb-btn-secondary"
                  data-mesh-join-copy-fleet=""
                  onClick={() => void handleCopyCode(registeredFleet)}
                  style={{ ...COMPACT_BTN, minHeight: 32, padding: "4px 10px" }}
                >
                  {copiedId ? <CheckIcon size={12} /> : <CopyIcon size={12} />}
                  <span>{copiedId ? tr("settings.account.copiedAction") : tr("settings.account.copyIdShort")}</span>
                </button>
              </div>
              <output
                data-mesh-join-registered-fleet=""
                style={{ fontFamily: MONO, fontSize: 13, fontWeight: 600, color: INK, overflowWrap: "anywhere" }}
              >
                {registeredFleet}
              </output>
            </div>
            <a
              href={FLEET_RESET_HELP_URL}
              target="_blank"
              rel="noopener noreferrer"
              className="goat2-onb-btn-secondary"
              data-mesh-join-request-reset=""
              onClick={(event) => {
                if (!hasDesktopOpener()) return;
                event.preventDefault();
                void openInDesktopBrowser(FLEET_RESET_HELP_URL);
              }}
              style={{ ...SECONDARY_BTN, textDecoration: "none" }}
            >
              <ExternalLinkIcon size={14} />
              <span>{tr("authGate.meshJoinContactSupport")}</span>
            </a>
          </div>
        ) : null}
        {canReset || (unknownBlocker && meshJoin.targetMeshId !== null) ? (
          <FleetResetRung
            meshJoin={meshJoin}
            provider={preferredProvider}
            title={tr(meshJoin.blocker === "multi_member_mesh" ? "authGate.meshJoinKeepFleetTitle" : "authGate.recovery.resetHeading")}
          />
        ) : null}
        <div style={{ display: "flex", gap: 8 }}>
          {canSignInAgain ? (
            <button
              type="button"
              className="goat2-onb-btn-primary"
              data-mesh-join-retry-signin=""
              disabled={busy}
              onClick={() => onRetrySignIn(preferredProvider)}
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

  // refused | expired
  const refusalKey = meshJoin.state === "refused" ? refusalCopyKey(meshJoin.refusalCode) : null;
  const deniedUntilMs = meshJoin.refusalCode === "denied_by_member" ? meshJoin.deniedUntilMs : undefined;
  return (
    <div data-auth-gate-mesh-join={meshJoin.state} style={STATE_STACK}>
      <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
        <div role="alert" style={ALERT_BOX}>
          <div style={{ fontWeight: 600, marginBottom: 4 }}>
            {meshJoin.state === "expired"
              ? tr("authGate.meshJoinExpiredTitle")
              : tr("authGate.meshJoinRefusedTitle")}
          </div>
          <div>
            {refusalKey !== null
              ? tr(refusalKey)
              : (meshJoin.reason ??
                (meshJoin.state === "expired"
                  ? tr("authGate.meshJoinExpiredHint")
                  : tr("authGate.meshJoinRefusedHint")))}
          </div>
          {deniedUntilMs !== undefined ? <DenialCountdown untilMs={deniedUntilMs} /> : null}
        </div>
        {meshJoin.refusalCode === "denied_by_member" ? <DenialHelp untilMs={deniedUntilMs} /> : null}
        <div style={{ display: "flex", gap: 8 }}>
          {meshJoin.requiresSignIn || meshJoin.canRetry ? (
            <button
              type="button"
              // Asking again under a denial is refused, so it does not lead; the invite code below gets past it.
              className={deniedUntilMs === undefined ? "goat2-onb-btn-primary" : "goat2-onb-btn-secondary"}
              data-mesh-join-retry-signin=""
              disabled={busy}
              onClick={() => onRetrySignIn(preferredProvider)}
              style={deniedUntilMs === undefined ? PRIMARY_BTN : SECONDARY_BTN}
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
      {meshJoin.refusalCode !== "account_deleting" ? (
        <MeshJoinRecoveryLadder meshJoin={meshJoin} provider={preferredProvider} />
      ) : null}
    </div>
  );
}
