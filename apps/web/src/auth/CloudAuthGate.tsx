// Mandatory Cloud Sign-In Gate (Phase P Design Read #260 Section 1 + frozen #264 contract).
// Stacked linear utility flow (max-width 420px, flat var(--goat2-surface) + 1px hairline border,
// zero diffuse shadows, zero gradients, zero side accent bars). Only mounts on real runtimes when
// the host requires sign-in (or in explicit ?fake=auth-gate* verification scenes).
import { useRef, useState, type CSSProperties, type FormEvent, type KeyboardEvent } from "react";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { openSafeExternalUrl, sanitizeExternalUrl } from "../settings/AccountSignInSheet.tsx";
import { isValidEarlyAccessCode, normalizeEarlyAccessCode } from "../settings/EarlyAccessRedeemCard.tsx";
import { StatusPill } from "../settings/projects/styles.tsx";
import { CheckIcon, CopyIcon, ExternalLinkIcon, RefreshCwIcon } from "../v1/components/solar/index.tsx";
import {
  beginCloudSignIn,
  cancelCloudSignIn,
  refreshCloudAccountStatus,
  signOutCloudAccount,
  skipCloudAuthGateLocally,
  submitCloudInviteRedeem,
  useCloudAccountStore,
  type CloudAccountStoreSnapshot,
  type CloudAuthProvider,
  type CloudEarlyAccessInfo,
} from "./cloudAccountClient.ts";

function unlockedTierLabelKey(tier: CloudEarlyAccessInfo["tier"] | string | null | undefined): WebTranslationKey {
  switch (tier) {
    case "ultra":
      return "settings.account.earlyAccessTierUltra";
    case "pro":
      return "settings.account.earlyAccessTierPro";
    case "free":
      return "settings.account.earlyAccessTierFree";
    default:
      return "settings.account.earlyAccessActiveBadge";
  }
}

export interface CloudAuthGateProps {
  /** True when running under ?fake=auth-gate* verification scenes. */
  readonly forceVisible?: boolean;
  /** Optional external URL hook for deterministic tests. */
  readonly onOpenExternalUrl?: (url: string) => void;
  /** Optional callback when waitlist unlock completes and user clicks Continue. */
  readonly onUnlocked?: () => void;
  /** Optional snapshot override for isolated unit tests. */
  readonly snapshotOverride?: CloudAccountStoreSnapshot;
}

const FONT = '"SF Pro", system-ui, sans-serif';
const MONO = 'ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace';
const INK = "var(--goat2-ink, #0D0D0D)";
const PRIMARY_INK = "var(--goat2-primary-ink, #FFFFFF)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const BORDER = "var(--goat2-border, #ECECEC)";
const CANVAS = "var(--goat2-canvas, #FFFFFF)";
const SURFACE = "var(--goat2-surface, #FFFFFF)";
const SURFACE_SUBTLE = "var(--goat2-surface-subtle, #FAFAFA)";
const DANGER = "var(--goat2-danger, #D83A3A)";
const DANGER_BORDER = "var(--goat2-danger-border, #F2C9C9)";
const READY_BORDER = "color-mix(in srgb, var(--goat2-status-ready, #1F9D55) 35%, var(--goat2-border, #ECECEC))";

const SHELL_STYLE: CSSProperties = {
  position: "fixed",
  inset: 0,
  zIndex: 60,
  minHeight: "100dvh",
  overflowY: "auto",
  backgroundColor: CANVAS,
  display: "flex",
  alignItems: "center",
  justifyContent: "center",
  padding: 24,
  boxSizing: "border-box",
};

const COLUMN_STYLE: CSSProperties = {
  width: "100%",
  maxWidth: 420,
  boxSizing: "border-box",
};

const CARD_STYLE: CSSProperties = {
  backgroundColor: SURFACE,
  border: `1px solid ${BORDER}`,
  borderRadius: 12,
  padding: 24,
  display: "flex",
  flexDirection: "column",
  gap: 16,
  boxSizing: "border-box",
};

const PRIMARY_BTN: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 8,
  width: "100%",
  minHeight: 40,
  padding: "8px 14px",
  borderRadius: 8,
  border: `1px solid ${INK}`,
  backgroundColor: INK,
  color: PRIMARY_INK,
  fontFamily: FONT,
  fontSize: 13,
  fontWeight: 600,
  lineHeight: "18px",
  cursor: "pointer",
  boxSizing: "border-box",
};

