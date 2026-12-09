import { HostErrorText } from "../i18n/HostErrorText";
// Settings › Account (UX-P10-ACCOUNT): live local machine identity, linked machines & paired devices
// summary from HostClient, live Cloud sign-in via /api/account/* when cloudAuthEnabled is true,
// and full interactive account profile + inline AccountSignInSheet when a session is supplied.
import { useEffect, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import type { FleetMachine } from "@goat2/contracts-rs";
import { confirmDialog } from "@v1/surfaces";
import { AccountMeshJoinPanel } from "../auth/AccountMeshJoinPanel.tsx";
import {
  beginCloudSignIn,
  cancelCloudMeshJoin,
  cancelCloudSignIn,
  isBlockingMeshJoinState,
  refreshCloudAccountStatus,
  signOutCloudAccount,
  submitCloudInviteRedeem,
  toAccountSessionState,
  toEarlyAccessSummary,
  useCloudAccountStore,
} from "../auth/cloudAccountClient.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { machineOnline } from "../fleet/machineState.ts";
import type { FleetFeed } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { PhonesFeed } from "../host/phones.ts";
import type { ConnectionState } from "../host/transport.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { useMachineIdentity } from "../identity/machineIdentity.ts";
import { openIdentityEditor } from "../onboarding/identityEditorStore.ts";
import { INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { LaptopIcon, RefreshCwIcon, ShieldCheckIcon, SmartphoneIcon, UserRoundIcon } from "@v1/solar";
import {
  AccountSignInSheet,
  accountSignInFlowKey,
  formatExpiryDisplay,
  openSafeExternalUrl,
  sanitizeExternalUrl,
  type AccountSignInFlow,
} from "./AccountSignInSheet.tsx";
import {
  EarlyAccessRedeemCard,
  type EarlyAccessRedeemOutcome,
  type EarlyAccessSummary,
} from "./EarlyAccessRedeemCard.tsx";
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

export { accountSignInFlowKey, formatExpiryDisplay, openSafeExternalUrl, sanitizeExternalUrl };
export type { AccountSignInFlow, EarlyAccessRedeemOutcome, EarlyAccessSummary };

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

export type AccountSessionState =
  | { readonly status: "loading" }
  | { readonly status: "signed_out"; readonly localOnly: boolean; readonly error?: string | null }
  | { readonly status: "signing_in"; readonly flow: AccountSignInFlow }
  | { readonly status: "signed_in"; readonly profile: AccountProfile }
  | { readonly status: "disconnected"; readonly lastKnownProfile?: AccountProfile | null; readonly message?: string | null }
  | { readonly status: "unavailable"; readonly localOnly: boolean; readonly reason?: string | null };

export interface AccountSettingsPageProps {
  readonly session?: AccountSessionState | undefined;
  readonly cloudAuthEnabled?: boolean | undefined;
  readonly linkedMachinesCount?: number | null | undefined;
  readonly onlineMachinesCount?: number | null | undefined;
  readonly linkedDevicesCount?: number | null | undefined;
  readonly onStartSignIn?: (() => Promise<AccountSignInFlow | void> | AccountSignInFlow | void) | undefined;
  readonly onCancelSignIn?: (() => Promise<void> | void) | undefined;
  readonly onSignOut?: (() => Promise<void> | void) | undefined;
  readonly onContinueLocalOnly?: ((enabled: boolean) => Promise<void> | void) | undefined;
  readonly onRetry?: (() => Promise<void> | void) | undefined;
  readonly onOpenMachines?: (() => void) | undefined;
  readonly onOpenFleetControlCenter?: (() => void) | undefined;
  readonly onOpenExternalUrl?: ((url: string) => void) | undefined;
  readonly earlyAccess?: EarlyAccessSummary | null | undefined;
  readonly onRedeemEarlyAccessCode?:
    | ((code: string) => Promise<EarlyAccessRedeemOutcome | void> | EarlyAccessRedeemOutcome | void)
    | undefined;
}

type EffectiveAccountState = AccountSessionState | { readonly status: "planned" };
type BusyAction = "sign_in" | "cancel_sign_in" | "sign_out" | "local_only" | "retry" | null;
interface PillMeta {
  readonly tone: PillTone;
  readonly dot: boolean;
  readonly labelKey: WebTranslationKey;
}

const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_FLEET: FleetFeed = { snapshot: null, unavailable: null };
const EMPTY_PHONES: PhonesFeed = { known: false, capacity: null, phones: null, pairings: [], ended: [], unavailable: null };
const INLINE_CONTENT: CSSProperties = { display: "inline-flex", alignItems: "center", gap: 6 };
const ACTION_ROW: CSSProperties = { display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" };
const ROW_BETWEEN: CSSProperties = { display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" };
const DIVIDED_ROW: CSSProperties = { ...ROW_BETWEEN, paddingTop: 12, borderTop: `1px solid ${LINE}` };
const COUNT_ROW: CSSProperties = { ...INLINE_CONTENT, fontVariantNumeric: "tabular-nums", ...text(13, INK, 500) };
const STACK_2: CSSProperties = { display: "flex", flexDirection: "column", gap: 2, minWidth: 0 };
const STACK_4: CSSProperties = { display: "flex", flexDirection: "column", gap: 4, minWidth: 0 };
const STACK_12: CSSProperties = { display: "flex", flexDirection: "column", gap: 12, paddingTop: 4 };
const ICON_CIRCLE_40: CSSProperties = { width: 40, height: 40, borderRadius: "50%", border: "1px solid var(--goat2-border, #ECECEC)", backgroundColor: "var(--goat2-surface-muted, #F3F3F3)", display: "flex", alignItems: "center", justifyContent: "center", flexShrink: 0 };
const ALERT_BOX_STYLE: CSSProperties = { backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", border: "1px solid var(--goat2-danger-border, #F2C9C9)", borderRadius: 8, padding: "8px 12px", ...text(12, "var(--goat2-danger, #D83A3A)") };
const ENTITLEMENT_CHIP_STYLE: CSSProperties = { display: "inline-flex", alignItems: "center", gap: 5, backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)", border: "1px solid var(--goat2-border, #ECECEC)", borderRadius: 999, padding: "2px 9px", ...text(12, INK, 500) };
const MAX_AVATAR_DATA_URL_LENGTH = 262_144;
const RASTER_DATA_IMAGE_RE = /^data:image\/(?:png|jpeg|gif|webp);base64,[A-Za-z0-9+/=]+$/i;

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
    if (enabled) window.localStorage.setItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY, "true");
    else window.localStorage.removeItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY);
  } catch {
    // Ignore storage quota/privacy-mode failures safely.
  }
}

function twoInitials(source: string, splitter: RegExp): string {
  const parts = source.split(splitter).filter((part) => part.length > 0);
  if (parts.length >= 2) {
    const combined = `${Array.from(parts[0] ?? "")[0] ?? ""}${Array.from(parts[parts.length - 1] ?? "")[0] ?? ""}`.toUpperCase();
    if (combined.length > 0) return combined;
  }
  return Array.from(source).slice(0, 2).join("").toUpperCase();
}

export function getAccountInitials(displayName: string, email?: string | null): string {
  const trimmedName = displayName.trim();
  if (trimmedName.length > 0) return twoInitials(trimmedName, /\s+/);
  const trimmedEmail = email?.trim() ?? "";
  if (trimmedEmail.length > 0) return twoInitials(trimmedEmail.split("@")[0] ?? "", /[._+-]+/);
  return "";
}

export function sanitizeAvatarUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  const trimmed = url.trim();
  if (trimmed.length === 0) return null;
  if (trimmed.length <= MAX_AVATAR_DATA_URL_LENGTH && RASTER_DATA_IMAGE_RE.test(trimmed)) return trimmed;
  return sanitizeExternalUrl(trimmed);
}

function isAccountSignInFlow(value: unknown): value is AccountSignInFlow {
  if (typeof value !== "object" || value === null) return false;
  const mode = (value as Record<string, unknown>).mode;
  return mode === "browser" || mode === "device_code";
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
  if (safeAvatarUrl !== null && failedUrl !== safeAvatarUrl) {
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

function AccountNoticeBlock({
  title,
  detail,
  marker,
}: {
  readonly title: string;
  readonly detail: string;
  readonly marker?: "planned" | undefined;
}) {
  return (
    <div
      {...(marker === "planned" ? { "data-account-cloud-planned": "" } : {})}
      style={{ display: "flex", alignItems: "flex-start", gap: 12 }}
    >
      <div aria-hidden="true" style={ICON_CIRCLE_40}>
        <UserRoundIcon size={18} style={{ color: MUTED }} />
      </div>
      <div style={STACK_4}>
        <div style={text(14, INK, 600)}>{title}</div>
        <p style={{ ...text(12, MUTED), margin: 0 }}>{detail}</p>
      </div>
    </div>
  );
}

function machineStatusPillMeta(
  hasClient: boolean,
  connection: ConnectionState | null,
  localMachine: FleetMachine | null,
): PillMeta {
  if (!hasClient) return { tone: "muted", dot: false, labelKey: "settings.account.machineStatusLocalMode" };
  if (connection === "connecting") return { tone: "warn", dot: true, labelKey: "settings.account.machineStatusConnecting" };
  if (connection === "closed") return { tone: "muted", dot: true, labelKey: "settings.account.machineStatusDisconnected" };
  if (localMachine?.status.state === "blocked") {
    return { tone: "warn", dot: true, labelKey: "settings.account.machineStatusNeedsAttention" };
  }
  if (localMachine?.status.state === "update_needed") {
    return { tone: "warn", dot: true, labelKey: "settings.account.machineStatusUpdateAvailable" };
  }
  return { tone: "ready", dot: true, labelKey: "settings.account.machineStatusConnected" };
}

function statusPillMeta(session: EffectiveAccountState): PillMeta {
  switch (session.status) {
    case "planned":
      return { tone: "muted", dot: false, labelKey: "settings.account.plannedBadge" };
    case "signed_in":
      return { tone: "ready", dot: true, labelKey: "settings.account.signedInBadge" };
    case "signing_in":
      return { tone: "info", dot: true, labelKey: "settings.account.signingInBadge" };
    case "loading":
      return { tone: "info", dot: true, labelKey: "settings.account.loadingBadge" };
    case "disconnected":
      return { tone: "warn", dot: true, labelKey: "settings.account.disconnectedBadge" };
    case "signed_out":
      return {
        tone: "muted",
        dot: true,
        labelKey: session.localOnly ? "settings.account.localOnlyBadge" : "settings.account.signedOutBadge",
      };
    case "unavailable":
      return {
        tone: "muted",
        dot: true,
        labelKey: session.localOnly ? "settings.account.localOnlyBadge" : "settings.account.unavailableBadge",
      };
  }
}

export function AccountSettingsMain({
  session,
  cloudAuthEnabled = false,
  linkedMachinesCount,
  onlineMachinesCount,
  linkedDevicesCount,
  onStartSignIn,
  onCancelSignIn,
  onSignOut,
  onContinueLocalOnly,
  onRetry,
  onOpenMachines,
  onOpenFleetControlCenter,
  onOpenExternalUrl,
  earlyAccess,
  onRedeemEarlyAccessCode,
}: AccountSettingsPageProps) {
  const webT = useWebT();
  const client = useOptionalHostClient();
  const useLiveCloudAccount = cloudAuthEnabled && session === undefined;
  const cloudAccount = useCloudAccountStore(useLiveCloudAccount);
  const { state: machineIdentity } = useMachineIdentity();
  const ownerIdentity =
    machineIdentity.status === "ready" && machineIdentity.identity.machineName != null ? machineIdentity.identity : null;

  const [fleetFeed, setFleetFeed] = useState<FleetFeed>(EMPTY_FLEET);
  const [phonesFeed, setPhonesFeed] = useState<PhonesFeed>(EMPTY_PHONES);
  const [busyAction, setBusyAction] = useState<BusyAction>(null);
  const [scopedActionError, setScopedActionError] = useState<{ readonly scope: string; readonly message: string } | null>(null);
  const [scopedInlineFlow, setScopedInlineFlow] = useState<{ readonly scope: string; readonly flow: AccountSignInFlow } | null>(null);
  const mountedRef = useRef(true);

  const connection = useSyncExternalStore(
    client ? client.subscribe : NOOP_SUBSCRIBE,
    () => client?.getSnapshot().connection ?? null,
    () => null,
  );

  const needPhonesFeed = linkedDevicesCount === undefined;

  // oxlint-disable-next-line goat/react-effect-budget -- subscribe to live HostClient fleet and paired-phone feeds
  useEffect(() => {
    mountedRef.current = true;
    const stopFleet = client ? client.watchFleet(setFleetFeed) : undefined;
    const stopPhones = client && needPhonesFeed ? client.watchPhones(setPhonesFeed) : undefined;
    return () => {
      mountedRef.current = false;
      stopFleet?.();
      stopPhones?.();
    };
  }, [client, needPhonesFeed]);

  const liveCloudSession = useLiveCloudAccount ? toAccountSessionState(cloudAccount) : undefined;
  const resolvedEarlyAccess =
    earlyAccess !== undefined
      ? earlyAccess
      : useLiveCloudAccount
        ? toEarlyAccessSummary(cloudAccount.data?.earlyAccess ?? null)
        : undefined;
  const effectiveOnStartSignIn =
    onStartSignIn ?? (useLiveCloudAccount ? () => beginCloudSignIn("google") : undefined);
  const effectiveOnCancelSignIn = onCancelSignIn ?? (useLiveCloudAccount ? () => cancelCloudSignIn() : undefined);
  const effectiveOnSignOut =
    onSignOut ??
    (useLiveCloudAccount
      ? async () => {
          await signOutCloudAccount();
        }
      : undefined);
  const effectiveOnRetry =
    onRetry ??
    (useLiveCloudAccount
      ? async () => {
          await refreshCloudAccountStatus();
        }
      : undefined);
  const effectiveOnRedeemEarlyAccessCode =
    onRedeemEarlyAccessCode ?? (useLiveCloudAccount ? (code: string) => submitCloudInviteRedeem(code) : undefined);

  const hasLocalOnlyControl = onContinueLocalOnly !== undefined;
  const baseSession: EffectiveAccountState =
    session !== undefined
      ? session
      : liveCloudSession !== undefined
        ? liveCloudSession
        : client !== null && connection === "connecting"
          ? { status: "loading" }
          : client !== null && connection === "closed"
            ? { status: "disconnected" }
            : cloudAuthEnabled
              ? { status: "signed_out", localOnly: hasLocalOnlyControl && readLocalOnlyPreference() }
              : { status: "planned" };

  const baseScope =
    baseSession.status === "signing_in"
      ? `signing_in:${accountSignInFlowKey(baseSession.flow)}`
      : baseSession.status === "signed_in"
        ? `signed_in:${baseSession.profile.accountId}`
        : baseSession.status === "signed_out"
          ? `signed_out:${baseSession.localOnly ? "local" : "default"}`
          : baseSession.status === "unavailable"
            ? `unavailable:${baseSession.localOnly ? "local" : "default"}`
            : baseSession.status;

  const inlineFlow = baseSession.status === "signed_out" && scopedInlineFlow?.scope === baseScope ? scopedInlineFlow.flow : null;
  const effectiveSession: EffectiveAccountState = inlineFlow !== null ? { status: "signing_in", flow: inlineFlow } : baseSession;
  const sessionScope =
    effectiveSession.status === "signing_in" ? `signing_in:${accountSignInFlowKey(effectiveSession.flow)}` : baseScope;
  const actionError = scopedActionError?.scope === sessionScope ? scopedActionError.message : null;

  const localMachine = findLocalFleetMachine(fleetFeed.snapshot);
  const localMachineName = localMachine?.status.machine.name.trim() ?? "";
  const localMachineVersion = localMachine?.status.version?.trim() ?? "";
  const machineDisplayName =
    localMachineName.length > 0
      ? localMachineName
      : client !== null
        ? webT("settings.account.localHostFallback")
        : webT("settings.account.machineStatusLocalMode");

  const resolvedMachinesCount: number | null =
    linkedMachinesCount !== undefined ? linkedMachinesCount : fleetFeed.snapshot !== null ? fleetFeed.snapshot.machines.length : null;
  const resolvedOnlineMachinesCount: number | null =
    onlineMachinesCount !== undefined
      ? onlineMachinesCount
      : fleetFeed.snapshot !== null
        ? fleetFeed.snapshot.machines.filter((machine) => machineOnline(machine.status)).length
        : null;
  const resolvedDevicesCount: number | null =
    linkedDevicesCount !== undefined ? linkedDevicesCount : phonesFeed.phones !== null ? phonesFeed.phones.length : null;
  const isLocalOnly =
    effectiveSession.status === "signed_out" || effectiveSession.status === "unavailable" ? effectiveSession.localOnly : false;

  const runAction = async (kind: Exclude<BusyAction, null>, task: () => Promise<void> | void) => {
    if (busyAction !== null) return;
    const scopeAtStart = sessionScope;
    setBusyAction(kind);
    setScopedActionError(null);
    await (async () => {
      try {
        await task();
      } catch (error) {
        if (!mountedRef.current) return;
        const message =
          error instanceof Error && error.message.trim().length > 0
            ? error.message
            : webT("settings.account.actionErrorFallback");
        setScopedActionError({ scope: scopeAtStart, message });
      }
    })().finally(() => { if (mountedRef.current) setBusyAction(null); });
  };

  const handleStartSignIn = () => {
    if (!effectiveOnStartSignIn) return;
    const scopeAtStart = baseScope;
    void runAction("sign_in", async () => {
      const flow = await effectiveOnStartSignIn();
      writeLocalOnlyPreference(false);
      if (mountedRef.current && isAccountSignInFlow(flow)) setScopedInlineFlow({ scope: scopeAtStart, flow });
    });
  };
  const handleCancelSignIn = () => {
    void runAction("cancel_sign_in", async () => {
      await effectiveOnCancelSignIn?.();
      if (mountedRef.current) setScopedInlineFlow(null);
    });
  };
  const handleSignOut = (displayName: string) => {
    if (!effectiveOnSignOut || busyAction !== null) return;
    void runAction("sign_out", async () => {
      const confirmed = await confirmDialog(webT("settings.account.signOutConfirm", { name: displayName }), {
        variant: "destructive",
      });
      if (!confirmed || !mountedRef.current) return;
      await effectiveOnSignOut();
    });
  };
  const handleRetry = () => {
    if (effectiveOnRetry) void runAction("retry", effectiveOnRetry);
  };
  const handleContinueLocalOnly = (enabled: boolean) => {
    if (!hasLocalOnlyControl) return;
    void runAction("local_only", async () => {
      await onContinueLocalOnly?.(enabled);
      writeLocalOnlyPreference(enabled);
    });
  };

  const machinePill = machineStatusPillMeta(client !== null, connection, localMachine);
  const pill = statusPillMeta(effectiveSession);
  const machinesStatusText =
    linkedMachinesCount === null || client === null
      ? webT("settings.account.noHostConnected")
      : fleetFeed.unavailable !== null
        ? fleetFeed.unavailable
        : connection === "closed"
          ? webT("settings.account.noHostConnected")
          : webT("settings.account.checkingStatus");
  const machinesOnlineDescription =
    resolvedMachinesCount !== null && resolvedOnlineMachinesCount !== null
      ? webT("settings.account.machinesOnlineDetail", { online: resolvedOnlineMachinesCount })
      : undefined;
  const phonesStatusText =
    linkedDevicesCount === null || client === null
      ? webT("settings.account.noHostConnected")
      : !phonesFeed.known
        ? connection === "closed"
          ? webT("settings.account.noHostConnected")
          : webT("settings.account.checkingStatus")
        : phonesFeed.unavailable !== null
          ? phonesFeed.unavailable
          : phonesFeed.capacity === null
            ? webT("settings.account.phonesUnavailable")
            : webT("settings.account.checkingStatus");

  const showEnableLocalInCard3 =
    hasLocalOnlyControl && !isLocalOnly && (effectiveSession.status === "signed_out" || effectiveSession.status === "unavailable");
  const showDisableLocalInCard3 = hasLocalOnlyControl && isLocalOnly;
  const showSwitchToSignInInCard3 = isLocalOnly && effectiveOnStartSignIn !== undefined;
  const accountSectionTitle =
    session === undefined && liveCloudSession === undefined
      ? webT("settings.account.cloudSignInSection")
      : webT("settings.account.profileSection");

  return (
    <div data-settings-page="account" style={PAGE_SHELL}>
      <div style={PAGE_COLUMN}>
        <header style={ROW_BETWEEN}>
          <div style={STACK_4}>
            <h1 style={{ ...text(20, INK, 600), margin: 0 }}>{webT("settings.account.title")}</h1>
            <p style={{ ...text(13, MUTED), margin: 0 }}>{webT("settings.account.subtitle")}</p>
          </div>
          {onOpenFleetControlCenter ? (
            <button
              type="button"
              data-settings-open-fleet-control-center=""
              onClick={onOpenFleetControlCenter}
              style={SECONDARY_BUTTON}
            >
              {webT("fleet.openControlCenter")}
            </button>
          ) : null}
        </header>

        {/* Card 1: This machine — live local machine identity, linked machines & paired devices */}
        <section aria-label={webT("settings.account.thisMachineSection")} data-account-machine-card="" style={CARD_STYLE}>
          <CardHeader
            title={webT("settings.account.thisMachineSection")}
            action={
              <span data-account-machine-status="">
                <StatusPill label={webT(machinePill.labelKey)} tone={machinePill.tone} dot={machinePill.dot} />
              </span>
            }
          />

          <div style={{ display: "flex", alignItems: "center", gap: 12, minWidth: 0 }}>
            <div aria-hidden="true" style={ICON_CIRCLE_40}>
              <LaptopIcon size={18} style={{ color: MUTED }} />
            </div>
            <div style={STACK_2}>
              <div data-account-machine-name="" style={{ ...text(15, INK, 600), overflowWrap: "anywhere" }}>
                {machineDisplayName}
              </div>
              {localMachineVersion.length > 0 ? (
                <div data-account-machine-version="" style={text(12, MUTED)}>
                  {webT("settings.account.machineVersion", { version: localMachineVersion })}
                </div>
              ) : null}
            </div>
          </div>

          <div style={STACK_12}>
            {ownerIdentity !== null ? (
              <div data-account-owner-row="" style={DIVIDED_ROW}>
                <div style={{ ...STACK_2, flex: "1 1 220px" }}>
                  <div data-account-owner-name="" style={COUNT_ROW}>
                    <span>
                      {ownerIdentity.ownerName
                        ? webT("settings.account.ownerRow", { name: ownerIdentity.ownerName })
                        : webT("settings.account.ownerUnset")}
                    </span>
                  </div>
                  <div style={text(12, MUTED)}>
                    {webT("settings.account.ownerDetail", {
                      machine: ownerIdentity.machineName ?? "",
                      status:
                        ownerIdentity.account === "anonymous"
                          ? webT("rail.account.noAccountTailscale")
                          : webT("rail.account.accountLinked"),
                    })}
                  </div>
                </div>
                <button type="button" data-account-edit-names="" onClick={openIdentityEditor} style={SECONDARY_BUTTON}>
                  {webT("settings.account.editNames")}
                </button>
              </div>
            ) : null}
            <div data-account-fleet-row="" style={DIVIDED_ROW}>
              <div style={{ ...STACK_2, flex: "1 1 240px" }}>
                <div style={{ display: "flex", alignItems: "center", flexWrap: "wrap", gap: 12 }}>
                  <div data-account-machines-count="" style={COUNT_ROW}>
                    <LaptopIcon size={14} style={{ color: MUTED, flexShrink: 0 }} />
                    <span>
                      {resolvedMachinesCount !== null
                        ? webT("settings.account.linkedMachinesCount", { count: resolvedMachinesCount })
                        : webT("settings.account.machinesRowTitle")}
                    </span>
                    {resolvedMachinesCount === null ? <span style={text(12, MUTED)}>{machinesStatusText}</span> : null}
                  </div>
                  <div data-account-phones-count="" style={COUNT_ROW}>
                    <SmartphoneIcon size={14} style={{ color: MUTED, flexShrink: 0 }} />
                    <span>
                      {resolvedDevicesCount !== null
                        ? webT("settings.account.pairedDevicesCount", { count: resolvedDevicesCount })
                        : webT("settings.account.pairedDevicesRowTitle")}
                    </span>
                    {resolvedDevicesCount === null ? <span style={text(12, MUTED)}>{phonesStatusText}</span> : null}
                  </div>
                </div>
                <div style={text(12, MUTED)}>
                  {machinesOnlineDescription !== undefined
                    ? `${machinesOnlineDescription} · ${webT("settings.account.fleetSummaryRow")}`
                    : webT("settings.account.fleetSummaryRow")}
                </div>
              </div>
              {onOpenMachines || onOpenFleetControlCenter ? (
                <button
                  type="button"
                  data-account-open-machines=""
                  onClick={onOpenMachines ?? onOpenFleetControlCenter}
                  style={SECONDARY_BUTTON}
                >
                  {webT("settings.account.openFleetLink")}
                </button>
              ) : null}
            </div>
          </div>
        </section>

        {/* Card 2: Cloud sign-in / Account status */}
        <section aria-label={accountSectionTitle} data-account-profile-card="" style={CARD_STYLE}>
          <CardHeader
            title={accountSectionTitle}
            action={<StatusPill label={webT(pill.labelKey)} tone={pill.tone} dot={pill.dot} />}
          />

          {effectiveSession.status === "planned" && (
            <AccountNoticeBlock
              marker="planned"
              title={webT("settings.account.cloudPlannedTitle")}
              detail={webT("settings.account.cloudPlannedDetail")}
            />
          )}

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
                  <div style={STACK_2}>
                    <div style={{ ...text(15, INK, 600), overflowWrap: "anywhere" }}>{effectiveSession.profile.displayName}</div>
                    {effectiveSession.profile.email ? (
                      <div style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>{effectiveSession.profile.email}</div>
                    ) : null}
                  </div>
                </div>
                {effectiveOnSignOut ? (
                  <button
                    type="button"
                    data-account-sign-out=""
                    disabled={busyAction !== null}
                    onClick={() => handleSignOut(effectiveSession.profile.displayName)}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(busyAction !== null) }}
                  >
                    {busyAction === "sign_out" ? webT("settings.account.signingOutAction") : webT("settings.account.signOutAction")}
                  </button>
                ) : null}
              </div>

              <div style={STACK_12}>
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
                {effectiveSession.profile.plan?.entitlements && effectiveSession.profile.plan.entitlements.length > 0 ? (
                  <SettingRow label={webT("settings.account.entitlementsLabel")}>
                    <div data-account-entitlements="" style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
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

          {effectiveSession.status === "signing_in" && (
            <AccountSignInSheet
              flow={effectiveSession.flow}
              busy={busyAction !== null}
              error={actionError}
              onCancel={effectiveOnCancelSignIn !== undefined || inlineFlow !== null ? handleCancelSignIn : undefined}
              onOpenExternalUrl={onOpenExternalUrl}
            />
          )}

          {effectiveSession.status === "signed_out" && (
            <>
              <AccountNoticeBlock
                title={webT(effectiveSession.localOnly ? "settings.account.localOnlyTitle" : "settings.account.signedOutTitle")}
                detail={webT(effectiveSession.localOnly ? "settings.account.localOnlyDetail" : "settings.account.signedOutDetail")}
              />
              {effectiveSession.error ? (
                <div role="alert" data-account-session-error="" style={ALERT_BOX_STYLE}>
                  <HostErrorText message={effectiveSession.error} />
                </div>
              ) : null}
              {effectiveOnStartSignIn || (hasLocalOnlyControl && !effectiveSession.localOnly) ? (
                <div style={ACTION_ROW}>
                  {effectiveOnStartSignIn ? (
                    <button
                      type="button"
                      data-account-sign-in=""
                      disabled={busyAction !== null}
                      onClick={handleStartSignIn}
                      style={{ ...PRIMARY_BUTTON, ...disabledStyle(busyAction !== null) }}
                    >
                      {busyAction === "sign_in" ? webT("settings.account.signingInAction") : webT("settings.account.signInAction")}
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
              <div style={STACK_4}>
                <div style={text(14, INK, 600)}>{webT("settings.account.disconnectedTitle")}</div>
                <p style={{ ...text(12, MUTED), margin: 0 }}>
                  {effectiveSession.message ?? webT("settings.account.disconnectedDetail")}
                </p>
              </div>
              {effectiveSession.lastKnownProfile ? (
                <div data-account-last-known="" style={{ ...SUBTLE_BOX_STYLE, flexDirection: "row", alignItems: "center", gap: 10 }}>
                  <AccountAvatar
                    displayName={effectiveSession.lastKnownProfile.displayName}
                    email={effectiveSession.lastKnownProfile.email}
                    avatarUrl={effectiveSession.lastKnownProfile.avatarUrl}
                    size={34}
                  />
                  <div style={STACK_2}>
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
              {effectiveOnRetry ? (
                <div style={ACTION_ROW}>
                  <button
                    type="button"
                    data-account-retry=""
                    disabled={busyAction !== null}
                    onClick={handleRetry}
                    style={{ ...SECONDARY_BUTTON, ...disabledStyle(busyAction !== null) }}
                  >
                    <span style={INLINE_CONTENT}>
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
              <AccountNoticeBlock
                title={webT(effectiveSession.localOnly ? "settings.account.localOnlyTitle" : "settings.account.signedOutTitle")}
                detail={
                  effectiveSession.localOnly
                    ? webT("settings.account.localOnlyDetail")
                    : (effectiveSession.reason ?? webT("settings.account.unavailableDetail"))
                }
              />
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

          {useLiveCloudAccount &&
          cloudAccount.data?.meshJoin &&
          isBlockingMeshJoinState(cloudAccount.data.meshJoin.state) ? (
            <AccountMeshJoinPanel
              meshJoin={cloudAccount.data.meshJoin}
              busy={cloudAccount.busyAction !== null}
              onRetryStatus={() => void refreshCloudAccountStatus({ silent: false })}
              onRetrySignIn={(provider) => void beginCloudSignIn(provider)}
              onCancel={() => void cancelCloudMeshJoin()}
            />
          ) : null}

          {actionError && effectiveSession.status !== "signing_in" ? (
            <div role="alert" data-account-action-error="" style={ALERT_BOX_STYLE}>
              <HostErrorText message={actionError} />
            </div>
          ) : null}
        </section>

        {(resolvedEarlyAccess !== undefined || effectiveOnRedeemEarlyAccessCode !== undefined) &&
        (!useLiveCloudAccount || effectiveSession.status === "signed_in") ? (
          <EarlyAccessRedeemCard
            key={effectiveSession.status === "signed_in" ? effectiveSession.profile.accountId : "anon"}
            earlyAccess={resolvedEarlyAccess}
            onRedeemCode={effectiveOnRedeemEarlyAccessCode}
          />
        ) : null}

        {/* Card 3: Local-Only Mode (shown only when caller/host supports toggling local-only mode) */}
        {hasLocalOnlyControl ? (
          <section aria-label={webT("settings.account.localModeSectionTitle")} data-account-local-mode-card="" style={CARD_STYLE}>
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
