// Pure types, parsers, deterministic preview scenes, and view mappers for GOAT 2 Cloud Auth.
import type { AccountProfile, AccountSessionState } from "../settings/AccountSettingsPage.tsx";
import type { AccountSignInFlow } from "../settings/AccountSignInSheet.tsx";
import type { EarlyAccessSummary, EarlyAccessTier } from "../settings/EarlyAccessRedeemCard.tsx";
import { asRecord, asNonEmptyString as asString } from "~/lib/records.ts";
import { webT } from "../i18n/index.ts";

export type CloudAuthProvider = "google" | "github";
export type CloudProviderAvailability = "enabled" | "disabled";

export interface CloudAccountInfo {
  readonly accountId: string;
  readonly email: string;
  readonly displayName: string;
  readonly provider: CloudAuthProvider | "apple";
}

export interface CloudEarlyAccessInfo {
  readonly status: "waitlist" | "earlyAccess" | "early_access" | "active";
  readonly relayAllowed: boolean;
  readonly tier: EarlyAccessTier;
  readonly hostsUsed: number | null;
  readonly maxHosts: number | null;
  readonly phonesUsed: number | null;
  readonly maxPhones: number | null;
  readonly allowProxy: false;
  readonly monthlyCapBytes: number | null;
}

export type CloudAccountMeshJoinState =
  | "joining"
  | "joined"
  | "pending_approval"
  | "waiting_for_online_member"
  | "conflict_non_solo"
  | "refused"
  | "expired";

export interface CloudAccountMeshJoinInfo {
  readonly state: CloudAccountMeshJoinState;
  readonly meshId: string | null;
  readonly targetMeshId: string | null;
  readonly requestId: string | null;
  readonly queuedBy: string | null;
  readonly fingerprint: string | null;
  readonly expiresAt: number | null;
  readonly memberCount: number | null;
  readonly reason: string | null;
  readonly blocker: string | null;
  readonly canRetry: boolean;
  readonly requiresSignIn: boolean;
  readonly registrationPending: boolean;
  readonly qrRequestId?: string | null;
  readonly qrChallenge?: string | null;
  readonly qrExpiresAt?: number | null;
  readonly qrVerifyCode?: string | null;
  readonly devicePubKeyHash?: string | null;
  readonly accountId?: string | null;
  readonly qrApproverNodeId?: string | null;
  readonly approverNodeId?: string | null;
  /** Other computers the login service lists for the account; absent on an older host. */
  readonly listedHostCount?: number;
  readonly refusalCode?: CloudMeshJoinRefusalCode;
  readonly deniedUntilMs?: number;
  readonly fleetResetSupported?: boolean;
}

export type CloudMeshJoinRefusalCode =
  | "denied_by_member"
  | "revoked"
  | "not_member"
  | "binding_mismatch"
  | "account_deleting"
  | "other";

/** A fleet reset on another computer took this one off the account. */
export interface CloudFleetResetDisplaced {
  readonly displacedAtMs: number;
  /** That computer's name as it sent it; may be empty. */
  readonly actorNodeName: string;
}

export interface CloudAccountStatusPayload {
  readonly authenticated: boolean;
  readonly authGateRequired: boolean;
  readonly status: "anonymous" | "signed_in" | "deleting" | "error";
  readonly loginUrl: string;
  readonly providers: {
    readonly google: CloudProviderAvailability;
    readonly github: CloudProviderAvailability;
  };
  readonly account: CloudAccountInfo | null;
  readonly earlyAccess: CloudEarlyAccessInfo | null;
  readonly meshJoin?: CloudAccountMeshJoinInfo | null;
  readonly meshBound?: boolean;
  readonly deletionPending?: boolean;
  readonly pendingDeletionAccountId?: string | null;
  readonly pendingDeletionEmail?: string | null;
  readonly deletionHold?: boolean;
  readonly activeRunsCount?: number | null;
  readonly pushDevicesCount?: number;
  readonly fleetResetDisplaced?: CloudFleetResetDisplaced;
}