const SECONDARY_BTN: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  gap: 8,
  width: "100%",
  minHeight: 40,
  padding: "8px 14px",
  borderRadius: 8,
  border: `1px solid var(--goat2-input-border, #DFDFDF)`,
  backgroundColor: SURFACE,
  color: INK,
  fontFamily: FONT,
  fontSize: 13,
  fontWeight: 500,
  lineHeight: "18px",
  cursor: "pointer",
  boxSizing: "border-box",
};

const COMPACT_BTN: CSSProperties = {
  ...SECONDARY_BTN,
  width: "auto",
  minHeight: 34,
  padding: "6px 12px",
  fontSize: 12,
};

const TEXT_BTN: CSSProperties = {
  background: "none",
  border: "none",
  padding: "4px 6px",
  minHeight: 32,
  color: MUTED,
  fontFamily: FONT,
  fontSize: 12,
  fontWeight: 500,
  cursor: "pointer",
  textDecoration: "underline",
};

const SUBTLE_BOX: CSSProperties = {
  backgroundColor: SURFACE_SUBTLE,
  border: `1px solid ${BORDER}`,
  borderRadius: 8,
  padding: 14,
  display: "flex",
  flexDirection: "column",
  gap: 10,
};

const ALERT_BOX: CSSProperties = {
  backgroundColor: SURFACE_SUBTLE,
  border: `1px solid ${DANGER_BORDER}`,
  borderRadius: 8,
  padding: "10px 12px",
  color: DANGER,
  fontFamily: FONT,
  fontSize: 12,
  lineHeight: "18px",
};

const SUCCESS_BOX: CSSProperties = {
  backgroundColor: SURFACE_SUBTLE,
  border: `1px solid ${READY_BORDER}`,
  borderRadius: 8,
  padding: "10px 12px",
  color: INK,
  fontFamily: FONT,
  fontSize: 12,
  lineHeight: "18px",
};

const CODE_INPUT_STYLE: CSSProperties = {
  width: "100%",
  minHeight: 40,
  padding: "8px 12px",
  borderRadius: 8,
  border: `1px solid var(--goat2-input-border, #DFDFDF)`,
  backgroundColor: SURFACE,
  color: INK,
  fontFamily: MONO,
  fontSize: 14,
  fontVariantNumeric: "tabular-nums",
  letterSpacing: "0.06em",
  textTransform: "uppercase",
  boxSizing: "border-box",
};

function GoatMark() {
  return (
    <div
      aria-hidden="true"
      style={{
        width: 28,
        height: 28,
        borderRadius: 8,
        border: `1px solid ${BORDER}`,
        backgroundColor: SURFACE_SUBTLE,
        display: "inline-flex",
        alignItems: "center",
        justifyContent: "center",
        color: INK,
        flexShrink: 0,
      }}
    >
      <svg width="16" height="16" viewBox="0 0 24 24" fill="none">
        <path
          d="M5 12.5A7 7 0 1 1 19 12.5V17a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2v-4.5Z"
          stroke="currentColor"
          strokeWidth="1.5"
          strokeLinejoin="round"
        />
        <circle cx="9.5" cy="12" r="1" fill="currentColor" />
        <circle cx="14.5" cy="12" r="1" fill="currentColor" />
      </svg>
    </div>
  );
}

function GoogleMark() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path
        d="M21.35 11.1H12v2.9h5.35c-.23 1.45-1.56 4.25-5.35 4.25-3.22 0-5.85-2.66-5.85-5.95S8.78 6.35 12 6.35c1.83 0 3.06.78 3.76 1.45l2.56-2.47C16.68 3.8 14.55 2.85 12 2.85 6.95 2.85 2.85 6.95 2.85 12s4.1 9.15 9.15 9.15c5.28 0 8.78-3.72 8.78-8.95 0-.6-.06-1.05-.13-1.1Z"
        fill="currentColor"
      />
    </svg>
  );
}

