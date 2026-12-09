// Pure presence decoder, relay allowlist filter, account mismatch detector, and shared types
// for Mobile OAuth Account Discovery (Slice 2).
import type { NodePresence } from "@goat/mobile-pen-native";

import type { PenMachine } from "../../connection/penMachines";
import type {
  AuthenticatedRosterMachine,
  MobileOAuthProvider,
  MobilePenChannel,
} from "./mobileOAuthSecureStore";

const VALID_KEY32 = /^[A-Za-z0-9_-]{43}$/;
const MAX_META_JSON_BYTES = 2048;

export interface DiscoveredAccountMachine {
  readonly nodeId: string;
  readonly noisePub: string;
  readonly meshId: string;
  readonly name: string;
  readonly relays: ReadonlyArray<string>;
  readonly online: boolean;
  readonly source: "room" | "roster";
  readonly alreadyPaired: boolean;
  readonly lastSeenMs: number | null;
}

export interface PendingPhoneAdmissionState {
  readonly admissionId: string;
  readonly nodeId: string;
  readonly machineName: string;
  readonly requestId: string | null;
  readonly sasCode: string | null;
  readonly fingerprint: string | null;
  readonly expiresAtMs: number | null;
  readonly stage: "dialing" | "waiting_approval";
}

export interface AccountMismatchSummary {
  readonly hasDifferentAccount: boolean;
  readonly differentAccountCount: number;
  readonly unlinkedQrCount: number;
  readonly sameAccountCount: number;
}

export type MobileDiscoveryPhase =
  | "idle"
  | "hydrating"
  | "signed_out"
  | "signing_in"
  | "signed_in"
  | "storage_unreadable"
  | "channel_mismatch"
  | "sign_out_failed";

export interface MobileAccountDiscoverySnapshot {
  readonly phase: MobileDiscoveryPhase;
  readonly session: {
    readonly accountId: string;
    readonly email: string | null;
    readonly displayName: string;
    readonly provider: MobileOAuthProvider;
    readonly channel: MobilePenChannel;
    readonly meshId: string | null;
  } | null;
  readonly roomStatus: "none" | "connecting" | "subscribed" | "reconnecting" | "offline" | "error";
  /** True when displayed machines come from unverified /v1/device/token hints (not yet desktop-authenticated). */
  readonly rosterUnverified?: boolean;
  readonly machines: ReadonlyArray<DiscoveredAccountMachine>;
  readonly pendingAdmission: PendingPhoneAdmissionState | null;
  readonly mismatch: AccountMismatchSummary;
  readonly errorMessage: string | null;
  readonly errorCode: string | null;
  readonly busy: boolean;
}

export interface AccountRoomPresenceDecoded {
  readonly nodeId: string;
  readonly meshId: string;
  readonly noisePub: string;
  readonly channel: MobilePenChannel;
  readonly relays: ReadonlyArray<string>;
  readonly online: boolean;
  readonly name: string;
}

export const EMPTY_MISMATCH: AccountMismatchSummary = {
  hasDifferentAccount: false,
  differentAccountCount: 0,
  unlinkedQrCount: 0,
  sameAccountCount: 0,
};

function normalizeRelayHost(raw: string): string | null {
  try {
    const parsed = new URL(raw.trim());
    if (parsed.protocol !== "https:" && parsed.protocol !== "wss:") return null;
    return parsed.hostname.toLowerCase();
  } catch {
    return null;
  }
}

export function filterAllowedRelays(
  candidateRelays: ReadonlyArray<string>,
  allowedRelays: ReadonlyArray<string>,
): string[] {
  const allowedHosts = new Set<string>();
  const canonicalAllowed: string[] = [];
  for (const r of allowedRelays) {
    const host = normalizeRelayHost(r);
    if (host && !allowedHosts.has(host)) {
      allowedHosts.add(host);
      canonicalAllowed.push(r.trim());
    }
  }
  const out: string[] = [];
  const seen = new Set<string>();
  for (const r of candidateRelays) {
    const host = normalizeRelayHost(r);
    if (host && allowedHosts.has(host) && !seen.has(host)) {
      seen.add(host);
      out.push(r.trim());
    }
  }
  return out.length > 0 ? out : canonicalAllowed;
}

/**
 * Strictly decodes and validates an E2EE `AccountRoomSub` presence event:
 * - Enforces bounded `metaJson` (`<= 2048` bytes).
 * - Enforces `meta.channel === expectedChannel` (dev vs release isolation).
 * - MANDATORY exact `(meshId, nodeId, noisePub)` match against `authenticatedRoster`.
 * - Filters relays strictly through the channel's compiled relay allowlist.
 */