export interface CloudLoginStartPayload {
  readonly provider: CloudAuthProvider;
  readonly deviceCode: string;
  readonly userCode: string;
  readonly verificationUri: string;
  readonly directOAuthUrl?: string | null;
  readonly expiresAtMs: number;
  readonly intervalSec: number;
}

export interface CloudRedeemPayload {
  readonly earlyAccess: CloudEarlyAccessInfo;
  readonly message: string | null;
}

export interface CloudAccountStoreSnapshot {
  readonly phase: "idle" | "loading" | "ready" | "error";
  readonly data: CloudAccountStatusPayload | null;
  readonly error: string | null;
  readonly pendingLogin: CloudLoginStartPayload | null;
  readonly loginExpired: boolean;
  readonly loginError: string | null;
  readonly lastLoginProvider?: CloudAuthProvider;
  readonly busyAction: "google" | "github" | "redeem" | "logout" | "retry" | null;
  readonly nowMs: number;
  readonly fakeMode: AuthGateFakeScene | null;
  readonly skippedLocal?: boolean;
  /** True right after an automatic device join completes so CloudAuthGate shows a Ready handoff instead of vanishing silently (P1-1). */
  readonly meshJoinCompleted?: boolean | undefined;
}

export type AuthGateFakeScene =
  | "auth-gate"
  | "auth-gate-device"
  | "auth-gate-waitlist"
  | "auth-gate-mesh-pending"
  | "auth-gate-mesh-pending-qr"
  | "auth-gate-mesh-waiting"
  | "auth-gate-mesh-conflict"
  | "auth-gate-mesh-conflict-fleet"
  | "fleet-unified";

export const DEFAULT_LOGIN_URL = "https://auth.trygoat.ai";

/**
 * Where a person reaches GOAT support privately (the privacy policy's "Operator and contact" section, which takes
 * support and account requests). The login service keeps one fleet per account and has no page to reset that
 * registration (issue #6233); Pen's `login.FleetResetHelpURL` names the same place.
 */
export const FLEET_RESET_HELP_URL = "https://trygoat.ai/privacy-policy/#operator";

export function asNullableNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function parseTier(value: unknown): EarlyAccessTier {
  switch (value) {
    case "free":
    case "pro":
    case "ultra":
    case "team":
    case "enterprise":
    case "waitlist":
      return value;
    default:
      return "waitlist";
  }
}

export function parseEarlyAccessInfo(raw: unknown): CloudEarlyAccessInfo | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const rawStatus = asString(rec.status);
  const status =
    rawStatus === "earlyAccess" || rawStatus === "early_access" || rawStatus === "active" || rawStatus === "waitlist"
      ? rawStatus
      : "waitlist";
  return {
    status,
    relayAllowed: rec.relayAllowed === true,
    tier: parseTier(rec.tier),
    hostsUsed: asNullableNumber(rec.hostsUsed),
    maxHosts: asNullableNumber(rec.maxHosts),
    phonesUsed: asNullableNumber(rec.phonesUsed),
    maxPhones: asNullableNumber(rec.maxPhones),
    allowProxy: false,
    monthlyCapBytes: asNullableNumber(rec.monthlyCapBytes),
  };
}

export function isActiveMeshJoinState(state: CloudAccountMeshJoinState | null | undefined): boolean {
  return state === "joining" || state === "pending_approval" || state === "waiting_for_online_member";
}

export function isBlockingMeshJoinState(state: CloudAccountMeshJoinState | null | undefined): boolean {
  return (
    state === "joining" ||
    state === "pending_approval" ||
    state === "waiting_for_online_member" ||
    state === "conflict_non_solo" ||
    state === "refused" ||
    state === "expired"
  );
}

