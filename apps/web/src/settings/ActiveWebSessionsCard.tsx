// Active Temporary Web Sessions + Real-Time Alert + Pending Phone Approval-Key Confirmation card,
// mounted inside existing Settings > Account (keeps Settings IA strictly at 5 groups · 15 pages).
// Recessed Precision / Layered Neutral tokens, ZERO useEffect hooks, ZERO accent bars.
import { useState, useSyncExternalStore, type CSSProperties } from "react";
import {
  useWebSessionsStore,
  webSessionsStore,
} from "../auth/webSessionsStore.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebLocale, useWebT, type WebLocale } from "../i18n/index.ts";
import {
  formatSignPubFingerprint,
  phoneSignKeyBindsStoreFor,
} from "../onboarding/phoneSignKeyBindsStore.ts";
import { INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { RefreshCwIcon, ShieldCheckIcon, TriangleAlertIcon } from "../solarEntry.ts";
import { SettingsSkeleton } from "./SettingsPageShell.tsx";
import {
  CARD_STYLE,
  CardHeader,
  SECONDARY_BUTTON,
  StatusPill,
  disabledStyle,
} from "./projects/styles.tsx";
import { localizeFixedMessage } from "./fixedMessages.ts";
import { uiDateTimeFormat } from "../uiDateTime.ts";
import { localizeDurationText } from "../durationText.ts";

const MONO = "ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace";
const DANGER_TEXT = "var(--signal-danger-text, var(--goat2-danger, #B42318))";
const DANGER_BORDER = "var(--goat2-danger-border, rgba(216, 58, 58, 0.28))";
const CODE_WELL = "var(--surface-code-well, var(--goat2-surface-subtle, #F7F7F8))";

const ROW_STYLE: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 12,
  flexWrap: "wrap",
  paddingTop: 10,
  borderTop: `1px solid ${LINE}`,
};

const DANGER_BTN: CSSProperties = {
  ...SECONDARY_BUTTON,
  border: `1px solid ${DANGER_BORDER}`,
  color: DANGER_TEXT,
};

