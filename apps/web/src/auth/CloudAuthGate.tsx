// Cloud Sign-In Gate — Recessed Precision / Layered Neutral (7d0d8098a72 + goat2_design_prd_20261206.md).
// Single-layer tactile card (KEYCAP-DEPTH-01), borderless canonical GOAT 2 emblem (ICON-SYSTEM-01),
// flat borderless quiet escape hatch (NO 4), and WCAG 2.2 AA contrast in OLED Dark + Pure Carbon Light.
import "../i18n/groups/providers.ts";
import { useRef, useState, type FormEvent, type KeyboardEvent, type MouseEvent } from "react";
import "./recessedOnboarding.css";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";
import { openSafeExternalUrl, sanitizeExternalUrl } from "../settings/safeExternalUrl.ts";
import { formatEarlyAccessInputChange, isValidEarlyAccessCode, normalizeEarlyAccessCode } from "../settings/earlyAccessCode.ts";
import { shouldShowCloudAuthGate } from "./shouldShowCloudAuthGate.ts";

export { shouldShowCloudAuthGate };
import { OnboardingDiagnosticsBanner } from "../settings/onboarding/OnboardingDiagnosticsBanner.tsx";
import { StatusPill } from "../settings/projects/styles.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { ConnectProgressRail, MeshJoinReadyCard } from "./ConnectProgressRail.tsx";
import { FleetResetDialog } from "./FleetResetDialog.tsx";
import { FleetResetDisplacedBanner } from "./FleetResetDisplacedBanner.tsx";
import { dispatchToMachine } from "../fleet/dispatchToMachine.ts";
import { useOptionalFleetFeed } from "../fleet/fleetFeedStore.ts";
import { onlineFleetMachineForPenNode } from "../fleet/joinedMachine.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import {
  ALERT_BOX,
  BORDER,
  CARD_STYLE,
  CODE_INPUT_STYLE,
  CODE_WELL,
  COLUMN_STYLE,
  COMPACT_BTN,
  DANGER,
  FONT,
  INK,
  MONO,
  MUTED,
  PRIMARY_BTN,
  QUIET_BTN,
  SECONDARY_BTN,
  SHELL_STYLE,
  SUBTLE_BOX,
  SUCCESS_BOX,
} from "./authGateStyles.ts";
import {
  cancelHostedQrLogin,
  isHostedQrLoginEnabled,
  startHostedQrLogin,
  useHostedQrLoginStore,
} from "../hosted/hostedQrAuth.ts";
import { hasDesktopOpener, openInDesktopBrowser, startSignInFromTap } from "./signInTab.ts";
import { CheckIcon, CopyIcon, ExternalLinkIcon, RefreshCwIcon, SmartphoneIcon } from "../solarEntry.ts";
import {
  acknowledgeCloudMeshJoinCompleted,
  cancelCloudMeshJoin,
  cancelCloudSignIn,
  isActiveMeshJoinState,
  isBlockingMeshJoinState,
  refreshCloudAccountStatus,
  refreshCloudMeshJoinQr,
  signOutCloudAccount,
  skipCloudAuthGateLocally,
  submitCloudInviteRedeem,
  submitCloudLoginHandoff,
  useCloudAccountStore,
  type CloudAccountStoreSnapshot,
  type CloudAuthProvider,
  type CloudEarlyAccessInfo,
} from "./cloudAccountClient.ts";

// The mesh join panel shows only while an account join runs, so it is its own chunk, off every first frame
// (apps/web/scripts/check-entry-bundle.mjs). Starting a sign-in fetches it ahead of the join; a gate that opens on a join
// already running fetches it on mount. A chunk that did not load says so in the panel's place, with a retry.
const AccountMeshJoinPanel = deferredSurface(() => import("./AccountMeshJoinPanel.tsx").then((m) => m.AccountMeshJoinPanel), {
  failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} />,
});
const HostedQrLoginPanel = deferredSurface(() => import("../hosted/HostedQrLoginPanel.tsx").then((m) => m.HostedQrLoginPanel), {
  failed: ({ retry }) => <DeferredLoadFailedNotice retry={retry} />,
});
/** Fetch the mesh join panel ahead of use. Never rejects: a failed fetch shows where the panel goes. */
export const prefetchAccountMeshJoinPanel = (): Promise<void> => AccountMeshJoinPanel.preload().catch(() => undefined);