export function parseMeshJoinInfo(raw: unknown): CloudAccountMeshJoinInfo | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const rawState = asString(rec.state);
  if (
    rawState !== "joining" &&
    rawState !== "joined" &&
    rawState !== "pending_approval" &&
    rawState !== "waiting_for_online_member" &&
    rawState !== "conflict_non_solo" &&
    rawState !== "refused" &&
    rawState !== "expired"
  ) {
    return null;
  }
  const qrRequestId = asString(rec.qrRequestId);
  const qrChallenge = asString(rec.qrChallenge);
  const qrExpiresAt = asNullableNumber(rec.qrExpiresAt) ?? asNullableNumber(rec.qrExpiresAtMs);
  const qrVerifyCode = asString(rec.qrVerifyCode);
  const devicePubKeyHash = asString(rec.devicePubKeyHash) ?? asString(rec.qrPubKeyHash);
  const accountId = asString(rec.accountId);
  const qrApproverNodeId = asString(rec.qrApproverNodeId) ?? asString(rec.approverNodeId);
  const listedHostCount = asNullableNumber(rec.listedHostCount);
  const refusalCode = parseRefusalCode(rec.refusalCode);
  const deniedUntilMs = asNullableNumber(rec.deniedUntilMs);
  return {
    state: rawState,
    meshId: asString(rec.meshId),
    targetMeshId: asString(rec.targetMeshId),
    requestId: asString(rec.requestId),
    queuedBy: asString(rec.queuedBy),
    fingerprint: asString(rec.fingerprint),
    expiresAt: asNullableNumber(rec.expiresAt),
    memberCount: asNullableNumber(rec.memberCount),
    reason: asString(rec.reason),
    blocker: asString(rec.blocker),
    canRetry: rec.canRetry === true,
    requiresSignIn: rec.requiresSignIn === true,
    registrationPending: rec.registrationPending === true,
    ...(qrRequestId !== null ? { qrRequestId } : {}),
    ...(qrChallenge !== null ? { qrChallenge } : {}),
    ...(qrExpiresAt !== null ? { qrExpiresAt } : {}),
    ...(qrVerifyCode !== null ? { qrVerifyCode } : {}),
    ...(devicePubKeyHash !== null ? { devicePubKeyHash } : {}),
    ...(accountId !== null ? { accountId } : {}),
    ...(qrApproverNodeId !== null ? { qrApproverNodeId, approverNodeId: qrApproverNodeId } : {}),
    ...(listedHostCount !== null && listedHostCount >= 0 ? { listedHostCount } : {}),
    ...(refusalCode !== null ? { refusalCode } : {}),
    ...(deniedUntilMs !== null && deniedUntilMs > 0 ? { deniedUntilMs } : {}),
    ...(typeof rec.fleetResetSupported === "boolean" ? { fleetResetSupported: rec.fleetResetSupported } : {}),
  };
}

function parseRefusalCode(raw: unknown): CloudMeshJoinRefusalCode | null {
  const code = asString(raw);
  switch (code) {
    case null:
      return null;
    case "denied_by_member":
    case "revoked":
    case "not_member":
    case "binding_mismatch":
    case "account_deleting":
      return code;
    default:
      return "other";
  }
}

function parseFleetResetDisplaced(raw: unknown): CloudFleetResetDisplaced | null {
  const rec = asRecord(raw);
  const displacedAtMs = asNullableNumber(rec?.displacedAtMs);
  return displacedAtMs === null ? null : { displacedAtMs, actorNodeName: asString(rec?.actorNodeName) ?? "" };
}

