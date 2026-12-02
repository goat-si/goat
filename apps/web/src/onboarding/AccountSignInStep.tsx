// J0 Onboarding › Account sign-in step (UX-P10-ACCOUNT):
// Linear choice between signing in (browser/device-code handoff -> Home or Join setup)
// and continuing locally without an account (persisted preference -> local setup).
import { useState, type CSSProperties } from "react";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import {
  accountSignInFlowKey,
  formatExpiryDisplay,
  getAccountInitials,
  openSafeExternalUrl,
  sanitizeExternalUrl,
  writeLocalOnlyPreference,
  type AccountSessionState,
} from "../settings/AccountSettingsPage.tsx";
import {
  CARD_STYLE,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SUBTLE_BOX_STYLE,
  StatusPill,
  disabledStyle,
} from "../settings/projects/styles.tsx";
import {
  CheckIcon,
  CopyIcon,
  ExternalLinkIcon,
  LaptopIcon,
  RefreshCwIcon,
  ShieldCheckIcon,
  UserRoundIcon,
} from "../v1/components/solar/index.tsx";

export interface AccountSignInStepProps {
  readonly session?: AccountSessionState | undefined;
  readonly onStartSignIn?: (() => Promise<void> | void) | undefined;
  readonly onCancelSignIn?: (() => Promise<void> | void) | undefined;
  readonly onContinueLocalOnly?: (() => Promise<void> | void) | undefined;
  readonly onSetupHome?: (() => void) | undefined;
  readonly onJoinHome?: (() => void) | undefined;
  readonly onCompleteLocal?: (() => void) | undefined;
  readonly onOpenExternalUrl?: ((url: string) => void) | undefined;
  readonly hostConnected?: boolean | undefined;
  readonly authAvailable?: boolean | undefined;
}

type LocalStepPhase = "choose" | "local_ready" | "error";
type BusyKind = "sign_in" | "cancel" | "local" | null;

const SHELL_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-canvas, #FFFFFF)",
  display: "flex",
  flex: "1 1 0%",
  justifyContent: "center",
  alignItems: "flex-start",
  minWidth: 0,
  overflow: "auto",
  padding: "40px 24px 56px",
  boxSizing: "border-box",
};

const CONTAINER_STYLE: CSSProperties = {
  width: "100%",
  maxWidth: 640,
  display: "flex",
  flexDirection: "column",
  gap: 18,
};

const CHOICE_GRID_STYLE: CSSProperties = {
  display: "grid",
  gridTemplateColumns: "repeat(auto-fit, minmax(240px, 1fr))",
  gap: 14,
};

const CHOICE_CARD_STYLE: CSSProperties = {
  ...CARD_STYLE,
  justifyContent: "space-between",
  gap: 16,
  padding: "18px 20px",
};

const ICON_TILE_STYLE: CSSProperties = {
  width: 36,
  height: 36,
  borderRadius: 10,
  backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  display: "flex",
  alignItems: "center",
  justifyContent: "center",
  flexShrink: 0,
};

const NOTICE_BOX_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
  border: "1px solid var(--goat2-border, #ECECEC)",
  borderRadius: 10,
  padding: "10px 14px",
  ...text(12, MUTED),
};

const ALERT_BOX_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
  border: "1px solid var(--goat2-danger-border, #F2C9C9)",
  borderRadius: 10,
  padding: "12px 14px",
  ...text(13, "var(--goat2-danger, #D83A3A)"),
};

const INLINE_CONTENT: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  gap: 6,
};