function unlockedTierLabelKey(tier: CloudEarlyAccessInfo["tier"] | string | null | undefined): WebTranslationKey {
  switch (tier) {
    case "ultra":
      return "common.accountEarlyAccessTierUltra";
    case "pro":
      return "common.accountEarlyAccessTierPro";
    case "free":
      return "common.accountEarlyAccessTierFree";
    default:
      return "common.accountEarlyAccessActiveBadge";
  }
}

export interface CloudAuthGateProps {
  /** True when running under ?fake=auth-gate* verification scenes. */
  readonly forceVisible?: boolean;
  /** True on hosted web origins where there is no local host (hides "Continue without signing in"). */
  readonly hideLocalSkip?: boolean;
  /** Optional hosted-web sign-in handler (redirects straight to `/v1/oauth/{provider}/web-start`). */
  readonly onHostedSignIn?: (provider: CloudAuthProvider) => void;
  /** Optional external URL hook for deterministic tests. */
  readonly onOpenExternalUrl?: (url: string) => void;
  /** Optional callback when waitlist unlock completes and user clicks Continue. */
  readonly onUnlocked?: () => void;
  /** Optional snapshot override for isolated unit tests or hosted auth state. */
  readonly snapshotOverride?: CloudAccountStoreSnapshot;
}