function formatTimeRemaining(expiresAtIso: string, nowMs: number, locale: WebLocale): string {
  const target = Date.parse(expiresAtIso);
  if (!Number.isFinite(target)) return "0:00";
  const remainingSec = Math.max(0, Math.ceil((target - nowMs) / 1000));
  const hours = Math.floor(remainingSec / 3600);
  const mins = Math.floor((remainingSec % 3600) / 60);
  const secs = remainingSec % 60;
  if (hours > 0) return localizeDurationText(`${hours}h ${String(mins).padStart(2, "0")}m`, locale);
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

function formatStartedLabel(createdAtIso: string, locale: WebLocale): string {
  const ts = Date.parse(createdAtIso);
  if (!Number.isFinite(ts)) return createdAtIso;
  try {
    return uiDateTimeFormat({ hour: "2-digit", minute: "2-digit" }, locale).format(ts);
  } catch {
    return createdAtIso;
  }
}

function displayHost(origin: string): string {
  try {
    return new URL(origin).host || origin;
  } catch {
    return origin;
  }
}

export function ActiveWebSessionsCard() {
  const webT = useWebT();
  const locale = useWebLocale();
  const client = useOptionalHostClient();
  const snap = useWebSessionsStore(client);
  const signKeyBinds = phoneSignKeyBindsStoreFor(client);
  const pendingBinds = useSyncExternalStore(
    signKeyBinds.subscribe,
    signKeyBinds.getSnapshot,
    signKeyBinds.getSnapshot,
  );
  const [busyBindIds, setBusyBindIds] = useState<Readonly<Record<string, "approve" | "deny">>>({});
  const [bindError, setBindError] = useState<string | null>(null);

  const handleBindDecision = async (bindId: string, accept: boolean) => {
    setBindError(null);
    setBusyBindIds((prev) => ({ ...prev, [bindId]: accept ? "approve" : "deny" }));
    const result = await signKeyBinds.answer(bindId, accept);
    setBusyBindIds((prev) => {
      const next = { ...prev };
      delete next[bindId];
      return next;
    });
    if (!result.ok) {
      setBindError(localizeFixedMessage(result.message));
    }
  };

  const pendingSet = new Set(snap.pendingRevokeIds);
  const revokingSet = new Set(snap.revokingIds);
  const hasMultiple = snap.sessions.length > 1;

  return (
    <section
      aria-label={webT("settings.account.webSessionsTitle")}
      data-active-web-sessions-card=""
      style={CARD_STYLE}
    >
      <CardHeader
        title={webT("settings.account.webSessionsTitle")}
        description={webT("settings.account.webSessionsSubtitle")}
        action={
          <div style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
            {hasMultiple ? (
              <button
                type="button"
                data-web-sessions-revoke-all=""
                disabled={snap.revokingAll}
                onClick={() => void webSessionsStore.revokeAll()}
                style={{ ...DANGER_BTN, ...disabledStyle(snap.revokingAll) }}
              >
                {snap.revokingAll
                  ? webT("settings.account.webSessionsRevokingAction")
                  : webT("settings.account.webSessionsRevokeAllAction")}
              </button>
            ) : null}
            <button
              type="button"
              data-web-sessions-refresh=""
              aria-label={webT("settings.account.refreshStatusAction")}
              disabled={snap.phase === "loading"}
              onClick={() => void webSessionsStore.refresh({ silent: false })}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(snap.phase === "loading") }}
            >
              <RefreshCwIcon size={13} />
            </button>
          </div>
        }
      />

      {snap.alert !== null ? (
        <div
          role="alert"
          data-web-session-alert={snap.alert.sessionId}
          style={{
            backgroundColor: CODE_WELL,
            border: `1px solid ${DANGER_BORDER}`,
            borderRadius: "var(--radius-control)",
            padding: "10px 12px",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            flexWrap: "wrap",
          }}
        >
          <div style={{ display: "flex", alignItems: "flex-start", gap: 8, minWidth: 0, flex: "1 1 220px" }}>
            <TriangleAlertIcon size={15} style={{ color: DANGER_TEXT, flexShrink: 0, marginTop: 2 }} />
            <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
              <span style={{ ...text(13, INK, 600) }}>
                {webT("settings.account.webSessionsAlertTitle")}
              </span>
              <span style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>
                {webT("settings.account.webSessionsAlertDetail", {
                  origin: displayHost(snap.alert.origin),
                  browser: snap.alert.browserLabel ?? webT("settings.account.webSessionsUnknownBrowser"),
                })}
                {snap.alert.ipRegion ? ` · ${snap.alert.ipRegion}` : ""}
              </span>
            </div>
          </div>
          <div style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
            <button
              type="button"
              data-web-session-alert-revoke={snap.alert.sessionId}
              disabled={revokingSet.has(snap.alert.sessionId)}
              onClick={() => {
                if (snap.alert) void webSessionsStore.revoke(snap.alert.sessionId);
              }}
              style={{ ...DANGER_BTN, ...disabledStyle(revokingSet.has(snap.alert.sessionId)) }}
            >
              {webT("settings.account.webSessionsRevokeNowAction")}
            </button>
            <button
              type="button"
              data-web-session-alert-dismiss=""
              onClick={webSessionsStore.dismissAlert}
              style={SECONDARY_BUTTON}
            >
              {webT("settings.account.dismissNoticeAction")}
            </button>
          </div>
        </div>
      ) : null}

      {snap.lastRevokeStatus === "pending_revoke" ? (
        <div
          role="status"
          data-web-sessions-pending-revoke-notice=""
          style={{
            backgroundColor: CODE_WELL,
            borderRadius: "var(--radius-control)",
            padding: "10px 12px",
            ...text(12, MUTED),
          }}
        >
          {webT("settings.account.webSessionsPendingRevokeNote")}
        </div>
      ) : null}

      {snap.error ? (
        <div
          role="alert"
          data-web-sessions-error=""
          style={{
            backgroundColor: CODE_WELL,
            border: `1px solid ${DANGER_BORDER}`,
            borderRadius: "var(--radius-control)",
            padding: "10px 12px",
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            flexWrap: "wrap",
          }}
        >
          <span style={text(12, DANGER_TEXT)}>{snap.error}</span>
          <button
            type="button"
            onClick={() => void webSessionsStore.refresh({ silent: false })}
            style={SECONDARY_BUTTON}
          >
            {webT("settings.account.retryAction")}
          </button>
        </div>
      ) : null}

      {snap.phase === "loading" && snap.sessions.length === 0 ? (
        <SettingsSkeleton
          compact
          rows={2}
          label={webT("settings.account.webSessionsLoading")}
          dataAttr={{ "data-web-sessions-loading": "" }}
        />
      ) : snap.sessions.length === 0 ? (
        <div
          data-web-sessions-empty=""
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 4,
          }}
        >
          <span style={text(13, INK, 500)}>{webT("settings.account.webSessionsEmptyTitle")}</span>
          <span style={text(12, MUTED)}>{webT("settings.account.webSessionsEmptyDetail")}</span>
        </div>
      ) : (
        <div data-web-sessions-list="" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          {snap.sessions.map((session) => {
            const isPendingRevoke = pendingSet.has(session.sessionId);
            const isRevoking = revokingSet.has(session.sessionId) || snap.revokingAll;
            return (
              <div
                key={session.sessionId}
                data-web-session-row={session.sessionId}
                style={ROW_STYLE}
              >
                <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0, flex: "1 1 240px" }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                    <span style={{ ...text(13, INK, 600), overflowWrap: "anywhere" }}>
                      {displayHost(session.origin)}
                    </span>
                    <StatusPill
                      label={
                        isPendingRevoke
                          ? webT("settings.account.webSessionsStatusPendingRevoke")
                          : session.connected
                            ? webT("settings.account.webSessionsStatusConnected")
                            : webT("settings.account.webSessionsStatusActive")
                      }
                      tone={isPendingRevoke ? "warn" : session.connected ? "ready" : "muted"}
                      dot
                    />
                  </div>
                  <div style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>
                    {[
                      session.browserLabel ?? webT("settings.account.webSessionsUnknownBrowser"),
                      session.ipRegion,
                      webT("settings.account.webSessionsStartedAt", {
                        time: formatStartedLabel(session.createdAt, locale),
                      }),
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </div>
                  <div
                    data-web-session-expires={session.sessionId}
                    style={{
                      fontFamily: MONO,
                      fontSize: 12,
                      fontVariantNumeric: "tabular-nums",
                      color: MUTED,
                    }}
                  >
                    {webT("hosted.tempSessionTimeLeft", {
                      time: formatTimeRemaining(session.expiresAt, snap.nowMs, locale),
                    })}
                  </div>
                </div>

                <button
                  type="button"
                  data-web-session-revoke={session.sessionId}
                  disabled={isRevoking}
                  onClick={() => void webSessionsStore.revoke(session.sessionId)}
                  style={{ ...DANGER_BTN, ...disabledStyle(isRevoking) }}
                >
                  {isRevoking
                    ? webT("settings.account.webSessionsRevokingAction")
                    : webT("settings.account.webSessionsRevokeAction")}
                </button>
              </div>
            );
          })}
        </div>
      )}

      {pendingBinds.length > 0 ? (
        <div
          data-account-sign-key-binds=""
          style={{ display: "flex", flexDirection: "column", gap: 10, paddingTop: 4 }}
        >
          {bindError ? (
            <div role="alert" style={text(12, DANGER_TEXT)}>
              {bindError}
            </div>
          ) : null}
          {pendingBinds.map((bind) => {
            const busy = busyBindIds[bind.bindId] !== undefined;
            return (
              <div
                key={bind.bindId}
                data-account-sign-key-bind={bind.bindId}
                style={ROW_STYLE}
              >
                <div style={{ display: "flex", alignItems: "flex-start", gap: 8, minWidth: 0, flex: "1 1 240px" }}>
                  <ShieldCheckIcon size={15} style={{ color: MUTED, flexShrink: 0, marginTop: 2 }} />
                  <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                    <span style={text(13, INK, 600)}>
                      {webT("settings.account.pendingSignKeyBindTitle", { phoneName: bind.phoneName })}
                    </span>
                    <span
                      style={{
                        fontFamily: MONO,
                        fontSize: 12,
                        fontVariantNumeric: "tabular-nums",
                        color: MUTED,
                      }}
                    >
                      {formatSignPubFingerprint(bind.signPub)}
                    </span>
                  </div>
                </div>
                <div style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                  <button
                    type="button"
                    data-account-sign-key-deny={bind.bindId}
                    disabled={busy}
                    onClick={() => void handleBindDecision(bind.bindId, false)}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                  >
                    {webT("onboarding.signKeyBind.declineAction")}
                  </button>
                  <button
                    type="button"
                    data-account-sign-key-approve={bind.bindId}
                    disabled={busy}
                    onClick={() => void handleBindDecision(bind.bindId, true)}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                  >
                    {webT("onboarding.signKeyBind.approveAction")}
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      ) : null}
    </section>
  );
}