export function decodeAndFilterAccountRoomPresence(
  event: Pick<NodePresence, "nodeId" | "online" | "metaJson">,
  expectedChannel: MobilePenChannel,
  authenticatedRoster: ReadonlyArray<AuthenticatedRosterMachine>,
  allowedRelays: ReadonlyArray<string>,
): AccountRoomPresenceDecoded | null {
  if (!event.nodeId || typeof event.metaJson !== "string") return null;
  if (event.metaJson.length === 0 || event.metaJson.length > MAX_META_JSON_BYTES) return null;

  let meta: unknown;
  try {
    meta = JSON.parse(event.metaJson);
  } catch {
    return null;
  }
  if (typeof meta !== "object" || meta === null || Array.isArray(meta)) return null;
  const rec = meta as Record<string, unknown>;

  const channel = rec.channel === "dev" ? "dev" : rec.channel === "release" ? "release" : null;
  if (channel !== expectedChannel) return null;

  const meshId = typeof rec.meshId === "string" ? rec.meshId.trim() : "";
  const noisePub = typeof rec.noisePub === "string" ? rec.noisePub.trim() : "";
  if (!meshId || !VALID_KEY32.test(noisePub)) return null;

  // Mandatory exact (meshId, nodeId, noisePub) match against authenticated account roster.
  const rosterEntry = authenticatedRoster.find(
    (m) => m.nodeId === event.nodeId && m.noisePub === noisePub && m.meshId === meshId,
  );
  if (!rosterEntry) return null;

  const rawRelays = Array.isArray(rec.relays)
    ? rec.relays.filter((r): r is string => typeof r === "string" && r.trim().length > 0)
    : [];
  const safeRelays = filterAllowedRelays(rawRelays, allowedRelays);
  if (safeRelays.length === 0) return null;

  return {
    nodeId: rosterEntry.nodeId,
    meshId: rosterEntry.meshId,
    noisePub: rosterEntry.noisePub,
    channel,
    relays: safeRelays,
    online: event.online === true,
    name: rosterEntry.name || rosterEntry.nodeId,
  };
}

/**
 * Classifies existing paired machines against the signed-in cloud account WITHOUT modifying them.
 * - QR-paired machines have `accountId === undefined` (`unlinkedQr`) and are never auto-linked or wiped.
 * - Machines paired under a different cloud account (`differentAccount`) trigger a non-destructive warning.
 */
export function detectAccountMismatch(
  signedInAccountId: string | null,
  pairedMachines: ReadonlyArray<Pick<PenMachine, "nodeId" | "accountId">>,
): AccountMismatchSummary {
  if (!signedInAccountId) {
    return {
      hasDifferentAccount: false,
      differentAccountCount: 0,
      unlinkedQrCount: pairedMachines.filter((m) => !m.accountId).length,
      sameAccountCount: 0,
    };
  }
  let differentAccountCount = 0;
  let unlinkedQrCount = 0;
  let sameAccountCount = 0;
  for (const m of pairedMachines) {
    if (!m.accountId) {
      unlinkedQrCount++;
    } else if (m.accountId === signedInAccountId) {
      sameAccountCount++;
    } else {
      differentAccountCount++;
    }
  }
  return {
    hasDifferentAccount: differentAccountCount > 0,
    differentAccountCount,
    unlinkedQrCount,
    sameAccountCount,
  };
}

export function mapAdmissionFailureMessage(reasonOrCode: string): string {
  switch (reasonOrCode) {
    case "declined":
      return "Connection request was declined on the computer.";
    case "expired":
      return "Connection request timed out. Tap Connect to try again.";
    case "signed_out":
    case "account_state_changed":
    case "binding_changed":
      return "The computer's account changed before approval finished.";
    case "revoked":
      return "This phone is not authorized for that mesh.";
    case "full":
      return "That computer already has the maximum number of paired phones.";
    case "channel_mismatch":
      return "This build channel does not match the computer.";
    case "sas_mismatch":
      return "Verification code check failed. Please retry.";
    case "auth_failed":
      return "Account verification was refused by the computer. Try signing in again.";
    case "unreachable":
      return "Computer is currently offline or unreachable through relays.";
    case "cancelled":
      return "Connection request cancelled.";
    default:
      return "Could not connect to that computer. Please try again.";
  }
}
