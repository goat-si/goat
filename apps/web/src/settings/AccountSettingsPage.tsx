// Settings › Account (UX-P10-ACCOUNT): account profile & status, browser/device-code sign-in handoff,
// live linked machines & paired devices summary from HostClient, and local-only mode preference.
import { useEffect, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import { confirmDialog, openExternalUrl } from "@v1/surfaces";
import type { FleetFeed } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { PhonesFeed } from "../host/phones.ts";
import { useWebLocale, useWebT, type WebLocale } from "../i18n/index.ts";
import { FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import {
  CheckIcon,
  CopyIcon,
  ExternalLinkIcon,
  LaptopIcon,
  RefreshCwIcon,
  ShieldCheckIcon,
  SmartphoneIcon,
  UserRoundIcon,
} from "../v1/components/solar/index.tsx";
import {
  CARD_STYLE,
  CardHeader,
  MONO_TEXT,
  PAGE_COLUMN,
  PAGE_SHELL,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SUBTLE_BOX_STYLE,
  SettingRow,
  StatusPill,
  disabledStyle,
  type PillTone,
} from "./projects/styles.tsx";

export const SETTINGS_ACCOUNT_PATH = "/settings/account";
export const ACCOUNT_LOCAL_ONLY_STORAGE_KEY = "goat2:account-local-only";

export interface AccountPlanSummary {
  readonly name: string;
  readonly entitlements?: ReadonlyArray<string>;
}

export interface AccountProfile {
  readonly accountId: string;
  readonly displayName: string;
  readonly email?: string | null;
  readonly avatarUrl?: string | null;
  readonly plan?: AccountPlanSummary | null;
  readonly signedInAt?: string | null;
}

export interface AccountSignInFlow {
  readonly mode: "browser" | "device_code";
  readonly verificationUrl?: string | null;
  readonly userCode?: string | null;
  readonly expiresAt?: string | null;
  readonly message?: string | null;
}

export type AccountSessionState =
  | { readonly status: "loading" }
  | { readonly status: "signed_out"; readonly localOnly: boolean; readonly error?: string | null }
  | { readonly status: "signing_in"; readonly flow: AccountSignInFlow }
  | { readonly status: "signed_in"; readonly profile: AccountProfile }
  | {
      readonly status: "disconnected";
      readonly lastKnownProfile?: AccountProfile | null;
      readonly message?: string | null;
    }
  | { readonly status: "unavailable"; readonly localOnly: boolean; readonly reason?: string | null };

export interface AccountSettingsPageProps {
  readonly session?: AccountSessionState | undefined;
  readonly linkedMachinesCount?: number | null | undefined;
  readonly onlineMachinesCount?: number | null | undefined;
  readonly linkedDevicesCount?: number | null | undefined;
  readonly onStartSignIn?: (() => Promise<void> | void) | undefined;
  readonly onCancelSignIn?: (() => Promise<void> | void) | undefined;
  readonly onSignOut?: (() => Promise<void> | void) | undefined;
  readonly onContinueLocalOnly?: ((enabled: boolean) => Promise<void> | void) | undefined;
  readonly onRetry?: (() => Promise<void> | void) | undefined;
  readonly onOpenMachines?: (() => void) | undefined;
  readonly onOpenExternalUrl?: ((url: string) => void) | undefined;
}

type BusyAction = "sign_in" | "cancel_sign_in" | "sign_out" | "local_only" | "retry" | null;

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_FLEET: FleetFeed = { snapshot: null, unavailable: null };
const EMPTY_PHONES: PhonesFeed = { known: false, capacity: null, phones: null, pairings: [], ended: [], unavailable: null };
const INLINE_BUTTON_CONTENT: CSSProperties = { display: "inline-flex", alignItems: "center", gap: 6 };
const ACTION_ROW: CSSProperties = { display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" };
const ROW_BETWEEN: CSSProperties = { display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" };
const ICON_CIRCLE_40: CSSProperties = { width: 40, height: 40, borderRadius: "50%", border: "1px solid var(--goat2-border, #ECECEC)", backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", display: "flex", alignItems: "center", justifyContent: "center", flexShrink: 0 };
const ALERT_BOX_STYLE: CSSProperties = { backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", border: "1px solid var(--goat2-danger-border, #F2C9C9)", borderRadius: 8, padding: "8px 12px", ...text(12, "var(--goat2-danger, #D83A3A)") };
const ENTITLEMENT_CHIP_STYLE: CSSProperties = { display: "inline-flex", alignItems: "center", gap: 5, backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", border: "1px solid var(--goat2-border, #ECECEC)", borderRadius: 999, padding: "2px 9px", ...text(11, INK, 500) };

export function readLocalOnlyPreference(): boolean {
  try {
    if (typeof window === "undefined" || !window.localStorage) return false;
    return window.localStorage.getItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY) === "true";
  } catch {
    return false;
  }
}

export function writeLocalOnlyPreference(enabled: boolean): void {
  try {
    if (typeof window === "undefined" || !window.localStorage) return;
    if (enabled) {
      window.localStorage.setItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY, "true");
    } else {
      window.localStorage.removeItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY);
    }
  } catch {
    // Ignore storage quota/privacy-mode failures safely.
  }
}

export function getAccountInitials(displayName: string, email?: string | null): string {
  const trimmedName = displayName.trim();
  if (trimmedName.length > 0) {
    const parts = trimmedName.split(/\s+/).filter((part) => part.length > 0);
    if (parts.length >= 2) {
      const first = Array.from(parts[0] ?? "")[0] ?? "";
      const last = Array.from(parts[parts.length - 1] ?? "")[0] ?? "";
      const combined = `${first}${last}`.toUpperCase();
      if (combined.length > 0) return combined;
    }
    return Array.from(trimmedName).slice(0, 2).join("").toUpperCase();
  }

  const trimmedEmail = email?.trim() ?? "";
  if (trimmedEmail.length > 0) {
    const localPart = trimmedEmail.split("@")[0] ?? "";
    const segments = localPart.split(/[._+-]+/).filter((part) => part.length > 0);
    if (segments.length >= 2) {
      const first = Array.from(segments[0] ?? "")[0] ?? "";
      const second = Array.from(segments[1] ?? "")[0] ?? "";
      const combined = `${first}${second}`.toUpperCase();
      if (combined.length > 0) return combined;
    }
    return Array.from(localPart).slice(0, 2).join("").toUpperCase();
  }

  return "";
}

const MAX_AVATAR_DATA_URL_LENGTH = 262_144;
const RASTER_DATA_IMAGE_RE = /^data:image\/(?:png|jpeg|gif|webp);base64,[A-Za-z0-9+/=]+$/i;

function isLoopbackHostname(hostname: string): boolean {
  const lower = hostname.toLowerCase();
  return lower === "localhost" || lower === "127.0.0.1" || lower === "::1" || lower === "[::1]";
}

export function accountSignInFlowKey(flow: AccountSignInFlow): string {
  return `${flow.mode}|${flow.userCode ?? ""}|${flow.verificationUrl ?? ""}|${flow.expiresAt ?? ""}`;
}

export function sanitizeExternalUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  const trimmed = url.trim();
  if (trimmed.length === 0) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === "https:") return parsed.toString();
    if (parsed.protocol === "http:" && isLoopbackHostname(parsed.hostname)) return parsed.toString();
    return null;
  } catch {
    return null;
  }
}

export function sanitizeAvatarUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  const trimmed = url.trim();
  if (trimmed.length === 0) return null;
  if (trimmed.length <= MAX_AVATAR_DATA_URL_LENGTH && RASTER_DATA_IMAGE_RE.test(trimmed)) {
    return trimmed;
  }
  return sanitizeExternalUrl(trimmed);
}

export function openSafeExternalUrl(url: string, onOpenExternalUrl?: (url: string) => void): boolean {
  const safeUrl = sanitizeExternalUrl(url);
  if (safeUrl === null) return false;
  if (onOpenExternalUrl) {
    onOpenExternalUrl(safeUrl);
    return true;
  }
  void openExternalUrl(safeUrl).catch(() => {
    if (typeof window !== "undefined") {
      window.open(safeUrl, "_blank", "noopener,noreferrer");
    }
  });
  return true;
}

export function formatExpiryDisplay(expiresAt: string, locale: WebLocale): string {
  const parsed = Date.parse(expiresAt);
  if (!Number.isFinite(parsed)) return expiresAt;
  try {
    return new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit" }).format(new Date(parsed));
  } catch {
    return expiresAt;
  }
}

function AccountAvatar({
  displayName,
  email,
  avatarUrl,
  size = 44,
}: {
  readonly displayName: string;
  readonly email?: string | null | undefined;
  readonly avatarUrl?: string | null | undefined;
  readonly size?: number;
}) {
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const safeAvatarUrl = sanitizeAvatarUrl(avatarUrl);
  const showImage = safeAvatarUrl !== null && failedUrl !== safeAvatarUrl;

  if (showImage) {
    return (
      <img
        src={safeAvatarUrl}
        alt={displayName}
        referrerPolicy="no-referrer"
        data-account-avatar-image=""
        onError={() => setFailedUrl(safeAvatarUrl)}
        style={{
          width: size,
          height: size,
          borderRadius: "50%",
          objectFit: "cover",
          border: "1px solid var(--goat2-border, #ECECEC)",
          backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
          flexShrink: 0,
        }}
      />
    );
  }

  const initials = getAccountInitials(displayName, email);
  return (
    <div
      aria-hidden="true"
      data-account-avatar-fallback=""
      style={{ ...ICON_CIRCLE_40, width: size, height: size, ...text(14, INK, 600) }}
    >
      {initials.length > 0 ? initials : <UserRoundIcon size={Math.round(size * 0.45)} style={{ color: MUTED }} />}
    </div>
  );
}

function statusPillMeta(session: AccountSessionState): {
  readonly tone: PillTone;
  readonly labelKey:
    | "settings.account.signedInBadge"
    | "settings.account.signedOutBadge"
    | "settings.account.localOnlyBadge"
    | "settings.account.signingInBadge"
    | "settings.account.loadingBadge"
    | "settings.account.disconnectedBadge"
    | "settings.account.unavailableBadge";
} {
  switch (session.status) {
    case "signed_in":
      return { tone: "ready", labelKey: "settings.account.signedInBadge" };
    case "signing_in":
      return { tone: "info", labelKey: "settings.account.signingInBadge" };
    case "loading":
      return { tone: "info", labelKey: "settings.account.loadingBadge" };
    case "disconnected":
      return { tone: "warn", labelKey: "settings.account.disconnectedBadge" };
    case "signed_out":
      return {
        tone: "muted",
        labelKey: session.localOnly ? "settings.account.localOnlyBadge" : "settings.account.signedOutBadge",
      };
    case "unavailable":
      return {
        tone: "muted",
        labelKey: session.localOnly ? "settings.account.localOnlyBadge" : "settings.account.unavailableBadge",
      };
  }
}

export function AccountSettingsMain({
  session,
  linkedMachinesCount,
  onlineMachinesCount,
  linkedDevicesCount,
  onStartSignIn,
  onCancelSignIn,
  onSignOut,
  onContinueLocalOnly,
  onRetry,
  onOpenMachines,
  onOpenExternalUrl,
}: AccountSettingsPageProps) {
  const webT = useWebT();
  const locale = useWebLocale();
  const client = useOptionalHostClient();

  const [localOnlyPref, setLocalOnlyPref] = useState<boolean>(() => readLocalOnlyPreference());
  const [fleetFeed, setFleetFeed] = useState<FleetFeed>(EMPTY_FLEET);
  const [phonesFeed, setPhonesFeed] = useState<PhonesFeed>(EMPTY_PHONES);
  const [busyAction, setBusyAction] = useState<BusyAction>(null);
  const [scopedActionError, setScopedActionError] = useState<{ readonly scope: string; readonly message: string } | null>(null);
  const [scopedCopiedCode, setScopedCopiedCode] = useState<{ readonly scope: string; readonly code: string } | null>(null);
  const [scopedCopyError, setScopedCopyError] = useState<{ readonly scope: string; readonly message: string } | null>(null);
  const mountedRef = useRef(true);

  const connection = useSyncExternalStore(
    client ? client.subscribe : NOOP_SUBSCRIBE,
    () => client?.getSnapshot().connection ?? null,
    () => null,
  );

  const needFleetFeed = linkedMachinesCount === undefined || onlineMachinesCount === undefined;
  const needPhonesFeed = linkedDevicesCount === undefined;

  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to live HostClient fleet and paired-phone feeds when explicit counts are omitted
  useEffect(() => {
    mountedRef.current = true;
    const stopFleet = client && needFleetFeed ? client.watchFleet(setFleetFeed) : undefined;
    const stopPhones = client && needPhonesFeed ? client.watchPhones(setPhonesFeed) : undefined;
    return () => {
      mountedRef.current = false;
      stopFleet?.();
      stopPhones?.();
    };
  }, [client, needFleetFeed, needPhonesFeed]);

  const hasLocalOnlyControl = onContinueLocalOnly !== undefined;

  const effectiveSession: AccountSessionState =
    session ??
    (client !== null && connection === "connecting"
      ? { status: "loading" }
      : client !== null && connection === "closed"
        ? { status: "disconnected" }
        : { status: "unavailable", localOnly: hasLocalOnlyControl && localOnlyPref });

  const sessionScope =
    effectiveSession.status === "signing_in"
      ? `signing_in:${accountSignInFlowKey(effectiveSession.flow)}`
      : effectiveSession.status === "signed_in"
        ? `signed_in:${effectiveSession.profile.accountId}`
        : effectiveSession.status === "signed_out"
          ? `signed_out:${effectiveSession.localOnly ? "local" : "default"}`
          : effectiveSession.status === "unavailable"
            ? `unavailable:${effectiveSession.localOnly ? "local" : "default"}`
            : effectiveSession.status;

  const actionError = scopedActionError?.scope === sessionScope ? scopedActionError.message : null;
  const copiedCode = scopedCopiedCode?.scope === sessionScope ? scopedCopiedCode.code : null;
  const copyError = scopedCopyError?.scope === sessionScope ? scopedCopyError.message : null;

  const resolvedMachinesCount: number | null =
    linkedMachinesCount !== undefined
      ? linkedMachinesCount
      : fleetFeed.snapshot !== null
        ? fleetFeed.snapshot.machines.length
        : null;

  const resolvedOnlineMachinesCount: number | null =
    onlineMachinesCount !== undefined
      ? onlineMachinesCount
      : fleetFeed.snapshot !== null
        ? fleetFeed.snapshot.machines.filter((machine) => machine.status.state === "online").length
        : null;

  const resolvedDevicesCount: number | null =
    linkedDevicesCount !== undefined
      ? linkedDevicesCount
      : phonesFeed.phones !== null
        ? phonesFeed.phones.length
        : null;

  const isLocalOnly =
    effectiveSession.status === "signed_out" || effectiveSession.status === "unavailable"
      ? effectiveSession.localOnly
      : false;

  const runAction = async (kind: Exclude<BusyAction, null>, task: () => Promise<void> | void) => {
    if (busyAction !== null) return;
    const scopeAtStart = sessionScope;
    setBusyAction(kind);
    setScopedActionError(null);
    try {
      await task();
    } catch (error) {
      if (!mountedRef.current) return;
      const message =
        error instanceof Error && error.message.trim().length > 0
          ? error.message
          : webT("settings.account.actionErrorFallback");
      setScopedActionError({ scope: scopeAtStart, message });
    } finally {
      if (mountedRef.current) setBusyAction(null);
    }
  };

  const handleStartSignIn = () => {
    if (!onStartSignIn) return;
    void runAction("sign_in", async () => {
      await onStartSignIn();
      writeLocalOnlyPreference(false);
      if (mountedRef.current) setLocalOnlyPref(false);
    });
  };
  const handleCancelSignIn = () => {
    if (onCancelSignIn) void runAction("cancel_sign_in", onCancelSignIn);
  };
  const handleSignOut = (displayName: string) => {
    if (!onSignOut || busyAction !== null) return;
    void runAction("sign_out", async () => {
      const confirmed = await confirmDialog(
        webT("settings.account.signOutConfirm", { name: displayName }),
        { variant: "destructive" },
      );
      if (!confirmed || !mountedRef.current) return;
      await onSignOut();
    });
  };
  const handleRetry = () => {
    if (onRetry) void runAction("retry", onRetry);
  };
  const handleContinueLocalOnly = (enabled: boolean) => {
    if (!hasLocalOnlyControl) return;
    void runAction("local_only", async () => {
      await onContinueLocalOnly?.(enabled);
      writeLocalOnlyPreference(enabled);
      if (mountedRef.current) setLocalOnlyPref(enabled);
    });
  };

  const handleCopyCode = async (code: string) => {
    const scopeAtStart = sessionScope;
    setScopedCopyError(null);
    try {
      if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) {
        throw new Error("clipboard unavailable");
      }
      await navigator.clipboard.writeText(code);
      if (mountedRef.current) setScopedCopiedCode({ scope: scopeAtStart, code });
    } catch {
      if (mountedRef.current) {
        setScopedCopiedCode(null);
        setScopedCopyError({ scope: scopeAtStart, message: webT("settings.account.copyError") });
      }
    }
  };

  const pill = statusPillMeta(effectiveSession);
  const machinesSummary =
    resolvedMachinesCount !== null
      ? resolvedMachinesCount === 1
        ? webT("settings.account.machinesCountOne")
        : webT("settings.account.machinesCountOther", { count: resolvedMachinesCount })
      : linkedMachinesCount === null || client === null
        ? webT("settings.account.noHostConnected")
        : fleetFeed.unavailable !== null
          ? fleetFeed.unavailable
          : webT("settings.account.checkingStatus");

  const machinesOnlineDescription =
    resolvedMachinesCount !== null && resolvedOnlineMachinesCount !== null
      ? webT("settings.account.machinesOnlineDetail", { online: resolvedOnlineMachinesCount })
      : undefined;

  const phonesSummary =
    resolvedDevicesCount !== null
      ? resolvedDevicesCount === 1
        ? webT("settings.account.phonesCountOne")
        : webT("settings.account.phonesCountOther", { count: resolvedDevicesCount })
      : linkedDevicesCount === null || client === null
        ? webT("settings.account.noHostConnected")
        : !phonesFeed.known
          ? webT("settings.account.checkingStatus")
          : phonesFeed.unavailable !== null
            ? phonesFeed.unavailable
            : phonesFeed.capacity === null
              ? webT("settings.account.phonesUnavailable")
              : webT("settings.account.checkingStatus");

  const showEnableLocalInCard3 =
    hasLocalOnlyControl &&
    !isLocalOnly &&
    (effectiveSession.status === "signed_out" || effectiveSession.status === "unavailable");
  const showDisableLocalInCard3 = hasLocalOnlyControl && isLocalOnly;
  const showSwitchToSignInInCard3 = isLocalOnly && onStartSignIn !== undefined;

  return (
    <div data-settings-page="account" style={PAGE_SHELL}>
      <div style={PAGE_COLUMN}>
        <header style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.account.title")}</h1>
          <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.account.subtitle")}</p>
        </header>

        {/* Card 1: Account Profile & Status */}
        <section
          aria-label={webT("settings.account.profileSection")}
          data-account-profile-card=""
          style={CARD_STYLE}
        >
          <CardHeader
            title={webT("settings.account.profileSection")}
            action={<StatusPill label={webT(pill.labelKey)} tone={pill.tone} dot />}
          />

          {effectiveSession.status === "loading" && (
            <div role="status" data-account-loading="" style={SUBTLE_BOX_STYLE}>
              <span style={text(13, MUTED)}>{webT("settings.account.loadingDetail")}</span>
            </div>
          )}

          {effectiveSession.status === "signed_in" && (
            <>
              <div style={ROW_BETWEEN}>
                <div style={{ display: "flex", alignItems: "center", gap: 12, minWidth: 0, flex: "1 1 240px" }}>
                  <AccountAvatar
                    displayName={effectiveSession.profile.displayName}
                    email={effectiveSession.profile.email}
                    avatarUrl={effectiveSession.profile.avatarUrl}
                  />
                  <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                    <div style={{ ...text(15, INK, 600), overflowWrap: "anywhere" }}>
                      {effectiveSession.profile.displayName}
                    </div>
                    {effectiveSession.profile.email ? (
                      <div style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>
                        {effectiveSession.profile.email}
                      </div>
                    ) : null}
                  </div>
                </div>
                {onSignOut ? (
                  <button
                    type="button"
                    data-account-sign-out=""
                    disabled={busyAction !== null}
                    onClick={() => handleSignOut(effectiveSession.profile.displayName)}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(busyAction !== null) }}
                  >
                    {busyAction === "sign_out"
                      ? webT("settings.account.signingOutAction")
                      : webT("settings.account.signOutAction")}
                  </button>
                ) : null}
              </div>

              <div style={{ display: "flex", flexDirection: "column", gap: 12, paddingTop: 4 }}>
                <SettingRow label={webT("settings.account.accountIdLabel")} first>
                  <span data-account-id="" style={{ ...text(12, INK), ...MONO_TEXT }}>
                    {effectiveSession.profile.accountId}
                  </span>
                </SettingRow>

                {effectiveSession.profile.email ? (
                  <SettingRow label={webT("settings.account.emailLabel")}>
                    <span data-account-email="" style={{ ...text(13, INK), overflowWrap: "anywhere" }}>
                      {effectiveSession.profile.email}
                    </span>
                  </SettingRow>
                ) : null}

                {effectiveSession.profile.plan ? (
                  <SettingRow label={webT("settings.account.planLabel")}>
                    <StatusPill label={effectiveSession.profile.plan.name} tone="info" />
                  </SettingRow>
                ) : null}

                {effectiveSession.profile.plan?.entitlements &&
                effectiveSession.profile.plan.entitlements.length > 0 ? (
                  <SettingRow label={webT("settings.account.entitlementsLabel")}>
                    <div
                      data-account-entitlements=""
                      style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}
                    >
                      {effectiveSession.profile.plan.entitlements.map((entitlement) => (
                        <span key={entitlement} style={ENTITLEMENT_CHIP_STYLE}>
                          <ShieldCheckIcon size={12} style={{ color: MUTED, flexShrink: 0 }} />
                          <span>{entitlement}</span>
                        </span>
                      ))}
                    </div>
                  </SettingRow>
                ) : null}
              </div>
            </>
          )}

          {effectiveSession.status === "signing_in" && (() => {
            const { flow } = effectiveSession;
            const safeVerificationUrl = sanitizeExternalUrl(flow.verificationUrl);
            const userCode = flow.userCode?.trim() ?? "";
            const isCopied = userCode.length > 0 && copiedCode === userCode;
            return (
              <>
                <p style={{ ...text(13, MUTED), margin: 0 }}>
                  {flow.message ?? webT("settings.account.signingInDetail")}
                </p>

                {userCode.length > 0 ? (
                  <div data-account-device-code-box="" style={SUBTLE_BOX_STYLE}>
                    <div style={text(11, FAINT, 600)}>{webT("settings.account.deviceCodeLabel")}</div>
                    <div style={ROW_BETWEEN}>
                      <code
                        data-account-device-code=""
                        style={{
                          ...text(18, INK, 600),
                          ...MONO_TEXT,
                          fontVariantNumeric: "tabular-nums",
                          letterSpacing: "0.08em",
                        }}
                      >
                        {userCode}
                      </code>
                      <button
                        type="button"
                        data-account-copy-code=""
                        onClick={() => void handleCopyCode(userCode)}
                        style={SECONDARY_BUTTON}
                      >
                        <span style={INLINE_BUTTON_CONTENT}>
                          {isCopied ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                          <span>
                            {isCopied
                              ? webT("settings.account.copiedAction")
                              : webT("settings.account.copyCodeAction")}
                          </span>
                        </span>
                      </button>
                    </div>
                    {flow.expiresAt ? (
                      <div style={text(12, MUTED)}>
                        {webT("settings.account.codeExpires", {
                          time: formatExpiryDisplay(flow.expiresAt, locale),
                        })}
                      </div>
                    ) : null}
                  </div>
                ) : flow.expiresAt ? (
                  <div style={text(12, MUTED)}>
                    {webT("settings.account.codeExpires", {
                      time: formatExpiryDisplay(flow.expiresAt, locale),
                    })}
                  </div>
                ) : null}

                {copyError ? (
                  <div role="alert" data-account-copy-error="" style={ALERT_BOX_STYLE}>
                    {copyError}
                  </div>
                ) : null}

                <div style={ACTION_ROW}>
                  {safeVerificationUrl !== null ? (
                    <button
                      type="button"
                      data-account-open-browser=""
                      onClick={() => openSafeExternalUrl(safeVerificationUrl, onOpenExternalUrl)}
                      style={PRIMARY_BUTTON}
                    >
                      <span style={INLINE_BUTTON_CONTENT}>
                        <ExternalLinkIcon size={13} />
                        <span>{webT("settings.account.openBrowserAction")}</span>
                      </span>
                    </button>
                  ) : null}
                  {onCancelSignIn ? (
                    <button
                      type="button"
                      data-account-cancel-sign-in=""
                      disabled={busyAction !== null}
                      onClick={handleCancelSignIn}
                      style={{ ...SECONDARY_BUTTON, ...disabledStyle(busyAction !== null) }}
                    >
                      {webT("settings.account.cancelSignInAction")}
                    </button>
                  ) : null}
                </div>
              </>
            );
          })()}

          {effectiveSession.status === "signed_out" && (
            <>
              <div style={{ display: "flex", alignItems: "flex-start", gap: 12 }}>
                <div aria-hidden="true" style={ICON_CIRCLE_40}>
                  <UserRoundIcon size={18} style={{ color: MUTED }} />
                </div>
                <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
                  <div style={text(14, INK, 600)}>
                    {effectiveSession.localOnly
                      ? webT("settings.account.localOnlyTitle")
                      : webT("settings.account.signedOutTitle")}
                  </div>
                  <p style={{ ...text(12, MUTED), margin: 0 }}>
                    {effectiveSession.localOnly
                      ? webT("settings.account.localOnlyDetail")
                      : webT("settings.account.signedOutDetail")}
                  </p>
                </div>
              </div>

              {effectiveSession.error ? (
                <div role="alert" data-account-session-error="" style={ALERT_BOX_STYLE}>
                  {effectiveSession.error}
                </div>
              ) : null}

              {onStartSignIn || (hasLocalOnlyControl && !effectiveSession.localOnly) ? (
                <div style={ACTION_ROW}>
                  {onStartSignIn ? (
                    <button
                      type="button"
                      data-account-sign-in=""
                      disabled={busyAction !== null}
                      onClick={handleStartSignIn}
                      style={{ ...PRIMARY_BUTTON, ...disabledStyle(busyAction !== null) }}
                    >
                      {busyAction === "sign_in"
                        ? webT("settings.account.signingInAction")
                        : webT("settings.account.signInAction")}
                    </button>
                  ) : null}
                  {hasLocalOnlyControl && !effectiveSession.localOnly ? (
                    <button
                      type="button"
                      data-account-continue-local=""
                      disabled={busyAction !== null}
                      onClick={() => handleContinueLocalOnly(true)}
                      style={{ ...SECONDARY_BUTTON, ...disabledStyle(busyAction !== null) }}
                    >
                      {webT("settings.account.continueLocalAction")}
                    </button>
                  ) : null}
                </div>
              ) : null}
            </>
          )}

          {effectiveSession.status === "disconnected" && (
            <>
              <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                <div style={text(14, INK, 600)}>{webT("settings.account.disconnectedTitle")}</div>
                <p style={{ ...text(12, MUTED), margin: 0 }}>
                  {effectiveSession.message ?? webT("settings.account.disconnectedDetail")}
                </p>
              </div>

              {effectiveSession.lastKnownProfile ? (
                <div
                  data-account-last-known=""
                  style={{ ...SUBTLE_BOX_STYLE, flexDirection: "row", alignItems: "center", gap: 10 }}
                >
                  <AccountAvatar
                    displayName={effectiveSession.lastKnownProfile.displayName}
                    email={effectiveSession.lastKnownProfile.email}
                    avatarUrl={effectiveSession.lastKnownProfile.avatarUrl}
                    size={34}
                  />
                  <div style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
                    <div style={{ ...text(13, INK, 500), overflowWrap: "anywhere" }}>
                      {effectiveSession.lastKnownProfile.displayName}
                    </div>
                    {effectiveSession.lastKnownProfile.email ? (
                      <div style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>
                        {effectiveSession.lastKnownProfile.email}
                      </div>
                    ) : null}
                  </div>
                </div>
              ) : null}

              {onRetry ? (
                <div style={ACTION_ROW}>
                  <button
                    type="button"
                    data-account-retry=""
                    disabled={busyAction !== null}
                    onClick={handleRetry}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(busyAction !== null) }}
                  >
                    <span style={INLINE_BUTTON_CONTENT}>
                      <RefreshCwIcon size={13} />
                      <span>{webT("settings.account.retryAction")}</span>
                    </span>
                  </button>
                </div>
              ) : null}
            </>
          )}

          {effectiveSession.status === "unavailable" && (
            <>
              <div style={{ display: "flex", alignItems: "flex-start", gap: 12 }}>
                <div aria-hidden="true" style={ICON_CIRCLE_40}>
                  <UserRoundIcon size={18} style={{ color: MUTED }} />
                </div>
                <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
                  <div style={text(14, INK, 600)}>
                    {effectiveSession.localOnly
                      ? webT("settings.account.localOnlyTitle")
                      : webT("settings.account.signedOutTitle")}
                  </div>
                  <p style={{ ...text(12, MUTED), margin: 0 }}>
                    {effectiveSession.localOnly
                      ? webT("settings.account.localOnlyDetail")
                      : (effectiveSession.reason ?? webT("settings.account.unavailableDetail"))}
                  </p>
                </div>
              </div>

              {hasLocalOnlyControl && !effectiveSession.localOnly ? (
                <div style={ACTION_ROW}>
                  <button
                    type="button"
                    data-account-continue-local=""
                    disabled={busyAction !== null}
                    onClick={() => handleContinueLocalOnly(true)}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(busyAction !== null) }}
                  >
                    {webT("settings.account.continueLocalAction")}
                  </button>
                </div>
              ) : null}
            </>
          )}

          {actionError ? (
            <div role="alert" data-account-action-error="" style={ALERT_BOX_STYLE}>
              {actionError}
            </div>
          ) : null}
        </section>

        {/* Card 2: Connected Machines & Devices */}
        <section
          aria-label={webT("settings.account.devicesSectionTitle")}
          data-account-devices-card=""
          style={CARD_STYLE}
        >
          <CardHeader
            title={webT("settings.account.devicesSectionTitle")}
            description={webT("settings.account.devicesSectionSubtitle")}
            action={
              onOpenMachines ? (
                <button
                  type="button"
                  data-account-open-machines=""
                  onClick={onOpenMachines}
                  style={SECONDARY_BUTTON}
                >
                  {webT("settings.account.openMachinesAction")}
                </button>
              ) : undefined
            }
          />

          <div style={{ display: "flex", flexDirection: "column", gap: 12, paddingTop: 2 }}>
            <SettingRow
              label={webT("settings.account.machinesRowTitle")}
              {...(machinesOnlineDescription !== undefined ? { description: machinesOnlineDescription } : {})}
              first
            >
              <span
                data-account-machines-count=""
                style={{
                  ...INLINE_BUTTON_CONTENT,
                  fontVariantNumeric: "tabular-nums",
                  ...text(
                    13,
                    resolvedMachinesCount === null ? MUTED : INK,
                    resolvedMachinesCount === null ? undefined : 500,
                  ),
                }}
              >
                <LaptopIcon size={14} style={{ color: MUTED, flexShrink: 0 }} />
                <span>{machinesSummary}</span>
              </span>
            </SettingRow>

            <SettingRow label={webT("settings.account.phonesRowTitle")}>
              <span
                data-account-phones-count=""
                style={{
                  ...INLINE_BUTTON_CONTENT,
                  fontVariantNumeric: "tabular-nums",
                  ...text(
                    13,
                    resolvedDevicesCount === null ? MUTED : INK,
                    resolvedDevicesCount === null ? undefined : 500,
                  ),
                }}
              >
                <SmartphoneIcon size={14} style={{ color: MUTED, flexShrink: 0 }} />
                <span>{phonesSummary}</span>
              </span>
            </SettingRow>
          </div>
        </section>

        {/* Card 3: Local-Only Mode (shown only when caller/host supports toggling local-only mode) */}
        {hasLocalOnlyControl ? (
          <section
            aria-label={webT("settings.account.localModeSectionTitle")}
            data-account-local-mode-card=""
            style={CARD_STYLE}
          >
            <CardHeader
              title={webT("settings.account.localModeSectionTitle")}
              description={webT("settings.account.localModeSectionSubtitle")}
              action={
                <StatusPill
                  label={webT(isLocalOnly ? "settings.account.localModeActive" : "settings.account.localModeInactive")}
                  tone={isLocalOnly ? "ready" : "muted"}
                  dot={isLocalOnly}
                />
              }
            />

            {showEnableLocalInCard3 || showDisableLocalInCard3 || showSwitchToSignInInCard3 ? (
              <div style={{ ...ACTION_ROW, paddingTop: 10, borderTop: `1px solid ${LINE}` }}>
                {showEnableLocalInCard3 ? (
                  <button
                    type="button"
                    data-account-enable-local=""
                    disabled={busyAction !== null}
                    onClick={() => handleContinueLocalOnly(true)}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(busyAction !== null) }}
                  >
                    {webT("settings.account.continueLocalAction")}
                  </button>
                ) : null}
                {showDisableLocalInCard3 ? (
                  <button
                    type="button"
                    data-account-disable-local=""
                    disabled={busyAction !== null}
                    onClick={() => handleContinueLocalOnly(false)}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(busyAction !== null) }}
                  >
                    {webT("settings.account.turnOffLocalAction")}
                  </button>
                ) : null}
                {showSwitchToSignInInCard3 ? (
                  <button
                    type="button"
                    data-account-switch-sign-in=""
                    disabled={busyAction !== null}
                    onClick={handleStartSignIn}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(busyAction !== null) }}
                  >
                    {webT("settings.account.switchToSignInAction")}
                  </button>
                ) : null}
              </div>
            ) : null}
          </section>
        ) : null}
      </div>
    </div>
  );
}

export { AccountSettingsMain as AccountSettingsPage };