export function parseCloudAccountStatus(raw: unknown): CloudAccountStatusPayload | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const providersRec = asRecord(rec.providers);
  const accountRec = asRecord(rec.account);
  const account: CloudAccountInfo | null = accountRec
    ? {
        accountId: asString(accountRec.accountId) ?? "",
        email: asString(accountRec.email) ?? "",
        displayName: asString(accountRec.displayName) ?? asString(accountRec.email) ?? "",
        provider:
          accountRec.provider === "github" || accountRec.provider === "apple" ? accountRec.provider : "google",
      }
    : null;
  const authenticated = rec.authenticated === true && account !== null && account.accountId.length > 0;
  const rawStatus = asString(rec.status);
  const deletionPending = rec.deletionPending === true || rawStatus === "deleting";
  const status: CloudAccountStatusPayload["status"] = deletionPending
    ? "deleting"
    : rawStatus === "signed_in" || authenticated
      ? "signed_in"
      : rawStatus === "error"
        ? "error"
        : "anonymous";
  const meshJoin = parseMeshJoinInfo(rec.meshJoin);
  const meshBound = rec.meshBound === true;
  const pendingDeletionAccountId = asString(rec.pendingDeletionAccountId);
  const pendingDeletionEmail = asString(rec.pendingDeletionEmail);
  const deletionHold = rec.deletionHold === true;
  const activeRunsCount = asNullableNumber(rec.activeRunsCount);
  const pushDevicesCount = asNullableNumber(rec.pushDevicesCount) ?? 0;
  const fleetResetDisplaced = parseFleetResetDisplaced(rec.fleetResetDisplaced);
  return {
    authenticated: deletionPending ? false : authenticated,
    authGateRequired: rec.authGateRequired === true,
    status,
    loginUrl: asString(rec.loginUrl) ?? DEFAULT_LOGIN_URL,
    providers: {
      google: providersRec?.google === "disabled" ? "disabled" : "enabled",
      github: providersRec?.github === "enabled" ? "enabled" : "disabled",
    },
    account: !deletionPending && authenticated ? account : null,
    earlyAccess: !deletionPending && authenticated ? parseEarlyAccessInfo(rec.earlyAccess) : null,
    ...(meshJoin ? { meshJoin } : {}),
    meshBound,
    deletionPending,
    pendingDeletionAccountId: deletionPending ? pendingDeletionAccountId : null,
    pendingDeletionEmail: deletionPending ? pendingDeletionEmail : null,
    deletionHold,
    activeRunsCount,
    pushDevicesCount,
    ...(fleetResetDisplaced ? { fleetResetDisplaced } : {}),
  };
}

export function isAuthGateFakeScene(scene: string | null | undefined): scene is AuthGateFakeScene {
  return (
    scene === "auth-gate" ||
    scene === "auth-gate-device" ||
    scene === "auth-gate-waitlist" ||
    scene === "auth-gate-mesh-pending" ||
    scene === "auth-gate-mesh-pending-qr" ||
    scene === "auth-gate-mesh-waiting" ||
    scene === "auth-gate-mesh-conflict" ||
    scene === "auth-gate-mesh-conflict-fleet" ||
    scene === "fleet-unified"
  );
}

