// Settings › Account (UX-P10-ACCOUNT): live local machine identity, linked machines & paired devices
// summary from HostClient, live Cloud sign-in via /api/account/* when cloudAuthEnabled is true,
// and full Account Management (profile, sign-out, mesh unbind, Danger Zone & Delete Account flow).
import { useEffect, useRef, useState, useSyncExternalStore, type CSSProperties } from "react";
import { useShallow } from "zustand/react/shallow";
import type { FleetMachine } from "@goat2/contracts-rs";
import { confirmDialog } from "../surfaces.ts";
import { LaptopIcon, SmartphoneIcon } from "../solarEntry.ts";
import { AccountMeshJoinPanel } from "../auth/AccountMeshJoinPanel.tsx";
import { FleetResetDialog } from "../auth/FleetResetDialog.tsx";
import { FleetResetDisplacedBanner } from "../auth/FleetResetDisplacedBanner.tsx";
import {
  cancelCloudMeshJoin,
  cancelCloudSignIn,
  isBlockingMeshJoinState,
  refreshCloudAccountStatus,
  refreshCloudMeshJoinQr,
  signOutCloudAccount,
  submitCloudInviteRedeem,
  toAccountSessionState,
  toEarlyAccessSummary,
  useCloudAccountStore,
  type CloudAuthProvider,
} from "../auth/cloudAccountClient.ts";
import {
  clearCloudAccountDeletedNotice,
  deleteCloudAccount,
  unbindCloudAccountMesh,
  useCloudAccountManageStore,
  type CloudAccountDeleteResult,
  type DeleteAccountStep,
} from "../auth/cloudAccountManage.ts";
import { reopenSignInPageFromTap, startSignInFromTap } from "../auth/signInTab.ts";
import { useHubOwner } from "../fleet/hubOwner.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { machineOnline } from "../fleet/machineState.ts";
import { signOutHostedAuth, startHostedProviderSignIn, useHostedAuthStore } from "../hosted/hostedAuth.ts";
import { isHostedBrowserOrigin } from "../hosted/hostedRuntime.ts";
import type { FleetFeed } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { PhonesFeed } from "../host/phones.ts";
import type { ConnectionState } from "../host/transport.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { useMachineIdentity } from "../identity/machineIdentity.ts";
import { openIdentityEditor } from "../onboarding/identityEditorStore.ts";
import { INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { AccountDangerZoneCard } from "./AccountDangerZoneCard.tsx";
import { AccountDeletionDialog } from "./AccountDeletionDialog.tsx";
import { AccountDeletionPendingCard } from "./AccountDeletionPendingCard.tsx";
import { AccountRecoverySection } from "./AccountRecoverySection.tsx";
import { LastApproverSignOutDialog } from "./LastApproverSignOutDialog.tsx";
import { ReplaceComputerWizardModal } from "./ReplaceComputerWizardModal.tsx";
import { needsSignOutWarning, signOutRisk, type FleetView } from "./replaceGuide.ts";
import { useReplaceWizard } from "./useReplaceWizard.ts";
import { ActiveWebSessionsCard } from "./ActiveWebSessionsCard.tsx";
import {
  AccountProfileCard,
  getAccountInitials,
  maskAccountId,
  sanitizeAvatarUrl,
  type AccountPlanSummary,
  type AccountProfile,
  type AccountSessionState,
  type EffectiveAccountState,
} from "./AccountProfileCard.tsx";
import {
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
  PAGE_COLUMN,
  PAGE_SHELL,
  SECONDARY_BUTTON,
  StatusPill,
  disabledStyle,
  type PillTone,
} from "./projects/styles.tsx";

export {
  accountSignInFlowKey,
  formatExpiryDisplay,
  getAccountInitials,
  maskAccountId,
  openSafeExternalUrl,
  sanitizeAvatarUrl,
  sanitizeExternalUrl,
};
export type {
  AccountPlanSummary,
  AccountProfile,
  AccountSessionState,
  AccountSignInFlow,
  DeleteAccountStep,
  EarlyAccessRedeemOutcome,
  EarlyAccessSummary,
};

export const SETTINGS_ACCOUNT_PATH = "/settings/account";
export const ACCOUNT_LOCAL_ONLY_STORAGE_KEY = "goat2:account-local-only";

export interface AccountSettingsPageProps {
  readonly session?: AccountSessionState | undefined;
  readonly cloudAuthEnabled?: boolean | undefined;
  readonly linkedMachinesCount?: number | null | undefined;
  readonly onlineMachinesCount?: number | null | undefined;
  readonly linkedDevicesCount?: number | null | undefined;
  readonly meshBound?: boolean | undefined;
  readonly deletionPending?: boolean | undefined;
  readonly pendingDeletionAccountId?: string | null | undefined;
  readonly pendingDeletionEmail?: string | null | undefined;
  readonly deletionHold?: boolean | undefined;
  readonly activeRunsCount?: number | null | undefined;
  readonly onStartSignIn?: (() => Promise<AccountSignInFlow | void> | AccountSignInFlow | void) | undefined;
  readonly onCancelSignIn?: (() => Promise<void> | void) | undefined;
  readonly onSignOut?: (() => Promise<void> | void) | undefined;
  readonly onUnbindMesh?: (() => Promise<void> | void) | undefined;
  readonly onDeleteAccount?: (
    input: { readonly confirmPhrase: string; readonly confirmEmail?: string | null },
  ) => Promise<CloudAccountDeleteResult | void> | CloudAccountDeleteResult | void;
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

type BusyAction = "sign_in" | "cancel_sign_in" | "sign_out" | "local_only" | "retry" | null;
interface PillMeta {
  readonly tone: PillTone;
  readonly dot: boolean;
  readonly labelKey: WebTranslationKey;
}

const NOOP_SUBSCRIBE = () => () => {};
/** A live sign-in that could not start: the account store already shows the host's reason on the session. */
class SignInStartReported extends Error {}
const EMPTY_FLEET: FleetFeed = { snapshot: null, unavailable: null };
const EMPTY_PHONES: PhonesFeed = { known: false, capacity: null, phones: null, pairings: [], ended: [], endedInvites: [], connection: 0, machineCheck: null, unavailable: null };
const INLINE_CONTENT: CSSProperties = { display: "inline-flex", alignItems: "center", gap: 6 };
const ACTION_ROW: CSSProperties = { display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" };
const ROW_BETWEEN: CSSProperties = { display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" };
const DIVIDED_ROW: CSSProperties = { ...ROW_BETWEEN, paddingTop: 12, borderTop: `1px solid ${LINE}` };
const COUNT_ROW: CSSProperties = { ...INLINE_CONTENT, fontVariantNumeric: "tabular-nums", ...text(13, INK, 500) };
const STACK_2: CSSProperties = { display: "flex", flexDirection: "column", gap: 2, minWidth: 0 };
const STACK_4: CSSProperties = { display: "flex", flexDirection: "column", gap: 4, minWidth: 0 };
const STACK_12: CSSProperties = { display: "flex", flexDirection: "column", gap: 12, paddingTop: 4 };
const ICON_CIRCLE_40: CSSProperties = {
  width: 40,
  height: 40,
  borderRadius: "50%",
  border: "1px solid var(--goat2-border)",
  backgroundColor: "var(--goat2-surface-muted)",
  display: "flex",
  alignItems: "center",
  justifyContent: "center",
  flexShrink: 0,
};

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

function isAccountSignInFlow(value: unknown): value is AccountSignInFlow {
  if (typeof value !== "object" || value === null) return false;
  const mode = (value as Record<string, unknown>).mode;
  return mode === "browser" || mode === "device_code";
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

export function AccountSettingsMain({
  session,
  cloudAuthEnabled = false,
  linkedMachinesCount,
  onlineMachinesCount,
  linkedDevicesCount,
  meshBound,
  deletionPending,
  pendingDeletionAccountId,
  pendingDeletionEmail,
  deletionHold,
  activeRunsCount,
  onStartSignIn,
  onCancelSignIn,
  onSignOut,
  onUnbindMesh,
  onDeleteAccount,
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
  const hostedOrigin = isHostedBrowserOrigin();
  const useHostedAccount = hostedOrigin && session === undefined;
  const useLiveCloudAccount = cloudAuthEnabled && session === undefined && !hostedOrigin;
  const hostedAuth = useHostedAuthStore(useShallow((snapshot) => ({ status: snapshot.status, session: snapshot.session, error: snapshot.error })));
  const cloudAccount = useCloudAccountStore(useLiveCloudAccount);
  const manageState = useCloudAccountManageStore(useShallow((snapshot) => ({
    busyAction: snapshot.busyAction,
    inFlightDeletion: snapshot.inFlightDeletion,
    deletedNotice: snapshot.deletedNotice,
    lastDeleteSteps: snapshot.lastDeleteSteps,
    lastDeleteError: snapshot.lastDeleteError,
    lastUnbindError: snapshot.lastUnbindError,
  })));
  const { state: machineIdentity } = useMachineIdentity();
  const ownerIdentity =
    machineIdentity.status === "ready" && machineIdentity.identity.machineName != null ? machineIdentity.identity : null;

  const [fleetFeed, setFleetFeed] = useState<FleetFeed>(EMPTY_FLEET);
  const [phonesFeed, setPhonesFeed] = useState<PhonesFeed>(EMPTY_PHONES);
  const [busyAction, setBusyAction] = useState<BusyAction>(null);
  const [scopedActionError, setScopedActionError] = useState<{ readonly scope: string; readonly message: string } | null>(null);
  const [scopedInlineFlow, setScopedInlineFlow] = useState<{ readonly scope: string; readonly flow: AccountSignInFlow } | null>(null);
  // The browser (or the desktop app's opener) did not open the sign-in page; the code sheet says so. Each sign-in
  // start or reopen tap owns a fresh token, and only the latest tap's answer may raise the notice: a slow refusal
  // from an earlier tap cannot bring it back after a later tap opened the page.
  const [signInTab, setSignInTab] = useState<{ readonly attempt: symbol | null; readonly blocked: boolean }>({
    attempt: null,
    blocked: false,
  });
  const signInTabBlocked = signInTab.blocked;
  const [deleteDialogOpen, setDeleteDialogOpen] = useState(false);
  const [signOutGuardOpen, setSignOutGuardOpen] = useState(false);
  const hubOwner = useHubOwner(client);
  const [localDeleteBusy, setLocalDeleteBusy] = useState(false);
  const [localDeleteError, setLocalDeleteError] = useState<string | null>(null);
  const [localUnbindBusy, setLocalUnbindBusy] = useState(false);
  const [localUnbindError, setLocalUnbindError] = useState<string | null>(null);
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
  const hostedSessionState: AccountSessionState | undefined = useHostedAccount
    ? hostedAuth.status === "loading" || hostedAuth.status === "idle"
      ? { status: "loading" }
      : hostedAuth.status === "authenticated" && hostedAuth.session !== null
        ? {
            status: "signed_in",
            profile: {
              accountId: hostedAuth.session.account.accountId,
              displayName: hostedAuth.session.account.name || hostedAuth.session.account.email,
              email: hostedAuth.session.account.email || null,
              plan: { name: hostedAuth.session.account.tier },
            },
          }
        : { status: "signed_out", localOnly: false, error: hostedAuth.error }
    : undefined;
  const resolvedEarlyAccess =
    earlyAccess !== undefined
      ? earlyAccess
      : useLiveCloudAccount
        ? toEarlyAccessSummary(cloudAccount.data?.earlyAccess ?? null)
        : undefined;
  const resolvedMeshBound =
    meshBound ??
    (useHostedAccount
      ? hostedAuth.status === "authenticated" && (hostedAuth.session?.hosts.length ?? 0) > 0
      : useLiveCloudAccount
        ? cloudAccount.data?.meshBound === true
        : false);
  const resolvedDeletionPending =
    deletionPending ?? (useLiveCloudAccount ? cloudAccount.data?.deletionPending === true : false);
  const resolvedPendingAccountId =
    pendingDeletionAccountId !== undefined
      ? pendingDeletionAccountId
      : useLiveCloudAccount
        ? (cloudAccount.data?.pendingDeletionAccountId ?? null)
        : null;
  const resolvedPendingEmail =
    pendingDeletionEmail !== undefined
      ? pendingDeletionEmail
      : useLiveCloudAccount
        ? (cloudAccount.data?.pendingDeletionEmail ?? null)
        : null;
  const resolvedDeletionHold = deletionHold ?? (useLiveCloudAccount ? cloudAccount.data?.deletionHold === true : false);
  const resolvedActiveRunsCount =
    activeRunsCount !== undefined
      ? activeRunsCount
      : useLiveCloudAccount
        ? (cloudAccount.data?.activeRunsCount ?? null)
        : null;

  // Same path as the sign-in gate: a plain browser's tab is reserved inside the tap (phones drop a later window.open),
  // the desktop app opens the system browser; the account store's pending login then draws the code sheet and its
  // Open sign-in page button. Call from the tap itself.
  const startLiveSignIn = async (provider: CloudAuthProvider) => {
    const attempt = Symbol("sign-in-open");
    setSignInTab({ attempt, blocked: false });
    const started = await startSignInFromTap(provider, onOpenExternalUrl);
    if (started === "unavailable") throw new Error(webT("authGate.signInUnavailable"));
    if (started === "failed") throw new SignInStartReported();
    if (started === "blocked") setSignInTab((prev) => (prev.attempt === attempt ? { attempt, blocked: true } : prev));
  };
  // The code sheet's Open sign-in page button: the blocked notice clears on the tap and comes back only when the
  // browser or the OS refused this retry too. Call from the tap itself (a plain browser reserves the tab in it).
  const reopenLiveSignInPage = (url: string) => {
    const attempt = Symbol("sign-in-open");
    setSignInTab({ attempt, blocked: false });
    void reopenSignInPageFromTap(url, onOpenExternalUrl).then((opened) => {
      if (!opened) setSignInTab((prev) => (prev.attempt === attempt ? { attempt, blocked: true } : prev));
    });
  };
  const effectiveOnStartSignIn =
    onStartSignIn ??
    (useHostedAccount
      ? () => {
          startHostedProviderSignIn("google");
        }
      : useLiveCloudAccount
        ? () => startLiveSignIn("google")
        : undefined);
  const effectiveOnCancelSignIn = onCancelSignIn ?? (useLiveCloudAccount ? () => cancelCloudSignIn() : undefined);
  const effectiveOnSignOut =
    onSignOut ??
    (useHostedAccount && hostedAuth.status === "authenticated"
      ? () => {
          signOutHostedAuth();
        }
      : useLiveCloudAccount
        ? async () => {
            await signOutCloudAccount();
          }
        : undefined);
  const effectiveOnUnbindMesh =
    onUnbindMesh ??
    (useLiveCloudAccount
      ? async () => {
          await unbindCloudAccountMesh();
        }
      : undefined);
  const effectiveOnDeleteAccount =
    onDeleteAccount ??
    (useLiveCloudAccount ? (input) => deleteCloudAccount(input) : undefined);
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
      : hostedSessionState !== undefined
        ? hostedSessionState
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
  const localNodeId = localMachine?.status.machine.nodeId;
  const liveFleet = connection === "open" ? fleetFeed.snapshot : null;
  const fleetView: FleetView = { fleet: liveFleet, localNodeId, owner: hubOwner };
  const outRisk = signOutRisk(fleetView);
  const replaceWizard = useReplaceWizard(liveFleet);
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
    })().finally(() => {
      if (mountedRef.current) setBusyAction(null);
    });
  };

  const runSignIn = (start: NonNullable<typeof effectiveOnStartSignIn>) => {
    const scopeAtStart = baseScope;
    void runAction("sign_in", async () => {
      clearCloudAccountDeletedNotice();
      let flow: Awaited<ReturnType<typeof start>>;
      try {
        flow = await start();
      } catch (error) {
        // Nothing started, so the local-only choice stays; the session already shows why.
        if (error instanceof SignInStartReported) return;
        throw error;
      }
      writeLocalOnlyPreference(false);
      if (mountedRef.current && isAccountSignInFlow(flow)) setScopedInlineFlow({ scope: scopeAtStart, flow });
    });
  };
  const handleStartSignIn = () => {
    if (effectiveOnStartSignIn) runSignIn(effectiveOnStartSignIn);
  };
  // "Generate new code" asks the provider the expired code was for, as the sign-in gate does (#5612).
  const expiredFlowProvider = effectiveSession.status === "signing_in" ? effectiveSession.flow.provider : undefined;
  const effectiveOnRestartSignIn =
    onStartSignIn ?? (useLiveCloudAccount ? () => startLiveSignIn(expiredFlowProvider ?? "google") : effectiveOnStartSignIn);
  const handleRestartSignIn = () => {
    if (effectiveOnRestartSignIn) runSignIn(effectiveOnRestartSignIn);
  };
  const handleCancelSignIn = () => {
    void runAction("cancel_sign_in", async () => {
      await effectiveOnCancelSignIn?.();
      if (mountedRef.current) setScopedInlineFlow(null);
    });
  };
  const handleSignOut = (displayName: string) => {
    if (!effectiveOnSignOut || busyAction !== null) return;
    // Signed out of a hosted page, no computer leaves the account. Without a host there is no fleet to ask about.
    if (!useHostedAccount && client !== null && needsSignOutWarning(outRisk)) {
      setSignOutGuardOpen(true);
      return;
    }
    void runAction("sign_out", async () => {
      const confirmed = await confirmDialog(webT("settings.account.signOutConfirm", { name: displayName }), {
        variant: "destructive",
      });
      if (!confirmed || !mountedRef.current) return;
      await effectiveOnSignOut();
    });
  };
  const handleSignOutAnyway = () => {
    setSignOutGuardOpen(false);
    if (effectiveOnSignOut) void runAction("sign_out", async () => effectiveOnSignOut());
  };
  const handleUnbindMesh = () => {
    if (!effectiveOnUnbindMesh || localUnbindBusy || manageState.busyAction !== null) return;
    void (async () => {
      const confirmed = await confirmDialog(webT("settings.account.unbindMeshConfirm"), {
        variant: "destructive",
      });
      if (!confirmed || !mountedRef.current) return;
      setLocalUnbindBusy(true);
      setLocalUnbindError(null);
      await (async () => {
        try {
          await effectiveOnUnbindMesh();
        } catch (error) {
          if (!mountedRef.current) return;
          setLocalUnbindError(
            error instanceof Error && error.message.trim().length > 0
              ? error.message
              : webT("settings.account.actionErrorFallback"),
          );
        }
      })().finally(() => {
        if (mountedRef.current) setLocalUnbindBusy(false);
      });
    })();
  };
  const handleConfirmDeleteAccount = async (input: {
    readonly confirmPhrase: string;
    readonly confirmEmail?: string | null;
  }) => {
    if (!effectiveOnDeleteAccount) return;
    setLocalDeleteBusy(true);
    setLocalDeleteError(null);
    await (async () => {
      try {
        const outcome = await effectiveOnDeleteAccount(input);
        if (!mountedRef.current) return;
        if (!outcome || outcome.deleted) {
          setDeleteDialogOpen(false);
        } else if (outcome.message) {
          setLocalDeleteError(outcome.message);
        }
      } catch (error) {
        if (!mountedRef.current) return;
        setLocalDeleteError(
          error instanceof Error && error.message.trim().length > 0
            ? error.message
            : webT("settings.account.actionErrorFallback"),
        );
      }
    })().finally(() => {
      if (mountedRef.current) setLocalDeleteBusy(false);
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
    session === undefined && liveCloudSession === undefined && hostedSessionState === undefined
      ? webT("settings.account.cloudSignInSection")
      : webT("settings.account.profileSection");

  const signedInEmail = effectiveSession.status === "signed_in" ? effectiveSession.profile.email : resolvedPendingEmail;
  const dangerBusyAction: "unbind" | "delete" | null =
    manageState.busyAction ?? (localDeleteBusy ? "delete" : localUnbindBusy ? "unbind" : null);
  const afterDeletionUnbindOnly =
    effectiveSession.status === "signed_out" &&
    resolvedMeshBound &&
    !resolvedDeletionPending &&
    manageState.deletedNotice?.meshStillBound === true;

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

        {useLiveCloudAccount && cloudAccount.data?.fleetResetDisplaced ? (
          <FleetResetDisplacedBanner displaced={cloudAccount.data.fleetResetDisplaced} />
        ) : null}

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

        {/* Honest Pending Deletion Recovery Card when Pen delete_intent.json is active */}
        {resolvedDeletionPending || manageState.inFlightDeletion ? (
          <AccountDeletionPendingCard
            accountId={resolvedPendingAccountId}
            email={resolvedPendingEmail}
            inFlight={manageState.inFlightDeletion}
            busy={dangerBusyAction === "delete"}
            steps={manageState.lastDeleteSteps}
            error={localDeleteError ?? manageState.lastDeleteError}
            onRetryDeletion={() => {
              setLocalDeleteError(null);
              setDeleteDialogOpen(true);
            }}
            onRefreshStatus={effectiveOnRetry ? handleRetry : undefined}
          />
        ) : null}

        {/* Card 2: Cloud sign-in / Account profile & identity (replaced by Pending card while deleting) */}
        {!resolvedDeletionPending ? (
          <AccountProfileCard
            title={accountSectionTitle}
            effectiveSession={effectiveSession}
            deletionPending={resolvedDeletionPending}
            deletionHold={resolvedDeletionHold}
            meshBound={resolvedMeshBound}
            deletedNotice={useLiveCloudAccount ? manageState.deletedNotice : null}
            onDismissDeletedNotice={useLiveCloudAccount ? clearCloudAccountDeletedNotice : undefined}
            busy={busyAction !== null || dangerBusyAction !== null}
            signingIn={busyAction === "sign_in"}
            signingOut={busyAction === "sign_out"}
            actionError={
              actionError ??
              (signInTabBlocked && effectiveSession.status === "signing_in" ? webT("authGate.popupBlocked") : null) ??
              // A new code that failed to start leaves the expired sheet up; it says why, as the sign-in gate does.
              (useLiveCloudAccount && effectiveSession.status === "signing_in" ? cloudAccount.loginError : null)
            }
            onDismissActionError={() => setScopedActionError(null)}
            hasLocalOnlyControl={hasLocalOnlyControl}
            canCancelSignIn={effectiveOnCancelSignIn !== undefined || inlineFlow !== null}
            onStartSignIn={effectiveOnStartSignIn ? handleStartSignIn : undefined}
            onRestartSignIn={effectiveOnRestartSignIn ? handleRestartSignIn : undefined}
            onCancelSignIn={handleCancelSignIn}
            onSignOut={effectiveOnSignOut ? handleSignOut : undefined}
            onRetry={effectiveOnRetry ? handleRetry : undefined}
            onContinueLocalOnly={hasLocalOnlyControl ? handleContinueLocalOnly : undefined}
            onOpenExternalUrl={onOpenExternalUrl}
            onOpenSignInPage={useLiveCloudAccount ? reopenLiveSignInPage : undefined}
          />
        ) : null}

        {useLiveCloudAccount &&
        cloudAccount.data?.meshJoin &&
        isBlockingMeshJoinState(cloudAccount.data.meshJoin.state) ? (
          <AccountMeshJoinPanel
            meshJoin={cloudAccount.data.meshJoin}
            preferredProvider={cloudAccount.lastLoginProvider === "github" && cloudAccount.data.providers.github === "enabled" ? "github" : "google"}
            busy={cloudAccount.busyAction !== null}
            nowMs={cloudAccount.nowMs}
            onRetryStatus={() => void refreshCloudAccountStatus({ silent: false })}
            onRefreshQr={() => void refreshCloudMeshJoinQr()}
            onRetrySignIn={(provider) => runSignIn(() => startLiveSignIn(provider))}
            onCancel={() => void cancelCloudMeshJoin()}
          />
        ) : null}

        {!resolvedDeletionPending && !useHostedAccount && client !== null && effectiveSession.status === "signed_in" ? (
          <AccountRecoverySection
            fleet={fleetFeed.snapshot}
            fleetLive={connection === "open"}
            onReplace={replaceWizard.open}
          />
        ) : null}

        {!resolvedDeletionPending && !hostedOrigin && (useLiveCloudAccount || effectiveSession.status === "signed_in") ? (
          <ActiveWebSessionsCard />
        ) : null}

        {(resolvedEarlyAccess !== undefined || effectiveOnRedeemEarlyAccessCode !== undefined) &&
        (!useLiveCloudAccount || effectiveSession.status === "signed_in") ? (
          <EarlyAccessRedeemCard
            key={effectiveSession.status === "signed_in" ? effectiveSession.profile.accountId : "anon"}
            earlyAccess={resolvedEarlyAccess}
            onRedeemCode={effectiveOnRedeemEarlyAccessCode}
          />
        ) : null}

        {/* Card 3: Local-Only Mode */}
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

        {/* Card 4: Danger Zone — Unbind Mesh & Permanent Account Deletion */}
        {!resolvedDeletionPending ? (
          <AccountDangerZoneCard
            signedIn={effectiveSession.status === "signed_in"}
            meshBound={resolvedMeshBound}
            afterDeletionUnbindOnly={afterDeletionUnbindOnly}
            busyAction={dangerBusyAction}
            unbindError={localUnbindError ?? manageState.lastUnbindError}
            onUnbindMesh={effectiveOnUnbindMesh ? handleUnbindMesh : undefined}
            onOpenDeleteDialog={
              effectiveOnDeleteAccount
                ? () => {
                    setLocalDeleteError(null);
                    setDeleteDialogOpen(true);
                  }
                : undefined
            }
          />
        ) : null}
      </div>

      <AccountDeletionDialog
        key={`${deleteDialogOpen ? "open" : "closed"}:${resolvedDeletionPending ? "retry" : "initial"}`}
        open={deleteDialogOpen}
        retryMode={resolvedDeletionPending}
        email={signedInEmail}
        activeRunsCount={resolvedActiveRunsCount}
        busy={dangerBusyAction === "delete"}
        inFlight={manageState.inFlightDeletion}
        steps={manageState.lastDeleteSteps}
        error={localDeleteError ?? manageState.lastDeleteError}
        onClose={() => setDeleteDialogOpen(false)}
        onConfirmDelete={handleConfirmDeleteAccount}
      />
      {signOutGuardOpen ? (
        <LastApproverSignOutDialog
          risk={outRisk}
          onReplace={() => {
            setSignOutGuardOpen(false);
            replaceWizard.open();
          }}
          onSignOut={handleSignOutAnyway}
          onClose={() => setSignOutGuardOpen(false)}
        />
      ) : null}
      <ReplaceComputerWizardModal
        wizard={replaceWizard}
        view={fleetView}
        onSignOut={
          effectiveOnSignOut && effectiveSession.status === "signed_in"
            ? () => {
                replaceWizard.close();
                handleSignOut(effectiveSession.profile.displayName);
              }
            : undefined
        }
      />
      {useLiveCloudAccount ? <FleetResetDialog rank={1} /> : null}
    </div>
  );
}

export { AccountSettingsMain as AccountSettingsPage };