function GitHubMark() {
  return (
    <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path
        d="M12 2.5A9.5 9.5 0 0 0 9 21.02c.48.09.65-.21.65-.46v-1.6c-2.65.58-3.2-1.27-3.2-1.27-.43-1.1-1.06-1.4-1.06-1.4-.86-.59.07-.58.07-.58.95.07 1.45.98 1.45.98.85 1.45 2.22 1.03 2.76.79.09-.62.33-1.03.6-1.27-2.12-.24-4.34-1.06-4.34-4.72 0-1.04.37-1.9.98-2.57-.1-.24-.43-1.22.09-2.54 0 0 .8-.26 2.62.98a9.1 9.1 0 0 1 4.78 0c1.82-1.24 2.62-.98 2.62-.98.52 1.32.19 2.3.09 2.54.61.67.98 1.53.98 2.57 0 3.67-2.23 4.48-4.35 4.71.34.3.65.88.65 1.77v2.63c0 .25.17.56.66.46A9.5 9.5 0 0 0 12 2.5Z"
        fill="currentColor"
      />
    </svg>
  );
}

function formatCountdown(expiresAtMs: number, nowMs: number): string {
  const remainingSec = Math.max(0, Math.ceil((expiresAtMs - nowMs) / 1000));
  const mins = Math.floor(remainingSec / 60);
  const secs = remainingSec % 60;
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

export function shouldShowCloudAuthGate(
  snap: CloudAccountStoreSnapshot,
  forceVisible: boolean,
): boolean {
  if (forceVisible) return true;
  if (snap.skippedLocal === true) return false;
  if (snap.data === null) return false;
  if (!snap.data.authGateRequired) return false;
  if (!snap.data.authenticated) return true;
  return snap.data.earlyAccess?.tier === "waitlist" && snap.data.earlyAccess.relayAllowed === false;
}

const FOCUSABLE_SELECTOR =
  'button:not([disabled]), a[href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

export function CloudAuthGate({
  forceVisible = false,
  onOpenExternalUrl,
  onUnlocked,
  snapshotOverride,
}: CloudAuthGateProps) {
  const tr = useWebT();
  const liveSnap = useCloudAccountStore();
  const snap = snapshotOverride ?? liveSnap;
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const initialFocusAppliedRef = useRef(false);

  const [copiedCode, setCopiedCode] = useState<string | null>(null);
  const [inviteCode, setInviteCode] = useState("");
  const [inviteError, setInviteError] = useState<string | null>(null);
  const [inviteSuccess, setInviteSuccess] = useState(false);
  const [redeemedTier, setRedeemedTier] = useState<string | null>(null);
  const [showHostDetails, setShowHostDetails] = useState(false);
  const [dismissedAfterUnlock, setDismissedAfterUnlock] = useState(false);

  if (dismissedAfterUnlock || !shouldShowCloudAuthGate(snap, forceVisible)) {
    return null;
  }

  const data = snap.data;
  const googleEnabled = (data?.providers.google ?? "enabled") === "enabled";
  const githubEnabled = data?.providers.github === "enabled";
  const loginHostLabel = (() => {
    try {
      return new URL(data?.loginUrl ?? "https://auth.trygoat.ai").host;
    } catch {
      return "auth.trygoat.ai";
    }
  })();

  const handleStart = (provider: CloudAuthProvider) => {
    if (provider === "github" && !githubEnabled) return;
    if (provider === "google" && !googleEnabled) return;
    void beginCloudSignIn(provider)
      .then((flow) => {
        if (flow?.verificationUrl) {
          openSafeExternalUrl(flow.verificationUrl, onOpenExternalUrl);
        }
      })
      .catch(() => {});
  };

  const handleSkipLocal = () => {
    skipCloudAuthGateLocally();
    onUnlocked?.();
  };

  const handleCopy = async (code: string) => {
    try {
      if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(code);
        setCopiedCode(code);
      }
    } catch {
      setCopiedCode(null);
    }
  };

  const handleRedeem = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const normalized = normalizeEarlyAccessCode(inviteCode);
    if (!isValidEarlyAccessCode(normalized)) {
      setInviteError(tr("settings.account.earlyAccessInvalidFormat"));
      return;
    }
    setInviteError(null);
    try {
      const outcome = await submitCloudInviteRedeem(normalized);
      setInviteCode("");
      setRedeemedTier(outcome.tier ?? null);
      setInviteSuccess(true);
    } catch (err) {
      setInviteError(err instanceof Error ? err.message : tr("settings.account.earlyAccessRedeemErrorFallback"));
    }
  };

  const isWaitlistState =
    data?.authenticated === true &&
    data.account !== null &&
    (inviteSuccess || (data.earlyAccess?.tier === "waitlist" && data.earlyAccess.relayAllowed === false));

  const bindDialogRef = (node: HTMLDivElement | null) => {
    dialogRef.current = node;
    if (!node) {
      initialFocusAppliedRef.current = false;
      return;
    }
    if (initialFocusAppliedRef.current) return;
    initialFocusAppliedRef.current = true;
    if (typeof document === "undefined" || node.contains(document.activeElement)) return;
    const first = node.querySelector<HTMLElement>(FOCUSABLE_SELECTOR);
    if (first) first.focus();
    else node.focus();
  };

  const handleDialogKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "Tab") return;
    const root = dialogRef.current;
    if (!root) return;
    const focusables = Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
      (el) => el.tabIndex !== -1 && el.getAttribute("aria-hidden") !== "true",
    );
    if (focusables.length === 0) {
      event.preventDefault();
      root.focus();
      return;
    }
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    if (!first || !last) return;
    const active = typeof document !== "undefined" ? (document.activeElement as HTMLElement | null) : null;
    if (event.shiftKey) {
      if (!active || active === first || !root.contains(active)) {
        event.preventDefault();
        last.focus();
      }
    } else if (!active || active === last || !root.contains(active)) {
      event.preventDefault();
      first.focus();
    }
  };

  return (
    <div
      ref={bindDialogRef}
      role="dialog"
      aria-modal="true"
      aria-labelledby="cloud-auth-gate-title"
      tabIndex={-1}
      data-cloud-auth-gate=""
      onKeyDown={handleDialogKeyDown}
      style={SHELL_STYLE}
    >
      <div style={COLUMN_STYLE}>
        <section style={CARD_STYLE}>
          <header style={{ display: "flex", flexDirection: "column", gap: 10 }}>
            <GoatMark />
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <h1
                id="cloud-auth-gate-title"
                style={{
                  margin: 0,
                  fontFamily: FONT,
                  fontSize: 18,
                  fontWeight: 600,
                  lineHeight: "24px",
                  letterSpacing: "-0.01em",
                  color: INK,
                }}
              >
                {isWaitlistState ? tr("authGate.waitlistTitle") : tr("authGate.title")}
              </h1>
              <p
                style={{
                  margin: 0,
                  maxWidth: "42ch",
                  fontFamily: FONT,
                  fontSize: 13,
                  lineHeight: "18px",
                  color: MUTED,
                }}
              >
                {isWaitlistState ? tr("authGate.waitlistSubtitle") : tr("authGate.subtitle")}
              </p>
            </div>
          </header>

          {/* State: Loading skeleton */}
          {snap.phase === "loading" && data === null ? (
            <div data-auth-gate-loading="" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <div style={{ height: 40, borderRadius: 8, backgroundColor: SURFACE_SUBTLE, border: `1px solid ${BORDER}` }} />
              <div style={{ height: 40, borderRadius: 8, backgroundColor: SURFACE_SUBTLE, border: `1px solid ${BORDER}` }} />
            </div>
          ) : null}

          {/* State: Host/Network Error */}
          {snap.phase === "error" && data === null ? (
            <div data-auth-gate-error="" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div role="alert" style={ALERT_BOX}>
                {tr("authGate.offlineError")}
              </div>
              <button
                type="button"
                data-auth-gate-retry=""
                disabled={snap.busyAction === "retry"}
                onClick={() => void refreshCloudAccountStatus()}
                style={PRIMARY_BTN}
              >
                <RefreshCwIcon size={14} />
                <span>{tr("authGate.retryConnection")}</span>
              </button>
              <div>
                <button
                  type="button"
                  aria-expanded={showHostDetails}
                  onClick={() => setShowHostDetails((v) => !v)}
                  style={TEXT_BTN}
                >
                  {tr("authGate.checkLocalHost")}
                </button>
                {showHostDetails && snap.error ? (
                  <div style={{ ...SUBTLE_BOX, marginTop: 8, fontFamily: MONO, fontSize: 12, color: MUTED }}>
                    {snap.error}
                  </div>
                ) : null}
              </div>
            </div>
          ) : null}

          {/* State: Inline Device-Code Polling */}
          {snap.pendingLogin !== null ? (
            <div data-auth-gate-device="" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div style={SUBTLE_BOX}>
                <div style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: MUTED }}>
                  {tr("authGate.deviceCodePrompt")}
                </div>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
                  <code
                    data-auth-gate-user-code=""
                    style={{
                      fontFamily: MONO,
                      fontSize: 20,
                      fontWeight: 600,
                      letterSpacing: "0.08em",
                      fontVariantNumeric: "tabular-nums",
                      userSelect: "all",
                      color: INK,
                    }}
                  >
                    {snap.pendingLogin.userCode}
                  </code>
                  <button
                    type="button"
                    data-auth-gate-copy=""
                    onClick={() => void handleCopy(snap.pendingLogin?.userCode ?? "")}
                    style={COMPACT_BTN}
                  >
                    {copiedCode === snap.pendingLogin.userCode ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                    <span>
                      {copiedCode === snap.pendingLogin.userCode
                        ? tr("settings.account.copiedAction")
                        : tr("settings.account.copyCodeAction")}
                    </span>
                  </button>
                </div>
                <div
                  role="timer"
                  aria-live="off"
                  data-auth-gate-timer=""
                  style={{
                    fontFamily: MONO,
                    fontSize: 12,
                    fontVariantNumeric: "tabular-nums",
                    color: snap.loginExpired ? DANGER : MUTED,
                  }}
                >
                  {snap.loginExpired
                    ? tr("authGate.codeExpired")
                    : tr("authGate.expiresIn", {
                        time: formatCountdown(snap.pendingLogin.expiresAtMs, snap.nowMs),
                      })}
                </div>
              </div>

              <div role="status" style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>
                {copiedCode === snap.pendingLogin.userCode
                  ? tr("settings.account.copiedAction")
                  : snap.loginExpired
                    ? tr("authGate.codeExpiredHint")
                    : tr("authGate.pollingStatus")}
              </div>

              {snap.loginError ? (
                <div role="alert" style={ALERT_BOX}>
                  {snap.loginError}
                </div>
              ) : null}

              {snap.loginExpired ? (
                <button
                  type="button"
                  data-auth-gate-regenerate=""
                  onClick={() => handleStart(snap.pendingLogin?.provider ?? "google")}
                  style={PRIMARY_BTN}
                >
                  {tr("authGate.generateNewCode")}
                </button>
              ) : sanitizeExternalUrl(snap.pendingLogin.verificationUri) !== null ? (
                <button
                  type="button"
                  data-auth-gate-open-browser=""
                  onClick={() => {
                    const uri = snap.pendingLogin?.verificationUri;
                    if (uri) openSafeExternalUrl(uri, onOpenExternalUrl);
                  }}
                  style={PRIMARY_BTN}
                >
                  <ExternalLinkIcon size={14} />
                  <span>{tr("authGate.openBrowserHost", { host: loginHostLabel })}</span>
                </button>
              ) : null}

              <button
                type="button"
                data-auth-gate-cancel=""
                onClick={cancelCloudSignIn}
                style={SECONDARY_BTN}
              >
                {tr("settings.account.cancelSignInAction")}
              </button>
            </div>
          ) : null}

          {/* State: Waitlist / Invite Code Step */}
          {snap.pendingLogin === null && isWaitlistState && data?.account ? (
            <div data-auth-gate-waitlist="" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
              <div
                style={{
                  ...SUBTLE_BOX,
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  flexWrap: "wrap",
                  padding: "10px 12px",
                }}
              >
                <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                  <span style={{ fontFamily: FONT, fontSize: 13, fontWeight: 500, color: INK, overflowWrap: "anywhere" }}>
                    {data.account.email}
                  </span>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <StatusPill
                    label={
                      inviteSuccess
                        ? tr(unlockedTierLabelKey(redeemedTier ?? data.earlyAccess?.tier))
                        : tr("settings.account.earlyAccessWaitlistBadge")
                    }
                    tone={inviteSuccess ? "ready" : "warn"}
                    dot
                  />
                  <button
                    type="button"
                    data-auth-gate-signout=""
                    onClick={() => void signOutCloudAccount()}
                    style={TEXT_BTN}
                  >
                    {tr("settings.account.signOutAction")}
                  </button>
                </div>
              </div>

              {inviteSuccess ? (
                <>
                  <div role="status" style={SUCCESS_BOX}>
                    {tr("authGate.inviteUnlocked")}
                  </div>
                  <button
                    type="button"
                    data-auth-gate-continue=""
                    onClick={() => {
                      setDismissedAfterUnlock(true);
                      onUnlocked?.();
                    }}
                    style={PRIMARY_BTN}
                  >
                    {tr("authGate.continueToApp")}
                  </button>
                </>
              ) : (
                <form onSubmit={(e) => void handleRedeem(e)} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                  <label
                    htmlFor="cloud-auth-invite-input"
                    style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: INK }}
                  >
                    {tr("authGate.inviteInputLabel")}
                  </label>
                  <input
                    id="cloud-auth-invite-input"
                    data-auth-gate-invite-input=""
                    type="text"
                    autoComplete="off"
                    spellCheck={false}
                    placeholder={tr("settings.account.earlyAccessCodePlaceholder")}
                    value={inviteCode}
                    onChange={(e) => {
                      setInviteCode(e.target.value.toUpperCase());
                      if (inviteError) setInviteError(null);
                    }}
                    style={CODE_INPUT_STYLE}
                  />
                  {inviteError ? (
                    <div role="alert" data-auth-gate-invite-error="" style={ALERT_BOX}>
                      {inviteError}
                    </div>
                  ) : null}
                  <button
                    type="submit"
                    data-auth-gate-redeem=""
                    disabled={snap.busyAction === "redeem"}
                    style={PRIMARY_BTN}
                  >
                    {tr("authGate.redeemCta")}
                  </button>
                </form>
              )}
            </div>
          ) : null}

          {/* State: Unauthenticated (Google primary + GitHub status-aware secondary) */}
          {snap.pendingLogin === null && !isWaitlistState && data !== null && !data.authenticated ? (
            <div data-auth-gate-providers="" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <button
                type="button"
                data-auth-gate-google=""
                disabled={!googleEnabled || snap.busyAction !== null}
                aria-disabled={!googleEnabled || undefined}
                onClick={() => handleStart("google")}
                style={{ ...PRIMARY_BTN, opacity: !googleEnabled || snap.busyAction !== null ? 0.55 : 1 }}
              >
                <GoogleMark />
                <span>{tr("authGate.continueGoogle")}</span>
              </button>

              <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <button
                  type="button"
                  data-auth-gate-github=""
                  disabled={!githubEnabled || snap.busyAction !== null}
                  aria-disabled={!githubEnabled || undefined}
                  onClick={() => handleStart("github")}
                  style={{
                    ...SECONDARY_BTN,
                    opacity: !githubEnabled || snap.busyAction !== null ? 0.5 : 1,
                    cursor: !githubEnabled ? "not-allowed" : "pointer",
                  }}
                >
                  <GitHubMark />
                  <span>{tr("authGate.continueGithub")}</span>
                </button>
                {!githubEnabled ? (
                  <div
                    data-auth-gate-github-caption=""
                    style={{ fontFamily: FONT, fontSize: 12, lineHeight: "16px", color: MUTED }}
                  >
                    {tr("authGate.githubUnavailable")}
                  </div>
                ) : null}
              </div>

              {snap.loginError ? (
                <div role="alert" data-auth-gate-login-error="" style={ALERT_BOX}>
                  {snap.loginError}
                </div>
              ) : null}
            </div>
          ) : null}

          {/* Quiet local-only escape hatch (unauthenticated, device-code, and offline/error states) */}
          {!isWaitlistState && !(snap.phase === "loading" && data === null) ? (
            <footer
              data-auth-gate-local-footer=""
              style={{
                borderTop: `1px solid ${BORDER}`,
                paddingTop: 12,
                display: "flex",
                flexDirection: "column",
                alignItems: "center",
                gap: 6,
              }}
            >
              <button
                type="button"
                data-auth-gate-skip-local=""
                onClick={handleSkipLocal}
                style={{
                  ...TEXT_BTN,
                  minHeight: 36,
                  padding: "6px 10px",
                  color: INK,
                  textUnderlineOffset: "3px",
                }}
              >
                {tr("authGate.continueWithoutSignIn")}
              </button>
              <p
                data-auth-gate-skip-caption=""
                style={{
                  margin: 0,
                  maxWidth: "40ch",
                  fontFamily: FONT,
                  fontSize: 12,
                  lineHeight: "17px",
                  color: MUTED,
                  textAlign: "center",
                }}
              >
                {tr("authGate.continueWithoutSignInCaption")}
              </p>
              {snap.pendingLogin === null && data !== null && !data.authenticated ? (
                <div
                  style={{
                    fontFamily: MONO,
                    fontSize: 12,
                    color: MUTED,
                    textAlign: "center",
                    marginTop: 2,
                  }}
                >
                  {loginHostLabel}
                </div>
              ) : null}
            </footer>
          ) : null}
        </section>
      </div>
    </div>
  );
}