export function buildFakeAccountSnapshot(scene: AuthGateFakeScene, nowMs = Date.now()): CloudAccountStoreSnapshot {
  if (scene === "fleet-unified") {
    return {
      phase: "ready",
      data: {
        authenticated: true,
        authGateRequired: false,
        status: "signed_in",
        loginUrl: DEFAULT_LOGIN_URL,
        providers: { google: "enabled", github: "disabled" },
        account: {
          accountId: "acct_c7c1db28c7e8800027425fdb",
          email: "jun@lidgeai.com",
          displayName: "Jun Kim",
          provider: "google",
        },
        meshBound: true,
        deletionPending: false,
        deletionHold: false,
        activeRunsCount: 0,
        pushDevicesCount: 2,
        earlyAccess: {
          status: "earlyAccess",
          relayAllowed: true,
          tier: "ultra",
          hostsUsed: 4,
          maxHosts: 100,
          phonesUsed: 2,
          maxPhones: null,
          allowProxy: false,
          monthlyCapBytes: null,
        },
      },
      error: null,
      pendingLogin: null,
      loginExpired: false,
      loginError: null,
      busyAction: null,
      nowMs,
      fakeMode: scene,
      skippedLocal: false,
    };
  }
  if (scene === "auth-gate-waitlist") {
    return {
      phase: "ready",
      data: {
        authenticated: true,
        authGateRequired: true,
        status: "signed_in",
        loginUrl: DEFAULT_LOGIN_URL,
        providers: { google: "enabled", github: "disabled" },
        account: {
          accountId: "acct_waitlist_demo_001",
          email: "builder@example.com",
          displayName: "Demo Builder",
          provider: "google",
        },
        earlyAccess: {
          status: "waitlist",
          relayAllowed: false,
          tier: "waitlist",
          hostsUsed: 0,
          maxHosts: 0,
          phonesUsed: 0,
          maxPhones: 0,
          allowProxy: false,
          monthlyCapBytes: 0,
        },
      },
      error: null,
      pendingLogin: null,
      loginExpired: false,
      loginError: null,
      busyAction: null,
      nowMs,
      fakeMode: scene,
      skippedLocal: false,
    };
  }
  if (
    scene === "auth-gate-mesh-pending" ||
    scene === "auth-gate-mesh-pending-qr" ||
    scene === "auth-gate-mesh-waiting" ||
    scene === "auth-gate-mesh-conflict" ||
    scene === "auth-gate-mesh-conflict-fleet"
  ) {
    const meshJoin: CloudAccountMeshJoinInfo =
      scene === "auth-gate-mesh-pending" || scene === "auth-gate-mesh-pending-qr"
        ? {
            state: "pending_approval",
            meshId: null,
            targetMeshId: "mesh_demo_home_001",
            requestId: "8D65 E213",
            queuedBy: "Mac Studio",
            fingerprint: "8D65 E213 933E 02A1 9FE0 DB66 27B6 B56F D00D 487D",
            expiresAt: nowMs + 23 * 60 * 60 * 1000,
            memberCount: null,
            reason: null,
            blocker: null,
            canRetry: false,
            requiresSignIn: false,
            registrationPending: false,
            // P15-9: the approval QR as Pen sends it (`AccountMeshJoinStatus`): its fields and no account id.
            ...(scene === "auth-gate-mesh-pending-qr"
              ? {
                  qrRequestId: "cmVxdWVzdC1maXh0dXJl",
                  qrChallenge: "Q2hhbGxlbmdlLWZpeHR1cm",
                  qrExpiresAt: nowMs + 90_000,
                  qrApproverNodeId: "node_mac_studio",
                  approverNodeId: "node_mac_studio",
                  qrVerifyCode: "482 913",
                  devicePubKeyHash: "47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU",
                }
              : {}),
          }
        : scene === "auth-gate-mesh-waiting"
          ? {
              state: "waiting_for_online_member",
              meshId: null,
              targetMeshId: "mesh_demo_home_001",
              listedHostCount: 2,
              fleetResetSupported: true,
              requestId: null,
              queuedBy: null,
              fingerprint: null,
              expiresAt: null,
              memberCount: null,
              reason: null,
              blocker: null,
              canRetry: true,
              requiresSignIn: false,
              registrationPending: false,
            }
          : scene === "auth-gate-mesh-conflict-fleet"
            ? {
                // #6233: this machine is in a fleet of several machines; the account holds an older fleet.
                state: "conflict_non_solo",
                meshId: "y2l7igi4h4p2sqxiaagia4mfie",
                targetMeshId: "okba5czyc4rerrylhwwstw46om",
                requestId: null,
                queuedBy: null,
                fingerprint: null,
                expiresAt: null,
                memberCount: null,
                reason: null,
                blocker: "multi_member_mesh",
                canRetry: false,
                requiresSignIn: false,
                registrationPending: false,
              }
          : {
              state: "conflict_non_solo",
              meshId: null,
              targetMeshId: "mesh_demo_home_001",
              requestId: null,
              queuedBy: null,
              fingerprint: null,
              expiresAt: null,
              memberCount: null,
              reason:
                "This machine already has paired devices or an active pairing session. Remove paired devices before joining another fleet.",
              blocker: "paired_devices",
              canRetry: false,
              requiresSignIn: false,
              registrationPending: false,
            };
    return {
      phase: "ready",
      data: {
        authenticated: false,
        authGateRequired: true,
        status: "anonymous",
        loginUrl: DEFAULT_LOGIN_URL,
        providers: { google: "enabled", github: "disabled" },
        account: null,
        earlyAccess: null,
        meshJoin,
      },
      error: null,
      pendingLogin: null,
      loginExpired: false,
      loginError: null,
      busyAction: null,
      nowMs,
      fakeMode: scene,
      skippedLocal: false,
    };
  }
  const pendingLogin: CloudLoginStartPayload | null =
    scene === "auth-gate-device"
      ? {
          provider: "google",
          deviceCode: "demo_device_code_001",
          userCode: "8HZE-9X0V",
          verificationUri: `${DEFAULT_LOGIN_URL}/device?code=8HZE-9X0V`,
          directOAuthUrl: `${DEFAULT_LOGIN_URL}/v1/oauth/google/start?code=8HZE-9X0V&callback=http%3A%2F%2F127.0.0.1%3A4193%2Fapi%2Faccount%2Foauth%2Fcallback&state=demo_state_001`,
          expiresAtMs: nowMs + 9 * 60 * 1000,
          intervalSec: 5,
        }
      : null;
  return {
    phase: "ready",
    data: {
      authenticated: false,
      authGateRequired: true,
      status: "anonymous",
      loginUrl: DEFAULT_LOGIN_URL,
      providers: { google: "enabled", github: "disabled" },
      account: null,
      earlyAccess: null,
    },
    error: null,
    pendingLogin,
    loginExpired: false,
    loginError: null,
    busyAction: null,
    nowMs,
    fakeMode: scene,
    skippedLocal: false,
  };
}