export function AccountSignInStep({
  session,
  onStartSignIn,
  onCancelSignIn,
  onContinueLocalOnly,
  onSetupHome,
  onJoinHome,
  onCompleteLocal,
  onOpenExternalUrl,
  hostConnected = true,
  authAvailable = true,
}: AccountSignInStepProps) {
  const webT = useWebT();
  const locale = useWebLocale();

  const [localPhase, setLocalPhase] = useState<LocalStepPhase>("choose");
  const [scopedErrorMessage, setScopedErrorMessage] = useState<{ readonly scope: string; readonly message: string } | null>(null);
  const [busy, setBusy] = useState<BusyKind>(null);
  const [scopedCopiedCode, setScopedCopiedCode] = useState<{ readonly scope: string; readonly code: string } | null>(null);
  const [scopedCopyError, setScopedCopyError] = useState<{ readonly scope: string; readonly message: string } | null>(null);
  const [cancelledFlowKey, setCancelledFlowKey] = useState<string | null>(null);

  const sessionScope =
    session?.status === "signing_in"
      ? `signing_in:${accountSignInFlowKey(session.flow)}`
      : session?.status === "signed_in"
        ? `signed_in:${session.profile.accountId}`
        : (session?.status ?? "none");

  const errorMessage = scopedErrorMessage?.scope === sessionScope ? scopedErrorMessage.message : null;
  const copiedCode = scopedCopiedCode?.scope === sessionScope ? scopedCopiedCode.code : null;
  const copyError = scopedCopyError?.scope === sessionScope ? scopedCopyError.message : null;

  const hostDisconnected = !hostConnected || session?.status === "disconnected";
  const authUnavailable = !authAvailable || session?.status === "unavailable";
  const canStartSignIn = !hostDisconnected && !authUnavailable && onStartSignIn !== undefined;

  const activeFlowKey = session?.status === "signing_in" ? accountSignInFlowKey(session.flow) : null;
  const isSigningIn = activeFlowKey !== null && cancelledFlowKey !== activeFlowKey;
  const sessionError = session?.status === "signed_out" && session.error ? session.error : null;

  const activeView: "signed_in" | "signing_in" | "local_ready" | "error" | "choose" =
    session?.status === "signed_in"
      ? "signed_in"
      : isSigningIn
        ? "signing_in"
        : localPhase === "local_ready"
          ? "local_ready"
          : (localPhase === "error" && errorMessage !== null) || sessionError !== null
            ? "error"
            : "choose";

  const handleStartSignIn = async () => {
    if (!canStartSignIn || !onStartSignIn || busy !== null) return;
    const scopeAtStart = sessionScope;
    setBusy("sign_in");
    setScopedErrorMessage(null);
    setScopedCopyError(null);
    setCancelledFlowKey(null);
    try {
      await onStartSignIn();
      writeLocalOnlyPreference(false);
      setLocalPhase("choose");
    } catch (error) {
      const detail =
        error instanceof Error && error.message.trim().length > 0
          ? error.message
          : webT("onboarding.account.signInErrorFallback");
      setScopedErrorMessage({ scope: scopeAtStart, message: detail });
      setLocalPhase("error");
    } finally {
      setBusy(null);
    }
  };

  const handleCancelSignIn = async () => {
    if (busy !== null) return;
    const scopeAtStart = sessionScope;
    setBusy("cancel");
    setScopedErrorMessage(null);
    setScopedCopyError(null);
    const currentFlowKey = session?.status === "signing_in" ? accountSignInFlowKey(session.flow) : null;
    try {
      await onCancelSignIn?.();
      setCancelledFlowKey(currentFlowKey);
      setLocalPhase("choose");
    } catch (error) {
      const detail =
        error instanceof Error && error.message.trim().length > 0
          ? error.message
          : webT("onboarding.account.signInErrorFallback");
      setScopedErrorMessage({ scope: scopeAtStart, message: detail });
    } finally {
      setBusy(null);
    }
  };

  const handleContinueLocalOnly = async () => {
    if (busy !== null) return;
    const scopeAtStart = sessionScope;
    setBusy("local");
    setScopedErrorMessage(null);
    try {
      await onContinueLocalOnly?.();
      writeLocalOnlyPreference(true);
      setLocalPhase("local_ready");
    } catch (error) {
      const detail =
        error instanceof Error && error.message.trim().length > 0
          ? error.message
          : webT("onboarding.account.signInErrorFallback");
      setScopedErrorMessage({ scope: scopeAtStart, message: detail });
      setLocalPhase("error");
    } finally {
      setBusy(null);
    }
  };

  const handleCopyCode = async (code: string) => {
    const scopeAtStart = sessionScope;
    setScopedCopyError(null);
    try {
      if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) {
        throw new Error("clipboard unavailable");
      }
      await navigator.clipboard.writeText(code);
      setScopedCopiedCode({ scope: scopeAtStart, code });
    } catch {
      setScopedCopiedCode(null);
      setScopedCopyError({ scope: scopeAtStart, message: webT("onboarding.account.copyError") });
    }
  };

  return (
    <div data-onboarding-account="" data-onboarding-phase={activeView} style={SHELL_STYLE}>
      <div style={CONTAINER_STYLE}>
        <div>
          <StatusPill label={webT("onboarding.account.stepBadge")} tone="muted" />
        </div>

        {activeView === "choose" && (
          <>
            <header style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("onboarding.account.title")}</h1>
              <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("onboarding.account.subtitle")}</p>
            </header>

            {hostDisconnected ? (
              <div role="status" data-j0-notice="disconnected" style={NOTICE_BOX_STYLE}>
                {webT("onboarding.account.disconnectedNote")}
              </div>
            ) : authUnavailable ? (
              <div role="status" data-j0-notice="unavailable" style={NOTICE_BOX_STYLE}>
                {webT("onboarding.account.unavailableNote")}
              </div>
            ) : null}

            <div style={CHOICE_GRID_STYLE}>
              <section
                aria-label={webT("onboarding.account.signInCardTitle")}
                data-j0-choice="sign-in"
                style={CHOICE_CARD_STYLE}
              >
                <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                  <div aria-hidden="true" style={ICON_TILE_STYLE}>
                    <ShieldCheckIcon size={18} style={{ color: INK }} />
                  </div>
                  <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                    <h2 style={{ ...text(15, INK, 600), margin: 0 }}>
                      {webT("onboarding.account.signInCardTitle")}
                    </h2>
                    <p style={{ ...text(12, MUTED), margin: 0 }}>
                      {webT("onboarding.account.signInCardDescription")}
                    </p>
                  </div>
                </div>

                <div>
                  <button
                    type="button"
                    data-j0-start-sign-in=""
                    disabled={!canStartSignIn || busy !== null}
                    onClick={() => void handleStartSignIn()}
                    style={{
                      ...PRIMARY_BUTTON,
                      width: "100%",
                      padding: "8px 14px",
                      ...disabledStyle(!canStartSignIn || busy !== null),
                    }}
                  >
                    {webT("onboarding.account.signInPrimaryAction")}
                  </button>
                </div>
              </section>

              <section
                aria-label={webT("onboarding.account.localCardTitle")}
                data-j0-choice="local"
                style={CHOICE_CARD_STYLE}
              >
                <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                  <div aria-hidden="true" style={ICON_TILE_STYLE}>
                    <LaptopIcon size={18} style={{ color: INK }} />
                  </div>
                  <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                    <h2 style={{ ...text(15, INK, 600), margin: 0 }}>
                      {webT("onboarding.account.localCardTitle")}
                    </h2>
                    <p style={{ ...text(12, MUTED), margin: 0 }}>
                      {webT("onboarding.account.localCardDescription")}
                    </p>
                  </div>
                </div>

                <div>
                  <button
                    type="button"
                    data-j0-choose-local=""
                    disabled={busy !== null}
                    onClick={() => void handleContinueLocalOnly()}
                    style={{
                      ...SECONDARY_BUTTON,
                      width: "100%",
                      padding: "8px 14px",
                      ...disabledStyle(busy !== null),
                    }}
                  >
                    {webT("onboarding.account.localSecondaryAction")}
                  </button>
                </div>
              </section>
            </div>
          </>
        )}

        {activeView === "signing_in" && session?.status === "signing_in" && (() => {
          const { flow } = session;
          const userCode = flow.userCode?.trim() ?? "";
          const safeUrl = sanitizeExternalUrl(flow.verificationUrl);
          const isCopied = userCode.length > 0 && copiedCode === userCode;
          return (
            <section
              aria-label={webT("onboarding.account.handoffTitle")}
              data-j0-handoff=""
              style={{ ...CARD_STYLE, padding: "20px 22px", gap: 14 }}
            >
              <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <h1 style={{ ...text(18, INK, 600), margin: 0 }}>{webT("onboarding.account.handoffTitle")}</h1>
                <p style={{ ...text(13, MUTED), margin: 0 }}>
                  {flow.message ??
                    webT(
                      flow.mode === "device_code"
                        ? "onboarding.account.handoffDeviceCodeDetail"
                        : "onboarding.account.handoffBrowserDetail",
                    )}
                </p>
              </header>

              {userCode.length > 0 ? (
                <div style={SUBTLE_BOX_STYLE}>
                  <div style={text(11, FAINT, 600)}>{webT("onboarding.account.codeLabel")}</div>
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      gap: 12,
                      flexWrap: "wrap",
                    }}
                  >
                    <code
                      data-j0-device-code=""
                      style={{
                        ...text(20, INK, 600),
                        ...MONO_TEXT,
                        fontVariantNumeric: "tabular-nums",
                        letterSpacing: "0.08em",
                      }}
                    >
                      {userCode}
                    </code>
                    <button
                      type="button"
                      data-j0-copy-code=""
                      onClick={() => void handleCopyCode(userCode)}
                      style={SECONDARY_BUTTON}
                    >
                      <span style={INLINE_CONTENT}>
                        {isCopied ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                        <span>
                          {isCopied
                            ? webT("onboarding.account.copiedAction")
                            : webT("onboarding.account.copyCodeAction")}
                        </span>
                      </span>
                    </button>
                  </div>
                  {flow.expiresAt ? (
                    <div style={text(12, MUTED)}>
                      {webT("onboarding.account.expiresIn", {
                        time: formatExpiryDisplay(flow.expiresAt, locale),
                      })}
                    </div>
                  ) : null}
                </div>
              ) : flow.expiresAt ? (
                <div style={text(12, MUTED)}>
                  {webT("onboarding.account.expiresIn", {
                    time: formatExpiryDisplay(flow.expiresAt, locale),
                  })}
                </div>
              ) : null}

              {copyError ? (
                <div role="alert" data-j0-copy-error="" style={ALERT_BOX_STYLE}>
                  {copyError}
                </div>
              ) : null}

              {errorMessage ? (
                <div role="alert" data-j0-handoff-error="" style={ALERT_BOX_STYLE}>
                  {errorMessage}
                </div>
              ) : null}

              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: 8,
                  flexWrap: "wrap",
                  paddingTop: 4,
                  borderTop: `1px solid ${LINE}`,
                }}
              >
                {safeUrl !== null ? (
                  <button
                    type="button"
                    data-j0-open-browser=""
                    onClick={() => openSafeExternalUrl(safeUrl, onOpenExternalUrl)}
                    style={{ ...PRIMARY_BUTTON, padding: "7px 14px" }}
                  >
                    <span style={INLINE_CONTENT}>
                      <ExternalLinkIcon size={13} />
                      <span>{webT("onboarding.account.openBrowserAction")}</span>
                    </span>
                  </button>
                ) : null}
                <button
                  type="button"
                  data-j0-cancel=""
                  disabled={busy !== null}
                  onClick={() => void handleCancelSignIn()}
                  style={{ ...SECONDARY_BUTTON, padding: "7px 14px", ...disabledStyle(busy !== null) }}
                >
                  {webT("onboarding.account.cancelAction")}
                </button>
              </div>
            </section>
          );
        })()}

        {activeView === "signed_in" && session?.status === "signed_in" && (() => {
          const { profile } = session;
          const initials = getAccountInitials(profile.displayName, profile.email);
          return (
            <section
              aria-label={webT("onboarding.account.signedInTitle", { name: profile.displayName })}
              data-j0-signed-in=""
              style={{ ...CARD_STYLE, padding: "20px 22px", gap: 14 }}
            >
              <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
                <div
                  aria-hidden="true"
                  style={{
                    width: 42,
                    height: 42,
                    borderRadius: "50%",
                    backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                    border: "1px solid var(--goat2-border, #ECECEC)",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    flexShrink: 0,
                    ...text(14, INK, 600),
                  }}
                >
                  {initials.length > 0 ? initials : <UserRoundIcon size={18} style={{ color: MUTED }} />}
                </div>
                <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                  <h1 style={{ ...text(18, INK, 600), margin: 0 }}>
                    {webT("onboarding.account.signedInTitle", { name: profile.displayName })}
                  </h1>
                  {profile.email ? <div style={text(12, MUTED)}>{profile.email}</div> : null}
                </div>
              </div>

              <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("onboarding.account.signedInDetail")}</p>

              {onSetupHome || onJoinHome ? (
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 8,
                    flexWrap: "wrap",
                    paddingTop: 10,
                    borderTop: `1px solid ${LINE}`,
                  }}
                >
                  {onSetupHome ? (
                    <button
                      type="button"
                      data-j0-action="setup-home"
                      onClick={onSetupHome}
                      style={{ ...PRIMARY_BUTTON, padding: "7px 14px" }}
                    >
                      {webT("onboarding.account.setupHomeAction")}
                    </button>
                  ) : null}
                  {onJoinHome ? (
                    <button
                      type="button"
                      data-j0-action="join-home"
                      onClick={onJoinHome}
                      style={{ ...SECONDARY_BUTTON, padding: "7px 14px" }}
                    >
                      {webT("onboarding.account.joinHomeAction")}
                    </button>
                  ) : null}
                </div>
              ) : null}
            </section>
          );
        })()}

        {activeView === "local_ready" && (
          <section
            aria-label={webT("onboarding.account.localReadyTitle")}
            data-j0-local-ready=""
            style={{ ...CARD_STYLE, padding: "20px 22px", gap: 14 }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
              <div aria-hidden="true" style={ICON_TILE_STYLE}>
                <LaptopIcon size={18} style={{ color: INK }} />
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                <h1 style={{ ...text(18, INK, 600), margin: 0 }}>
                  {webT("onboarding.account.localReadyTitle")}
                </h1>
                <p style={{ ...text(13, MUTED), margin: 0 }}>
                  {webT("onboarding.account.localReadyDetail")}
                </p>
              </div>
            </div>

            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                flexWrap: "wrap",
                paddingTop: 10,
                borderTop: `1px solid ${LINE}`,
              }}
            >
              {onCompleteLocal ? (
                <button
                  type="button"
                  data-j0-action="continue-setup"
                  onClick={onCompleteLocal}
                  style={{ ...PRIMARY_BUTTON, padding: "7px 14px" }}
                >
                  {webT("onboarding.account.continueToSetupAction")}
                </button>
              ) : null}
              <button
                type="button"
                data-j0-action="back"
                onClick={() => {
                  setScopedErrorMessage(null);
                  setLocalPhase("choose");
                }}
                style={{ ...SECONDARY_BUTTON, padding: "7px 14px" }}
              >
                {webT("onboarding.account.backAction")}
              </button>
            </div>
          </section>
        )}

        {activeView === "error" && (
          <section
            aria-label={webT("onboarding.account.title")}
            data-j0-error-view=""
            style={{ ...CARD_STYLE, padding: "20px 22px", gap: 14 }}
          >
            <h1 style={{ ...text(18, INK, 600), margin: 0 }}>{webT("onboarding.account.title")}</h1>
            <div role="alert" data-j0-error-alert="" style={ALERT_BOX_STYLE}>
              {errorMessage ?? sessionError ?? webT("onboarding.account.signInErrorFallback")}
            </div>

            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                flexWrap: "wrap",
                paddingTop: 8,
                borderTop: `1px solid ${LINE}`,
              }}
            >
              {canStartSignIn ? (
                <button
                  type="button"
                  data-j0-action="retry"
                  disabled={busy !== null}
                  onClick={() => void handleStartSignIn()}
                  style={{ ...PRIMARY_BUTTON, padding: "7px 14px", ...disabledStyle(busy !== null) }}
                >
                  <span style={INLINE_CONTENT}>
                    <RefreshCwIcon size={13} />
                    <span>{webT("onboarding.account.retryAction")}</span>
                  </span>
                </button>
              ) : null}
              <button
                type="button"
                data-j0-action="fallback-local"
                disabled={busy !== null}
                onClick={() => void handleContinueLocalOnly()}
                style={{ ...SECONDARY_BUTTON, padding: "7px 14px", ...disabledStyle(busy !== null) }}
              >
                {webT("onboarding.account.localSecondaryAction")}
              </button>
            </div>
          </section>
        )}
      </div>
    </div>
  );
}