/** Canonical borderless GOAT 2 emblem (direction B2, @goat2/shared/goatMark geometry, ICON-SYSTEM-01). */
export function GoatEmblem({ size = 28 }: { readonly size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="2 2 20 20"
      fill="none"
      aria-hidden="true"
      data-goat-emblem=""
      style={{ color: INK, flexShrink: 0, display: "block" }}
    >
      <path
        d="M2.809 13.261 A4.65 4.65 0 0 1 11.1 9.054 L9.397 11.233 A3.45 3.45 0 0 0 2.809 13.261 Z M 21.191 13.261 A 4.65 4.65 0 0 0 12.9 9.054 L 14.603 11.233 A 3.45 3.45 0 0 1 21.191 13.261 Z"
        fill="currentColor"
        stroke="currentColor"
        strokeWidth="0.6"
        strokeLinejoin="round"
      />
      <path
        d="M7.814 16.508 L12 11.15 L16.186 16.508"
        stroke="currentColor"
        strokeWidth="2.3"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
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

const FOCUSABLE_SELECTOR =
  'button:not([disabled]), a[href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/** The gate, and beside it the fleet reset, which goes on while the gate's own state changes or the gate closes. */
export function CloudAuthGate(props: CloudAuthGateProps) {
  return (
    <>
      <AuthGateSurface {...props} />
      {props.hideLocalSkip ? null : <FleetResetDialog rank={2} />}
    </>
  );
}

function AuthGateSurface({
  forceVisible = false,
  hideLocalSkip = false,
  onHostedSignIn,
  onOpenExternalUrl,
  onUnlocked,
  snapshotOverride,
}: CloudAuthGateProps) {
  const tr = useWebT();
  const hostClient = useOptionalHostClient();
  const fleetFeed = useOptionalFleetFeed();
  const liveSnap = useCloudAccountStore(snapshotOverride === undefined);
  const snap = snapshotOverride ?? liveSnap;
  const hostedQrPhase = useHostedQrLoginStore((snapshot) => snapshot.phase);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const initialFocusAppliedRef = useRef(false);

  const [copiedCode, setCopiedCode] = useState<string | null>(null);
  const [inviteCode, setInviteCode] = useState("");
  const [inviteError, setInviteError] = useState<string | null>(null);
  const [inviteSuccess, setInviteSuccess] = useState(false);
  const [redeemedTier, setRedeemedTier] = useState<string | null>(null);
  const [showHostDetails, setShowHostDetails] = useState(false);
  const [dismissedAfterUnlock, setDismissedAfterUnlock] = useState(false);
  const [handoffOpen, setHandoffOpen] = useState(false);
  const [handoffCode, setHandoffCode] = useState("");
  const [handoffSubmitting, setHandoffSubmitting] = useState(false);
  // Issue 5660: the Enter that ends an IME composition in a code field never submits these forms.
  const imeHandoffForm = useImeSafeFormProps();
  const imeInviteForm = useImeSafeFormProps();
  const [handoffError, setHandoffError] = useState<string | null>(null);
  // The browser refused the sign-in tab: the waiting state says so and its link opens the page.
  const [tabBlocked, setTabBlocked] = useState(false);
  // A sign-in that could not start for a reason the account store does not hold (no host to ask).
  const [startError, setStartError] = useState<string | null>(null);

  const realGateBlocking = shouldShowCloudAuthGate(snap, false);
  const [prevRealGateBlocking, setPrevRealGateBlocking] = useState(realGateBlocking);
  if (prevRealGateBlocking !== realGateBlocking) {
    setPrevRealGateBlocking(realGateBlocking);
    if (realGateBlocking && dismissedAfterUnlock) setDismissedAfterUnlock(false);
  }
  // Keep overlay mounted while inviteSuccess is shown so the user sees confirmation and Continue fires onUnlocked.
  if (dismissedAfterUnlock || (!inviteSuccess && !shouldShowCloudAuthGate(snap, forceVisible))) {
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
    void prefetchAccountMeshJoinPanel();
    if (onHostedSignIn) {
      onHostedSignIn(provider);
      return;
    }
    setTabBlocked(false);
    setStartError(null);
    void startSignInFromTap(provider, onOpenExternalUrl).then((result) => {
      if (result === "blocked") setTabBlocked(true);
      // Every other failure is already the store's loginError, shown below the buttons.
      if (result === "unavailable") setStartError(tr("authGate.signInUnavailable"));
    });
  };
  const loginError = startError ?? snap.loginError;

  const handleSkipLocal = () => {
    skipCloudAuthGateLocally();
    onUnlocked?.();
  };

  const handleSubmitHandoff = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const trimmed = handoffCode.trim();
    if (trimmed.length === 0) {
      setHandoffError(tr("authGate.handoffEmptyError"));
      return;
    }
    setHandoffSubmitting(true);
    setHandoffError(null);
    await (async () => {
      try {
        await submitCloudLoginHandoff(trimmed);
        setHandoffCode("");
        setHandoffOpen(false);
      } catch (err) {
        setHandoffError(err instanceof Error ? err.message : tr("authGate.handoffErrorFallback"));
      }
    })().finally(() => setHandoffSubmitting(false));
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
      setInviteError(tr("common.accountEarlyAccessInvalidFormat"));
      return;
    }
    setInviteError(null);
    try {
      const outcome = await submitCloudInviteRedeem(normalized);
      setInviteCode("");
      setRedeemedTier(outcome.tier ?? null);
      setInviteSuccess(true);
    } catch (err) {
      setInviteError(err instanceof Error ? err.message : tr("common.accountEarlyAccessRedeemErrorFallback"));
    }
  };

  const isWaitlistState =
    data?.authenticated === true &&
    data.account !== null &&
    (inviteSuccess || (data.earlyAccess?.tier === "waitlist" && data.earlyAccess.relayAllowed === false));
  const activeMeshJoin =
    snap.pendingLogin === null && !isWaitlistState && data?.meshJoin && isBlockingMeshJoinState(data.meshJoin.state)
      ? data.meshJoin
      : null;
  // A join that ended (conflict, declined, expired) does not go on in the background, so nothing here may say so.
  const joinStopped = activeMeshJoin !== null && !isActiveMeshJoinState(activeMeshJoin.state);
  const isMeshJoinReady =
    snap.pendingLogin === null && !isWaitlistState && activeMeshJoin === null && snap.meshJoinCompleted === true;
  const railStep = isMeshJoinReady || inviteSuccess ? 3 : activeMeshJoin !== null || isWaitlistState ? 2 : 1;
  const preferredRetryProvider: CloudAuthProvider =
    (snap.lastLoginProvider ?? data?.account?.provider) === "github" && githubEnabled ? "github" : "google";
  // The machine that approved this join, by the Pen node id Pen keeps on the joined status (qrApproverNodeId). Never by
  // its name (queuedBy): with the approver offline another online machine may share it (issue 5551).
  const readyRemoteMachine = isMeshJoinReady
    ? onlineFleetMachineForPenNode(fleetFeed, data?.meshJoin?.approverNodeId ?? data?.meshJoin?.qrApproverNodeId ?? null)
    : null;
  const hostedQrEligible = (hideLocalSkip || onHostedSignIn !== undefined) && isHostedQrLoginEnabled();
  const hostedQrActive = hostedQrEligible && hostedQrPhase !== "idle";

  const bindDialogRef = (node: HTMLDivElement | null) => {
    dialogRef.current = node;
    if (!node) {
      initialFocusAppliedRef.current = false;
      return;
    }
    if (initialFocusAppliedRef.current) return;
    initialFocusAppliedRef.current = true;
    if (typeof document === "undefined" || node.contains(document.activeElement)) return;
    if (activeMeshJoin !== null) {
      node.focus();
      return;
    }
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
      style={{ ...SHELL_STYLE, outline: "none" }}
    >
      {/* The gate covers the top bar, so it brings its own edge to move the desktop window by. It lies under the card. */}
      <div aria-hidden="true" data-auth-gate-drag="" className="drag-region" style={{ position: "absolute", insetInline: 0, top: 0, height: 40, zIndex: -1 }} />
      <div style={COLUMN_STYLE}>
        <section className="goat2-onb-card" style={CARD_STYLE}>
          <header style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            <GoatEmblem size={28} />
            <ConnectProgressRail step={railStep} />
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              <h1
                id="cloud-auth-gate-title"
                className="goat2-onb-heading"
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
                {inviteSuccess
                  ? tr("authGate.unlockedTitle")
                  : isWaitlistState
                  ? tr("authGate.waitlistTitle")
                  : isMeshJoinReady
                    ? tr("authGate.readyTitle")
                    : activeMeshJoin !== null
                      ? tr("authGate.connectTitle")
                      : tr("authGate.title")}
              </h1>
              <p
                className="goat2-onb-copy"
                style={{
                  margin: 0,
                  maxWidth: "42ch",
                  fontFamily: FONT,
                  fontSize: 13.5,
                  lineHeight: 1.55,
                  color: MUTED,
                }}
              >
                {inviteSuccess
                  ? tr("authGate.unlockedSubtitle")
                  : isWaitlistState
                  ? tr("authGate.waitlistSubtitle")
                  : isMeshJoinReady
                    ? tr("authGate.readySubtitle")
                    : activeMeshJoin !== null
                      ? activeMeshJoin.state === "waiting_for_online_member" && !hideLocalSkip
                        ? tr("authGate.meshJoinStartHere")
                        : tr(joinStopped ? "authGate.joinStoppedSubtitle" : "authGate.connectSubtitle")
                      : tr("authGate.subtitle")}
              </p>
            </div>
          </header>

          {data?.fleetResetDisplaced ? <FleetResetDisplacedBanner displaced={data.fleetResetDisplaced} /> : null}

          {/* State: Loading skeleton */}
          {snap.phase === "loading" && data === null ? (
            <div data-auth-gate-loading="" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <div className="goat2-onb-well" style={{ height: 40 }} />
              <div className="goat2-onb-well" style={{ height: 40 }} />
            </div>
          ) : null}

          {/* State: Host/Network Error */}
          {snap.phase === "error" && data === null ? (
            <div data-auth-gate-error="" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div role="alert" className="goat2-onb-copy" style={ALERT_BOX}>
                {tr("authGate.offlineError")}
              </div>
              <button
                type="button"
                className="goat2-onb-btn-primary"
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
                  className="goat2-onb-btn-quiet"
                  aria-expanded={showHostDetails}
                  onClick={() => setShowHostDetails((v) => !v)}
                  style={{ ...QUIET_BTN, fontSize: 12, padding: "4px 8px", minHeight: 32 }}
                >
                  {tr("authGate.checkLocalHost")}
                </button>
                {showHostDetails && snap.error ? (
                  <div className="goat2-onb-well" style={{ ...SUBTLE_BOX, marginTop: 8, fontFamily: MONO, fontSize: 12, color: MUTED }}>
                    {snap.error}
                  </div>
                ) : null}
              </div>
            </div>
          ) : null}

          {/* State: Waiting for browser OAuth (1-click direct Google OAuth primary + collapsible reverse-paste fallback) */}
          {snap.pendingLogin !== null ? (() => {
            const pending = snap.pendingLogin;
            const browserLaunchUrl = pending.directOAuthUrl ?? pending.verificationUri;
            const safeLaunchUrl = sanitizeExternalUrl(browserLaunchUrl);
            const isDirectFlow = Boolean(pending.directOAuthUrl);
            const providerLabel = pending.provider === "github" ? "GitHub" : "Google";
            // A successful desktop IPC response does not tell us whether the browser actually opened.
            const onDesktop = onOpenExternalUrl === undefined && hasDesktopOpener();
            // A real link: a browser that blocks scripted tabs still opens one the person taps; the desktop app's opener.
            const openLaunchUrl = (event: MouseEvent<HTMLAnchorElement>) => {
              setTabBlocked(false);
              if (safeLaunchUrl === null || (onOpenExternalUrl === undefined && !hasDesktopOpener())) return;
              event.preventDefault();
              if (onDesktop) void openInDesktopBrowser(safeLaunchUrl).then((opened) => setTabBlocked(!opened));
              else openSafeExternalUrl(safeLaunchUrl, onOpenExternalUrl);
            };
            return (
              <div data-auth-gate-device="" style={{ display: "flex", flexDirection: "column", gap: 12 }}>
                {isDirectFlow ? (
                  <div className="goat2-onb-well" data-auth-gate-direct-wait="" style={SUBTLE_BOX}>
                    <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
                      <RefreshCwIcon size={15} data-spin="" style={{ color: MUTED, flexShrink: 0 }} />
                      <div className="goat2-onb-copy" style={{ fontFamily: FONT, fontSize: 13, fontWeight: 500, color: INK }}>
                        {tr("authGate.finishInBrowser", { provider: providerLabel })}
                      </div>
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
                            time: formatCountdown(pending.expiresAtMs, snap.nowMs),
                          })}
                    </div>
                  </div>
                ) : (
                  <div className="goat2-onb-well" style={SUBTLE_BOX}>
                    <div className="goat2-onb-copy" style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: MUTED }}>
                      {tr("authGate.deviceCodePrompt")}
                    </div>
                    <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
                      <code
                        data-auth-gate-user-code=""
                        style={{
                          fontFamily: MONO,
                          fontSize: 20,
                          fontWeight: 600,
                          letterSpacing: "0.14em",
                          fontVariantNumeric: "tabular-nums",
                          userSelect: "all",
                          color: INK,
                        }}
                      >
                        {pending.userCode}
                      </code>
                      <button
                        type="button"
                        className="goat2-onb-btn-secondary"
                        data-auth-gate-copy=""
                        onClick={() => void handleCopy(pending.userCode)}
                        style={COMPACT_BTN}
                      >
                        {copiedCode === pending.userCode ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                        <span>
                          {copiedCode === pending.userCode
                            ? tr("common.accountCopiedAction")
                            : tr("common.accountCopyCodeAction")}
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
                            time: formatCountdown(pending.expiresAtMs, snap.nowMs),
                          })}
                    </div>
                  </div>
                )}

                <div role="status" className="goat2-onb-copy" style={{ fontFamily: FONT, fontSize: 12, color: MUTED }}>
                  {copiedCode === pending.userCode
                    ? tr("common.accountCopiedAction")
                    : snap.loginExpired
                      ? tr("authGate.codeExpiredHint")
                      : tr("authGate.pollingStatus")}
                </div>

                {tabBlocked && !snap.loginExpired && safeLaunchUrl !== null ? (
                  <div role="alert" data-auth-gate-popup-blocked="" className="goat2-onb-copy" style={ALERT_BOX}>
                    {onDesktop ? tr("authGate.browserOpenFailed") : tr("authGate.popupBlocked")}
                  </div>
                ) : null}

                {loginError ? (
                  <div role="alert" className="goat2-onb-copy" style={ALERT_BOX}>
                    {loginError}
                  </div>
                ) : null}

                {snap.loginExpired ? (
                  <button
                    type="button"
                    className="goat2-onb-btn-primary"
                    data-auth-gate-regenerate=""
                    onClick={() => handleStart(pending.provider)}
                    style={PRIMARY_BTN}
                  >
                    {tr("authGate.generateNewCode")}
                  </button>
                ) : safeLaunchUrl !== null ? (
                  <a
                    href={safeLaunchUrl}
                    target="_blank"
                    rel="noopener noreferrer"
                    className="goat2-onb-btn-primary"
                    data-auth-gate-open-browser=""
                    onClick={openLaunchUrl}
                    style={{ ...PRIMARY_BTN, textDecoration: "none", boxSizing: "border-box" }}
                  >
                    <ExternalLinkIcon size={14} />
                    <span>
                      {tabBlocked
                        ? tr("authGate.openSignInPage")
                        : isDirectFlow
                          ? tr("authGate.openBrowserAgain")
                          : tr("authGate.openBrowserHost", { host: loginHostLabel })}
                    </span>
                  </a>
                ) : null}

                {onDesktop && !snap.loginExpired && safeLaunchUrl !== null ? (
                  <button type="button" className="goat2-onb-btn-secondary" data-auth-gate-copy-link="" onClick={() => void handleCopy(safeLaunchUrl)} style={SECONDARY_BTN}>
                    {copiedCode === safeLaunchUrl ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                    <span>{copiedCode === safeLaunchUrl ? tr("common.accountCopiedAction") : tr("providers.auth.copyLink")}</span>
                  </button>
                ) : null}

                <button
                  type="button"
                  className="goat2-onb-btn-secondary"
                  data-auth-gate-cancel=""
                  onClick={() => {
                    setHandoffOpen(false);
                    setHandoffCode("");
                    setHandoffError(null);
                    setTabBlocked(false);
                    cancelCloudSignIn();
                  }}
                  style={SECONDARY_BTN}
                >
                  {tr("common.accountCancelSignInAction")}
                </button>

                {/* Reverse-paste fallback: paste handoffCode copied from browser INTO GOAT 2 */}
                {!snap.loginExpired ? (
                  <div style={{ display: "flex", flexDirection: "column", gap: 8, paddingTop: 2 }}>
                    <button
                      type="button"
                      className="goat2-onb-btn-quiet"
                      aria-expanded={handoffOpen}
                      data-auth-gate-handoff-toggle=""
                      onClick={() => {
                        setHandoffOpen((v) => !v);
                        setHandoffError(null);
                      }}
                      style={{ ...QUIET_BTN, fontSize: 12, padding: "4px 8px", minHeight: 32, alignSelf: "center" }}
                    >
                      {tr("authGate.handoffFallbackToggle")}
                    </button>
                    {handoffOpen ? (
                      <form
                        {...imeHandoffForm}
                        data-auth-gate-handoff-panel=""
                        onSubmit={(e) => void handleSubmitHandoff(e)}
                        style={{ display: "flex", flexDirection: "column", gap: 8 }}
                      >
                        <div style={{ display: "flex", gap: 8, alignItems: "center" }}>
                          <input
                            type="text"
                            data-auth-gate-handoff-input=""
                            aria-label={tr("authGate.handoffInputLabel")}
                            placeholder={tr("authGate.handoffInputPlaceholder")}
                            autoComplete="off"
                            spellCheck={false}
                            disabled={handoffSubmitting}
                            value={handoffCode}
                            onChange={(e) => {
                              setHandoffCode(e.target.value);
                              if (handoffError) setHandoffError(null);
                            }}
                            style={{
                              ...CODE_INPUT_STYLE,
                              textTransform: "none",
                              letterSpacing: "0.02em",
                              fontSize: 13,
                              minHeight: 36,
                              flex: 1,
                            }}
                          />
                          <button
                            type="submit"
                            className="goat2-onb-btn-primary"
                            data-auth-gate-handoff-submit=""
                            disabled={handoffSubmitting || handoffCode.trim().length === 0}
                            style={{
                              ...PRIMARY_BTN,
                              width: "auto",
                              minHeight: 36,
                              padding: "6px 14px",
                              opacity: handoffSubmitting || handoffCode.trim().length === 0 ? 0.5 : 1,
                            }}
                          >
                            {tr("authGate.handoffConnectCta")}
                          </button>
                        </div>
                        {handoffError ? <OnboardingDiagnosticsBanner error={handoffError} stage="auth" primaryDataAttr="data-auth-gate-handoff-error" preserveRawMessage /> : null}
                      </form>
                    ) : null}
                  </div>
                ) : null}
              </div>
            );
          })() : null}

          {/* State: Waitlist / Invite Code Step */}
          {snap.pendingLogin === null && isWaitlistState && data?.account ? (
            <div data-auth-gate-waitlist="" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
              <div
                className="goat2-onb-well"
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
                        : tr("common.accountEarlyAccessWaitlistBadge")
                    }
                    tone={inviteSuccess ? "ready" : "warn"}
                    dot
                  />
                  <button
                    type="button"
                    className="goat2-onb-btn-quiet"
                    data-auth-gate-signout=""
                    disabled={snap.busyAction === "logout"}
                    onClick={() => {
                      void signOutCloudAccount().catch((err: unknown) => {
                        setInviteError(
                          err instanceof Error ? err.message : tr("common.accountEarlyAccessRedeemErrorFallback"),
                        );
                      });
                    }}
                    style={{ ...QUIET_BTN, fontSize: 12, padding: "4px 8px", minHeight: 32 }}
                  >
                    {tr("common.accountSignOutAction")}
                  </button>
                </div>
              </div>

              {inviteSuccess ? (
                <>
                  <div role="status" className="goat2-onb-copy" style={SUCCESS_BOX}>
                    {tr("authGate.inviteUnlocked")}
                  </div>
                  <button
                    type="button"
                    className="goat2-onb-btn-primary"
                    data-auth-gate-continue=""
                    autoFocus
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
                <form {...imeInviteForm} onSubmit={(e) => void handleRedeem(e)} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                  <label
                    htmlFor="cloud-auth-invite-input"
                    style={{ fontFamily: FONT, fontSize: 12, fontWeight: 500, color: INK }}
                  >
                    {tr("authGate.inviteInputLabel")}
                  </label>
                  <input
                    id="cloud-auth-invite-input"
                    data-auth-gate-invite-input=""
                    autoFocus
                    type="text"
                    autoComplete="off"
                    spellCheck={false}
                    disabled={snap.busyAction === "redeem"}
                    placeholder={tr("common.accountEarlyAccessCodePlaceholder")}
                    value={inviteCode}
                    onChange={(e) => {
                      setInviteCode(formatEarlyAccessInputChange(e.target.value));
                      if (inviteError) setInviteError(null);
                    }}
                    style={CODE_INPUT_STYLE}
                  />
                  {inviteError ? <OnboardingDiagnosticsBanner error={inviteError} stage="auth" primaryDataAttr="data-auth-gate-invite-error" preserveRawMessage /> : null}
                  <button
                    type="submit"
                    className="goat2-onb-btn-primary"
                    data-auth-gate-redeem=""
                    disabled={snap.busyAction === "redeem" || inviteCode.trim().length === 0}
                    style={PRIMARY_BTN}
                  >
                    {snap.busyAction === "redeem"
                      ? tr("common.accountEarlyAccessRedeemingAction")
                      : tr("authGate.redeemCta")}
                  </button>
                </form>
              )}
            </div>
          ) : null}

          {/* State: Automatic Pen 2 Mesh Join Progress (pending approval / waiting online / non-solo conflict / refused) */}
          {activeMeshJoin !== null ? (
            <AccountMeshJoinPanel
              meshJoin={activeMeshJoin}
              busy={snap.busyAction !== null}
              nowMs={snap.nowMs}
              preferredProvider={preferredRetryProvider}
              qrError={snap.error}
              onRetryStatus={() => void refreshCloudAccountStatus({ silent: false })}
              onRefreshQr={() => void refreshCloudMeshJoinQr()}
              onRetrySignIn={(provider) => handleStart(provider)}
              onUseLocalWhileWaiting={!hideLocalSkip ? handleSkipLocal : undefined}
              onCancel={() => void cancelCloudMeshJoin()}
            />
          ) : null}

          {/* State: Connected & Ready Handoff (after automatic device join completes, P1-1 + Track 3) */}
          {isMeshJoinReady ? (
            <MeshJoinReadyCard
              remoteMachine={readyRemoteMachine}
              onDispatch={(machine) => {
                acknowledgeCloudMeshJoinCompleted();
                setDismissedAfterUnlock(true);
                onUnlocked?.();
                dispatchToMachine(machine, { client: hostClient });
              }}
              onContinue={() => {
                acknowledgeCloudMeshJoinCompleted();
                setDismissedAfterUnlock(true);
                onUnlocked?.();
              }}
            />
          ) : null}

          {/* State: Hosted Temporary Web QR Login (60s QR + 2-digit Number Matching) */}
          {snap.pendingLogin === null && activeMeshJoin === null && !isWaitlistState && hostedQrActive ? (
            <HostedQrLoginPanel onBack={() => cancelHostedQrLogin()} />
          ) : null}

          {/* State: Unauthenticated (Google primary + GitHub status-aware secondary + optional Hosted Mobile QR) */}
          {snap.pendingLogin === null && activeMeshJoin === null && !isWaitlistState && !hostedQrActive && data !== null && !data.authenticated ? (
            <div data-auth-gate-providers="" style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <button
                type="button"
                className="goat2-onb-btn-primary"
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
                  className="goat2-onb-btn-secondary"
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
                    className="goat2-onb-copy"
                    style={{ fontFamily: FONT, fontSize: 12, lineHeight: "17px", color: MUTED }}
                  >
                    {tr("authGate.githubUnavailable")}
                  </div>
                ) : null}
              </div>

              {hostedQrEligible ? (
                <button
                  type="button"
                  className="goat2-onb-btn-secondary"
                  data-auth-gate-hosted-qr=""
                  disabled={snap.busyAction !== null}
                  onClick={() => { void HostedQrLoginPanel.preload().catch(() => undefined); void startHostedQrLogin(); }}
                  style={SECONDARY_BTN}
                >
                  <SmartphoneIcon size={15} />
                  <span>{tr("hosted.signInWithMobileQrAction")}</span>
                </button>
              ) : null}

              {loginError ? <OnboardingDiagnosticsBanner error={loginError} stage="auth" primaryDataAttr="data-auth-gate-login-error" preserveRawMessage /> : null}
            </div>
          ) : null}

          {/* Quiet local-only escape hatch (NO 4: flat borderless resting state, hidden on hosted web) */}
          {!inviteSuccess && !isMeshJoinReady && !(snap.phase === "loading" && data === null) && (!hideLocalSkip || (snap.pendingLogin === null && activeMeshJoin === null && data !== null && !data.authenticated)) ? (
            <footer data-auth-gate-local-footer="" style={{ borderTop: `1px solid ${BORDER}`, paddingTop: 12, display: "flex", flexDirection: "column", alignItems: "center", gap: 6 }}>
              {!hideLocalSkip ? (
                <>
                  {activeMeshJoin?.state !== "waiting_for_online_member" ? (
                    <button type="button" className="goat2-onb-btn-quiet" data-auth-gate-skip-local="" onClick={handleSkipLocal} style={QUIET_BTN}>
                      {isWaitlistState || joinStopped ? tr("authGate.startOnThisComputer") : activeMeshJoin !== null ? tr("authGate.useWhileWaiting") : tr("authGate.continueWithoutSignIn")}
                    </button>
                  ) : null}
                  {activeMeshJoin?.requiresSignIn !== true ? (
                    <p
                      data-auth-gate-skip-caption=""
                      className="goat2-onb-copy"
                      style={{
                        margin: 0,
                        maxWidth: "40ch",
                        fontFamily: FONT,
                        fontSize: 12,
                        lineHeight: "17px",
                        color: MUTED,
                        textAlign: "center",
                        textWrap: "pretty",
                      }}
                    >
                      {activeMeshJoin !== null
                        ? tr(joinStopped ? "authGate.joinStoppedCaption" : "authGate.useWhileWaitingCaption")
                        : tr("authGate.continueWithoutSignInCaption")}
                    </p>
                  ) : null}
                </>
              ) : null}
              {snap.pendingLogin === null && activeMeshJoin === null && data !== null && !data.authenticated ? (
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