export function toAccountSessionState(snap: CloudAccountStoreSnapshot): AccountSessionState | undefined {
  if (snap.phase === "loading" && snap.data === null) return { status: "loading" };
  if (snap.pendingLogin !== null) {
    const flow: AccountSignInFlow = {
      mode: "device_code",
      userCode: snap.pendingLogin.userCode,
      verificationUrl: snap.pendingLogin.directOAuthUrl ?? snap.pendingLogin.verificationUri,
      expiresAt: new Date(snap.pendingLogin.expiresAtMs).toISOString(),
      provider: snap.pendingLogin.provider,
      // The store stops polling at expiry; Settings shows it like the sign-in gate does (#5612).
      ...(snap.loginExpired ? { expired: true } : {}),
    };
    return { status: "signing_in", flow };
  }
  if (snap.phase === "error" && snap.data === null) {
    return { status: "disconnected", message: snap.error };
  }
  if (!snap.data) return undefined;
  if (snap.data.authenticated && snap.data.account) {
    const tierName =
      snap.data.earlyAccess?.tier === "ultra"
        ? "Ultra"
        : snap.data.earlyAccess?.tier === "pro"
          ? "Pro"
          : snap.data.earlyAccess?.tier === "free"
            ? "Free"
            : webT("settings.account.earlyAccessWaitlistBadge");
    const profile: AccountProfile = {
      accountId: snap.data.account.accountId,
      displayName: snap.data.account.displayName || snap.data.account.email,
      email: snap.data.account.email,
      provider: snap.data.account.provider,
      plan: { name: tierName },
    };
    return { status: "signed_in", profile };
  }
  return { status: "signed_out", localOnly: snap.skippedLocal === true, error: snap.loginError ?? snap.error };
}

export function toEarlyAccessSummary(info: CloudEarlyAccessInfo | null | undefined): EarlyAccessSummary | null {
  if (!info) return null;
  return {
    status: info.status,
    relayAllowed: info.relayAllowed,
    tier: info.tier,
    hostsUsed: info.hostsUsed,
    maxHosts: info.maxHosts,
    phonesUsed: info.phonesUsed,
    maxPhones: info.maxPhones,
    allowProxy: false,
    monthlyCapBytes: info.monthlyCapBytes,
  };
}
