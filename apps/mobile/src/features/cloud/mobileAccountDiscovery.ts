// Mobile OAuth Account Discovery & 1-Tap Pen 2 Join Controller (Slice 2).
//
// Implements:
// - Phase 1 (Bootstrap Roster): discovers machines from the cryptographically verified account roster
//   over channel-allowlisted relays on a fresh install with no QR and no room key yet.
// - Phase 2 (E2EE Account Room): subscribes via `subscribeChannelAccountRoom` (channel + epoch bound)
//   after Keychain room-key provisioning (`GET /api/account/room-key` over admitted Pen session).
// - Mandatory exact `(meshId, nodeId, noisePub)` roster matching on every presence update.
// - Explicit 1-click Desktop approval with 6-digit SAS verification (`requestPhoneAccountAdmission`).
// - Account mismatch protection (`differentAccount` vs `unlinkedQr`), never wiping existing pairings.
// - Generation-fenced (`sessionGen`) atomic sign-out cleanup tearing down rooms, admissions & Keychain.
import type {
  AccountRoomErrorEvent,
  AccountRoomPresenceEvent,
  AccountRoomPresenceSnapshot,
  AccountRoomStateEvent,
  PhoneAdmissionAdmittedEvent,
  PhoneAdmissionDeniedEvent,
  PhoneAdmissionErrorEvent,
  PhoneAdmissionQueuedEvent,
  RequestPhoneAccountAdmissionOptions,
  SubscribeChannelAccountRoomOptions,
} from "@goat/mobile-pen-native";
import { useSyncExternalStore } from "react";

import type { PenMachine } from "../../connection/penMachines";
import type { MobileAccountRoomKeyResponse } from "../settings/goat2AccountClient";
import {
  decodeAndFilterAccountRoomPresence,
  detectAccountMismatch,
  EMPTY_MISMATCH,
  filterAllowedRelays,
  mapAdmissionFailureMessage,
  type AccountMismatchSummary,
  type AccountRoomPresenceDecoded,
  type DiscoveredAccountMachine,
  type MobileAccountDiscoverySnapshot,
  type MobileDiscoveryPhase,
  type PendingPhoneAdmissionState,
} from "./mobileAccountDiscoveryCodec";
import {
  DEFAULT_MOBILE_LOGIN_URL,
  redactMobileAuthError,
  runMobileOAuthSignIn,
  type MobileOAuthNativeBridge,
} from "./mobileOAuth";
import {
  createMobileOAuthSecureStore,
  type MobileAccountRoomKeyRecord,
  type MobileOAuthProvider,
  type MobileOAuthSecureStore,
  type MobileOAuthSession,
  type MobilePenChannel,
} from "./mobileOAuthSecureStore";

export {
  decodeAndFilterAccountRoomPresence,
  detectAccountMismatch,
  filterAllowedRelays,
  type AccountMismatchSummary,
  type AccountRoomPresenceDecoded,
  type DiscoveredAccountMachine,
  type MobileAccountDiscoverySnapshot,
  type MobileDiscoveryPhase,
  type PendingPhoneAdmissionState,
};

type EventSubscription = { remove(): void };

export interface DiscoveryNativeBridge extends MobileOAuthNativeBridge {
  penChannel(): Promise<MobilePenChannel | null>;
  allowedRelays(): Promise<string[]>;
  subscribeChannelAccountRoom(options: SubscribeChannelAccountRoomOptions): Promise<string>;
  stopAccountRoom(roomId: string): Promise<void>;
  onAccountRoomPresence(
    roomId: string,
    listener: (ev: AccountRoomPresenceEvent) => void,
  ): EventSubscription;
  onAccountRoomState(
    roomId: string,
    listener: (ev: AccountRoomStateEvent) => void,
  ): EventSubscription;
  onAccountRoomError(
    roomId: string,
    listener: (ev: AccountRoomErrorEvent) => void,
  ): EventSubscription;
  requestPhoneAccountAdmission(options: RequestPhoneAccountAdmissionOptions): Promise<string>;
  cancelPhoneAccountAdmission(admissionId: string): Promise<void>;
  addPhoneAdmissionListener(handlers: {
    readonly onQueued?: (ev: PhoneAdmissionQueuedEvent) => void;
    readonly onAdmitted?: (ev: PhoneAdmissionAdmittedEvent) => void;
    readonly onDenied?: (ev: PhoneAdmissionDeniedEvent) => void;
    readonly onError?: (ev: PhoneAdmissionErrorEvent) => void;
  }): EventSubscription;
}

export interface AdmittedMachineRegistrationInput {
  readonly nodeId: string;
  readonly noisePub: string;
  readonly relays: ReadonlyArray<string>;
  readonly noiseKeyBase64: string;
  readonly deviceId: string;
  readonly environmentId: string;
  readonly label: string;
  readonly accountId: string;
  readonly meshId: string;
}

export interface MobileAccountDiscoveryDeps {
  readonly appVariant: unknown;
  readonly expectedChannel: MobilePenChannel;
  readonly deviceName: string;
  readonly platform: "ios" | "android";
  readonly appVersion?: string;
  readonly loginUrl?: string;
  readonly secureStore?: MobileOAuthSecureStore;
  readonly native: DiscoveryNativeBridge;
  readonly fetchImpl?: typeof fetch;
  readonly openAuthSession?: (
    url: string,
    redirectUrl: string,
  ) => Promise<{ readonly type: string; readonly url?: string }>;
  readonly getRandomBytes?: (n: number) => Uint8Array;
  readonly sha256Base64?: (input: string) => Promise<string>;
  readonly now?: () => number;
  readonly listPairedMachines?: () => Promise<ReadonlyArray<PenMachine>>;
  readonly registerAdmittedMachine?: (input: AdmittedMachineRegistrationInput) => Promise<void>;
  /** Rolls back a newly admitted machine if sign-out raced with registerAdmittedMachine. */
  readonly rollbackAdmittedMachine?: (nodeId: string) => Promise<void>;
  /** Deletes per-node phone keys belonging strictly to the signed-out accountId (returns false on failure). */
  readonly cleanupSignedOutAccountKeys?: (accountId: string) => Promise<boolean>;
  readonly fetchRoomKeyFromHost?: (input: AdmittedMachineRegistrationInput) => Promise<MobileAccountRoomKeyResponse | null>;
  /** Probes an already-paired machine over its existing owner Pen session for /api/account/room-key. */
  readonly fetchRoomKeyFromPairedMachine?: (machine: PenMachine) => Promise<MobileAccountRoomKeyResponse | null>;
  /** Opens/focuses an already-paired machine directly with 1 tap. */
  readonly openPairedMachine?: (machine: PenMachine) => Promise<void>;
}

export interface MobileAccountDiscoveryController {
  getSnapshot(): MobileAccountDiscoverySnapshot;
  subscribe(listener: () => void): () => void;
  hydrate(): Promise<void>;
  signIn(provider: MobileOAuthProvider): Promise<void>;
  signOut(): Promise<void>;
  connectMachine(nodeId: string): Promise<void>;
  openPairedMachine(nodeId: string): Promise<void>;
  cancelPendingAdmission(): Promise<void>;
  refreshPairedMachines(): Promise<void>;
  /** Dev/test hook to inject a populated snapshot for UI verification without touching live data homes. */
  __setPreviewSnapshotForDev?(snapshot: MobileAccountDiscoverySnapshot): void;
}

export function createMobileAccountDiscoveryController(
  deps: MobileAccountDiscoveryDeps,
): MobileAccountDiscoveryController {
  const secureStore = deps.secureStore ?? createMobileOAuthSecureStore();
  const now = deps.now ?? Date.now;
  const listeners = new Set<() => void>();

  let sessionGen = 0;
  let activeSession: MobileOAuthSession | null = null;
  let activeRoomSubId: string | null = null;
  let roomListeners: EventSubscription[] = [];
  let admissionListeners: EventSubscription[] = [];
  let activeAdmissionId: string | null = null;
  let allowedRelaysCache: string[] = [];
  let pairedMachinesCache: ReadonlyArray<PenMachine> = [];
  let verifiedRoomMembers: ReadonlyArray<{
    readonly nodeId: string;
    readonly noisePub: string;
    readonly meshId: string;
    readonly name: string;
  }> = [];
  const inFlightWrites = new Set<Promise<void>>();
  function trackWrite<T>(op: () => Promise<T>): Promise<T> {
    const p = op();
    const settled = p.then(() => undefined, () => undefined);
    inFlightWrites.add(settled);
    void settled.finally(() => { inFlightWrites.delete(settled); });
    return p;
  }
  const livePresenceByNode = new Map<
    string,
    { readonly online: boolean; readonly relays: ReadonlyArray<string>; readonly lastSeenMs: number }
  >();

  let snapshot: MobileAccountDiscoverySnapshot = {
    phase: "idle",
    session: null,
    roomStatus: "none",
    machines: [],
    pendingAdmission: null,
    mismatch: EMPTY_MISMATCH,
    errorMessage: null,
    errorCode: null,
    busy: false,
  };

  function emit(next: MobileAccountDiscoverySnapshot): void {
    snapshot = next;
    for (const listener of listeners) listener();
  }

  function buildDiscoveredMachines(session: MobileOAuthSession | null): DiscoveredAccountMachine[] {
    if (!session) return [];
    // C-Gate R2 P1 #9: Only count active paired machines (signedOutAt/refusedAt require re-admission).
    const pairedIds = new Set(
      pairedMachinesCache.filter((m) => !m.signedOutAt && !m.refusedAt).map((m) => m.nodeId),
    );
    const sourceList = verifiedRoomMembers.length > 0 ? verifiedRoomMembers : session.roster;
    return sourceList.map((entry) => {
      const live = livePresenceByNode.get(entry.nodeId);
      const relays =
        live && live.relays.length > 0
          ? live.relays
          : allowedRelaysCache.length > 0
            ? allowedRelaysCache
            : [];
      return {
        nodeId: entry.nodeId,
        noisePub: entry.noisePub,
        meshId: entry.meshId,
        name: entry.name || entry.nodeId,
        relays,
        online: live ? live.online : false,
        source: live ? "room" : "roster",
        alreadyPaired: pairedIds.has(entry.nodeId),
        lastSeenMs: live ? live.lastSeenMs : null,
      };
    });
  }

  function sessionSummary(session: MobileOAuthSession) {
    return {
      accountId: session.accountId,
      email: session.email,
      displayName: session.displayName,
      provider: session.provider,
      channel: session.channel,
      meshId: session.meshId,
    };
  }

  function detachRoomListeners(): void {
    for (const sub of roomListeners) sub.remove();
    roomListeners = [];
  }

  function detachAdmissionListeners(): void {
    for (const sub of admissionListeners) sub.remove();
    admissionListeners = [];
  }

  async function teardownRoom(): Promise<void> {
    detachRoomListeners();
    const subId = activeRoomSubId;
    activeRoomSubId = null;
    livePresenceByNode.clear();
    if (subId) {
      await deps.native.stopAccountRoom(subId).catch(() => undefined);
    }
  }

  async function teardownAdmission(): Promise<void> {
    detachAdmissionListeners();
    const admId = activeAdmissionId;
    activeAdmissionId = null;
    if (admId) {
      await deps.native.cancelPhoneAccountAdmission(admId).catch(() => undefined);
    }
  }

  async function verifyNativeChannel(): Promise<boolean> {
    try {
      const nativeChannel = await deps.native.penChannel();
      // Fail closed (C-Gate P1 #6): absent, unknown, or mismatched native channel disables discovery.
      if (nativeChannel === null || nativeChannel !== deps.expectedChannel) {
        emit({
          phase: "channel_mismatch",
          session: null,
          roomStatus: "none",
          machines: [],
          pendingAdmission: null,
          mismatch: detectAccountMismatch(null, pairedMachinesCache),
          errorMessage: "App build channel does not match native Pen channel.",
          errorCode: "channel_mismatch",
          busy: false,
        });
        return false;
      }
      allowedRelaysCache = await deps.native.allowedRelays().catch(() => []);
      return true;
    } catch {
      emit({
        phase: "channel_mismatch",
        session: null,
        roomStatus: "none",
        machines: [],
        pendingAdmission: null,
        mismatch: detectAccountMismatch(null, pairedMachinesCache),
        errorMessage: "App build channel could not be verified against native Pen.",
        errorCode: "channel_mismatch",
        busy: false,
      });
      return false;
    }
  }

  function toRoomKeyRecord(
    res: MobileAccountRoomKeyResponse,
  ): MobileAccountRoomKeyRecord {
    return {
      accountId: res.accountId,
      meshId: res.meshId,
      epoch: res.epoch,
      roomKeyBase64: res.roomKey,
      relayUrls: res.relayUrls,
      channel: res.channel,
      verifiedMembers: res.members.map((m) => ({
        nodeId: m.nodeId,
        noisePub: m.noisePub,
        meshId: res.meshId,
        name: m.name || m.nodeId,
      })),
      fetchedAtMs: now(),
    };
  }

  async function startAccountRoomIfProvisioned(
    session: MobileOAuthSession,
    gen: number,
  ): Promise<void> {
    let record = await secureStore.loadRoomKey(session.accountId, deps.expectedChannel);
    if (gen !== sessionGen) return;

    // C-Gate P1 #9: If no room key is cached yet, probe any active already-paired machine belonging to
    // this account (or matching a roster node) so existing pairings upgrade to live E2EE discovery.
    if (!record && deps.fetchRoomKeyFromPairedMachine) {
      const rosterKeys = new Set(session.roster.map((m) => `${m.nodeId}:${m.noisePub}`));
      const candidates = pairedMachinesCache.filter(
        (m) =>
          m.environmentId &&
          !m.signedOutAt &&
          !m.refusedAt &&
          (m.accountId === session.accountId || rosterKeys.has(`${m.nodeId}:${m.noisePub}`)),
      );
      for (const paired of candidates) {
        if (gen !== sessionGen) return;
        const fetched = await deps.fetchRoomKeyFromPairedMachine(paired).catch(() => null);
        if (
          gen === sessionGen &&
          fetched &&
          fetched.accountId === session.accountId &&
          fetched.channel === deps.expectedChannel &&
          fetched.members.length > 0
        ) {
          record = toRoomKeyRecord(fetched);
          await trackWrite(() => secureStore.saveRoomKey(record!));
          if (gen !== sessionGen) {
            await secureStore.deleteRoomKey(session.accountId).catch(() => undefined);
            return;
          }
          break;
        }
      }
      if (gen !== sessionGen) return;
    }

    if (!record) {
      verifiedRoomMembers = [];
      emit({
        ...snapshot,
        roomStatus: "none",
        rosterUnverified: session.rosterUnverified ?? true,
        machines: buildDiscoveredMachines(session),
      });
      return;
    }
    await startAccountRoomWithRecord(session, record, gen);
  }

  async function startAccountRoomWithRecord(
    session: MobileOAuthSession,
    record: MobileAccountRoomKeyRecord,
    gen: number,
  ): Promise<void> {
    await teardownRoom();
    if (gen !== sessionGen) return;

    // C-Gate P1 #1: Validate E2EE presence EXCLUSIVELY against desktop-authenticated members
    // received over an approved Noise_IK session (never unsigned /v1/device/token tok.Mesh).
    verifiedRoomMembers = record.verifiedMembers;
    if (verifiedRoomMembers.length === 0) {
      emit({
        ...snapshot,
        roomStatus: "error",
        machines: buildDiscoveredMachines(session),
      });
      return;
    }

    const relays = filterAllowedRelays(record.relayUrls, allowedRelaysCache);
    const primaryRelay = relays[0];
    if (!primaryRelay) {
      emit({
        ...snapshot,
        roomStatus: "offline",
        machines: buildDiscoveredMachines(session),
      });
      return;
    }

    emit({
      ...snapshot,
      roomStatus: "connecting",
      rosterUnverified: false,
      machines: buildDiscoveredMachines(session),
    });

    let subId: string;
    try {
      subId = await deps.native.subscribeChannelAccountRoom({
        noiseKey: session.noiseKeyBase64,
        accountId: session.accountId,
        roomKey: record.roomKeyBase64,
        epoch: record.epoch,
        relayUrl: primaryRelay,
        ...(session.entitlement ? { entitlement: session.entitlement } : {}),
      });
    } catch {
      if (gen !== sessionGen) return;
      emit({ ...snapshot, roomStatus: "error" });
      return;
    }
    if (gen !== sessionGen) {
      await deps.native.stopAccountRoom(subId).catch(() => undefined);
      return;
    }
    activeRoomSubId = subId;

    const authenticatedMembers = record.verifiedMembers;
    roomListeners = [
      deps.native.onAccountRoomPresence(subId, (ev) => {
        if (gen !== sessionGen || ev.roomId !== subId) return;
        let parsedSnap: AccountRoomPresenceSnapshot | null = ev.snapshot ?? null;
        if (!parsedSnap && ev.snapshotJson) {
          try {
            parsedSnap = JSON.parse(ev.snapshotJson) as AccountRoomPresenceSnapshot;
          } catch {
            parsedSnap = null;
          }
        }
        const nodes = Array.isArray(parsedSnap?.nodes) ? parsedSnap.nodes : [];
        let changed = false;
        for (const node of nodes) {
          const decoded = decodeAndFilterAccountRoomPresence(
            node,
            deps.expectedChannel,
            authenticatedMembers,
            allowedRelaysCache,
          );
          if (!decoded) continue;
          livePresenceByNode.set(decoded.nodeId, {
            online: decoded.online,
            relays: decoded.relays,
            lastSeenMs: node.lastSeenMs || now(),
          });
          changed = true;
        }
        if (changed) {
          emit({
            ...snapshot,
            machines: buildDiscoveredMachines(session),
          });
        }
      }),
      deps.native.onAccountRoomState(subId, (ev) => {
        if (gen !== sessionGen || ev.roomId !== subId) return;
        const nextStatus =
          ev.state === "subscribed"
            ? "subscribed"
            : ev.state === "reconnecting"
              ? "reconnecting"
              : ev.state === "closed"
                ? "offline"
                : "connecting";
        emit({ ...snapshot, roomStatus: nextStatus });
      }),
      deps.native.onAccountRoomError(subId, (ev) => {
        if (gen !== sessionGen || ev.roomId !== subId) return;
        emit({ ...snapshot, roomStatus: "error" });
      }),
    ];
  }

  async function refreshPairedMachinesInternal(): Promise<void> {
    if (deps.listPairedMachines) {
      pairedMachinesCache = await deps.listPairedMachines().catch(() => []);
    }
  }

  async function hydrate(): Promise<void> {
    const gen = ++sessionGen;
    emit({ ...snapshot, phase: "hydrating", busy: true, errorMessage: null, errorCode: null });
    await refreshPairedMachinesInternal();
    if (gen !== sessionGen) return;

    if (!(await verifyNativeChannel())) return;
    if (gen !== sessionGen) return;

    const hydrated = await secureStore.hydrateSession(deps.expectedChannel, now());
    if (gen !== sessionGen) return;

    if (hydrated.status === "storage_unreadable") {
      activeSession = null;
      emit({
        phase: "storage_unreadable",
        session: null,
        roomStatus: "none",
        machines: [],
        pendingAdmission: null,
        mismatch: detectAccountMismatch(null, pairedMachinesCache),
        errorMessage: "Secure sign-in state could not be verified. Sign in again to continue.",
        errorCode: "storage_unreadable",
        busy: false,
      });
      return;
    }

    if (hydrated.status !== "ok") {
      activeSession = null;
      emit({
        phase: "signed_out",
        session: null,
        roomStatus: "none",
        machines: [],
        pendingAdmission: null,
        mismatch: detectAccountMismatch(null, pairedMachinesCache),
        errorMessage:
          hydrated.status === "expired"
            ? "Your GOAT sign-in expired. Sign in again to discover your computers."
            : null,
        errorCode: hydrated.status === "expired" ? "token_expired" : null,
        busy: false,
      });
      return;
    }

    activeSession = hydrated.session;
    emit({
      phase: "signed_in",
      session: sessionSummary(hydrated.session),
      roomStatus: "none",
      machines: buildDiscoveredMachines(hydrated.session),
      pendingAdmission: null,
      mismatch: detectAccountMismatch(hydrated.session.accountId, pairedMachinesCache),
      errorMessage: null,
      errorCode: null,
      busy: false,
    });
    await startAccountRoomIfProvisioned(hydrated.session, gen);
  }

  async function signIn(provider: MobileOAuthProvider): Promise<void> {
    const gen = ++sessionGen;
    await teardownAdmission();
    await teardownRoom();
    if (gen !== sessionGen) return;

    await refreshPairedMachinesInternal();
    if (!(await verifyNativeChannel())) return;
    if (gen !== sessionGen) return;

    emit({
      ...snapshot,
      phase: "signing_in",
      busy: true,
      errorMessage: null,
      errorCode: null,
    });

    try {
      const nextSession = await runMobileOAuthSignIn(
        {
          provider,
          appVariant: deps.appVariant,
          channel: deps.expectedChannel,
          deviceName: deps.deviceName,
          loginUrl: deps.loginUrl ?? DEFAULT_MOBILE_LOGIN_URL,
        },
        {
          native: deps.native,
          fetchImpl: deps.fetchImpl,
          openAuthSession: deps.openAuthSession,
          getRandomBytes: deps.getRandomBytes,
          sha256Base64: deps.sha256Base64,
          now,
        },
      );
      if (gen !== sessionGen) return;

      await trackWrite(() => secureStore.saveSession(nextSession));
      if (gen !== sessionGen) {
        await secureStore.clearSession(nextSession.sessionId, nextSession.accountId).catch(() => undefined);
        return;
      }

      activeSession = nextSession;
      emit({
        phase: "signed_in",
        session: sessionSummary(nextSession),
        roomStatus: "none",
        rosterUnverified: nextSession.rosterUnverified ?? true,
        machines: buildDiscoveredMachines(nextSession),
        pendingAdmission: null,
        mismatch: detectAccountMismatch(nextSession.accountId, pairedMachinesCache),
        errorMessage: null,
        errorCode: null,
        busy: false,
      });
      await startAccountRoomIfProvisioned(nextSession, gen);
    } catch (err) {
      if (gen !== sessionGen) return;
      const safe = redactMobileAuthError(err);
      const restoreSignedIn = activeSession !== null;
      emit({
        ...snapshot,
        phase: restoreSignedIn ? "signed_in" : "signed_out",
        busy: false,
        errorCode: safe.code === "cancelled" ? null : safe.code,
        errorMessage: safe.code === "cancelled" ? null : safe.message,
      });
    }
  }

  async function signOut(): Promise<void> {
    const gen = ++sessionGen;
    const prevSession = activeSession;
    activeSession = null;
    verifiedRoomMembers = [];

    emit({
      ...snapshot,
      busy: true,
      pendingAdmission: null,
      errorMessage: null,
      errorCode: null,
    });

    await teardownAdmission();
    await teardownRoom();

    // C-Gate R2 P1 #5: Wait for ALL tracked session/room-key/admission writes to settle BEFORE clearing Keychain.
    if (inFlightWrites.size > 0) {
      await Promise.allSettled(Array.from(inFlightWrites));
    }

    // C-Gate R2 P1 #7: Clear per-node Noise key copies belonging strictly to this signed-out account
    // (preserving QR-paired `accountId === undefined` and other-account machines untouched).
    let accountKeysCleared = true;
    if (prevSession?.accountId && deps.cleanupSignedOutAccountKeys) {
      accountKeysCleared = await deps
        .cleanupSignedOutAccountKeys(prevSession.accountId)
        .catch(() => false);
      await refreshPairedMachinesInternal();
    }

    const cleanup = await secureStore.clearSession(
      prevSession?.sessionId ?? null,
      prevSession?.accountId ?? null,
    );
    if (gen !== sessionGen) return;

    if (!cleanup.ok || !accountKeysCleared) {
      emit({
        phase: "sign_out_failed",
        session: null,
        roomStatus: "none",
        machines: [],
        pendingAdmission: null,
        mismatch: detectAccountMismatch(null, pairedMachinesCache),
        errorCode: "sign_out_failed",
        errorMessage: "Could not clear secure credentials on this device. Retry sign-out.",
        busy: false,
      });
      return;
    }

    emit({
      phase: "signed_out",
      session: null,
      roomStatus: "none",
      machines: [],
      pendingAdmission: null,
      mismatch: detectAccountMismatch(null, pairedMachinesCache),
      errorCode: null,
      errorMessage: null,
      busy: false,
    });
  }

  async function connectMachine(nodeId: string): Promise<void> {
    const session = activeSession;
    const gen = sessionGen;
    if (!session || snapshot.phase !== "signed_in") return;

    const target = buildDiscoveredMachines(session).find((m) => m.nodeId === nodeId);
    if (!target) return;
    if (target.relays.length === 0) {
      emit({
        ...snapshot,
        errorCode: "unreachable",
        errorMessage: mapAdmissionFailureMessage("unreachable"),
      });
      return;
    }

    await teardownAdmission();
    if (gen !== sessionGen) return;

    // C-Gate P1 #8: Subscribe BEFORE calling requestPhoneAccountAdmission so fast native events
    // (immediate error/denial/queued) are buffered and replayed once admissionId resolves.
    type EarlyEvent =
      | { readonly kind: "queued"; readonly ev: PhoneAdmissionQueuedEvent }
      | { readonly kind: "admitted"; readonly ev: PhoneAdmissionAdmittedEvent }
      | { readonly kind: "denied"; readonly ev: PhoneAdmissionDeniedEvent }
      | { readonly kind: "error"; readonly ev: PhoneAdmissionErrorEvent };
    let resolvedAdmissionId: string | null = null;
    const earlyEvents: EarlyEvent[] = [];

    const handleQueued = (ev: PhoneAdmissionQueuedEvent) => {
      if (gen !== sessionGen || !resolvedAdmissionId || ev.admissionId !== resolvedAdmissionId) return;
      let parsed: Record<string, unknown> | null = null;
      try {
        parsed = JSON.parse(ev.queuedJson) as Record<string, unknown>;
      } catch {
        parsed = null;
      }
      emit({
        ...snapshot,
        pendingAdmission: {
          admissionId: resolvedAdmissionId,
          nodeId: target.nodeId,
          machineName: target.name,
          requestId: typeof parsed?.requestId === "string" ? parsed.requestId : null,
          sasCode: typeof parsed?.sasCode === "string" ? parsed.sasCode : null,
          fingerprint: typeof parsed?.fingerprint === "string" ? parsed.fingerprint : null,
          expiresAtMs: typeof parsed?.expiresAt === "number" ? parsed.expiresAt : null,
          stage: "waiting_approval",
        },
      });
    };

    const handleAdmitted = (ev: PhoneAdmissionAdmittedEvent) => {
      if (gen !== sessionGen || !resolvedAdmissionId || ev.admissionId !== resolvedAdmissionId) return;
      detachAdmissionListeners();
      activeAdmissionId = null;

      void trackWrite(async () => {
        let parsed: Record<string, unknown> | null = null;
        try {
          parsed = JSON.parse(ev.admittedJson) as Record<string, unknown>;
        } catch {
          parsed = null;
        }
        const deviceId = typeof parsed?.deviceId === "string" ? parsed.deviceId.trim() : "";
        const environmentId =
          typeof parsed?.environmentId === "string" ? parsed.environmentId.trim() : "";
        const label =
          typeof parsed?.label === "string" && parsed.label.trim().length > 0
            ? parsed.label.trim()
            : target.name;
        if (!deviceId || !environmentId) {
          if (gen !== sessionGen) return;
          emit({
            ...snapshot,
            pendingAdmission: null,
            errorCode: "invalid_reply",
            errorMessage: mapAdmissionFailureMessage("invalid_reply"),
          });
          return;
        }

        const regInput: AdmittedMachineRegistrationInput = {
          nodeId: target.nodeId,
          noisePub: target.noisePub,
          relays: target.relays,
          noiseKeyBase64: session.noiseKeyBase64,
          deviceId,
          environmentId,
          label,
          accountId: session.accountId,
          meshId: target.meshId,
        };
        try {
          if (gen !== sessionGen) return;
          if (deps.registerAdmittedMachine) {
            await deps.registerAdmittedMachine(regInput);
          }
          if (gen !== sessionGen) {
            if (deps.rollbackAdmittedMachine) {
              await deps.rollbackAdmittedMachine(regInput.nodeId).catch(() => undefined);
            }
            return;
          }
          await refreshPairedMachinesInternal();
          if (gen !== sessionGen) return;

          emit({
            ...snapshot,
            pendingAdmission: null,
            machines: buildDiscoveredMachines(session),
            mismatch: detectAccountMismatch(session.accountId, pairedMachinesCache),
            errorMessage: null,
            errorCode: null,
          });

          if (deps.fetchRoomKeyFromHost) {
            const roomKeyRes = await deps.fetchRoomKeyFromHost(regInput).catch(() => null);
            if (
              gen === sessionGen &&
              roomKeyRes &&
              roomKeyRes.accountId === session.accountId &&
              roomKeyRes.channel === deps.expectedChannel &&
              roomKeyRes.members.length > 0
            ) {
              const record = toRoomKeyRecord(roomKeyRes);
              await secureStore.saveRoomKey(record);
              if (gen === sessionGen) {
                await startAccountRoomWithRecord(session, record, gen);
              } else {
                await secureStore.deleteRoomKey(session.accountId).catch(() => undefined);
              }
            }
          }
        } catch {
          if (gen !== sessionGen) return;
          emit({
            ...snapshot,
            pendingAdmission: null,
            errorCode: "register_failed",
            errorMessage: "Approved on desktop, but could not finish saving this computer.",
          });
        }
      });
    };

    const handleDenied = (ev: PhoneAdmissionDeniedEvent) => {
      if (gen !== sessionGen || !resolvedAdmissionId || ev.admissionId !== resolvedAdmissionId) return;
      detachAdmissionListeners();
      activeAdmissionId = null;
      emit({
        ...snapshot,
        pendingAdmission: null,
        errorCode: ev.reason || "declined",
        errorMessage: mapAdmissionFailureMessage(ev.reason || "declined"),
      });
    };

    const handleError = (ev: PhoneAdmissionErrorEvent) => {
      if (gen !== sessionGen || !resolvedAdmissionId || ev.admissionId !== resolvedAdmissionId) return;
      detachAdmissionListeners();
      activeAdmissionId = null;
      emit({
        ...snapshot,
        pendingAdmission: null,
        errorCode: ev.code || "unreachable",
        errorMessage: mapAdmissionFailureMessage(ev.code || "unreachable"),
      });
    };

    admissionListeners = [
      deps.native.addPhoneAdmissionListener({
        onQueued: (ev) => {
          if (!resolvedAdmissionId) earlyEvents.push({ kind: "queued", ev });
          else handleQueued(ev);
        },
        onAdmitted: (ev) => {
          if (!resolvedAdmissionId) earlyEvents.push({ kind: "admitted", ev });
          else handleAdmitted(ev);
        },
        onDenied: (ev) => {
          if (!resolvedAdmissionId) earlyEvents.push({ kind: "denied", ev });
          else handleDenied(ev);
        },
        onError: (ev) => {
          if (!resolvedAdmissionId) earlyEvents.push({ kind: "error", ev });
          else handleError(ev);
        },
      }),
    ];

    let admissionId: string;
    try {
      admissionId = await deps.native.requestPhoneAccountAdmission({
        noiseKey: session.noiseKeyBase64,
        nodeId: target.nodeId,
        noisePub: target.noisePub,
        relays: target.relays,
        assertionJson: session.assertionJson,
        phoneName: deps.deviceName,
        platform: deps.platform,
        ...(deps.appVersion ? { appVersion: deps.appVersion } : {}),
        timeoutMs: 120_000,
      });
    } catch {
      detachAdmissionListeners();
      if (gen !== sessionGen) return;
      emit({
        ...snapshot,
        pendingAdmission: null,
        errorCode: "unreachable",
        errorMessage: mapAdmissionFailureMessage("unreachable"),
      });
      return;
    }

    if (gen !== sessionGen) {
      detachAdmissionListeners();
      await deps.native.cancelPhoneAccountAdmission(admissionId).catch(() => undefined);
      return;
    }
    resolvedAdmissionId = admissionId;
    activeAdmissionId = admissionId;

    emit({
      ...snapshot,
      errorMessage: null,
      errorCode: null,
      pendingAdmission: {
        admissionId,
        nodeId: target.nodeId,
        machineName: target.name,
        requestId: null,
        sasCode: null,
        fingerprint: null,
        expiresAtMs: null,
        stage: "dialing",
      },
    });

    // Replay any native events that arrived before requestPhoneAccountAdmission resolved.
    for (const item of earlyEvents) {
      if (item.kind === "queued") handleQueued(item.ev);
      else if (item.kind === "admitted") handleAdmitted(item.ev);
      else if (item.kind === "denied") handleDenied(item.ev);
      else handleError(item.ev);
    }
  }

  async function openPairedMachine(nodeId: string): Promise<void> {
    const paired = pairedMachinesCache.find((m) => m.nodeId === nodeId);
    if (!paired || !deps.openPairedMachine) return;
    await deps.openPairedMachine(paired);
  }

  async function cancelPendingAdmission(): Promise<void> {
    await teardownAdmission();
    emit({ ...snapshot, pendingAdmission: null });
  }

  async function refreshPairedMachines(): Promise<void> {
    await refreshPairedMachinesInternal();
    emit({
      ...snapshot,
      machines: buildDiscoveredMachines(activeSession),
      mismatch: detectAccountMismatch(activeSession?.accountId ?? null, pairedMachinesCache),
    });
  }

  return {
    getSnapshot: () => snapshot,
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    hydrate,
    signIn,
    signOut,
    connectMachine,
    openPairedMachine,
    cancelPendingAdmission,
    refreshPairedMachines,
    __setPreviewSnapshotForDev(next: MobileAccountDiscoverySnapshot) {
      emit(next);
    },
  };
}

export function useMobileAccountDiscovery(
  controller: MobileAccountDiscoveryController,
): MobileAccountDiscoverySnapshot {
  return useSyncExternalStore(controller.subscribe, controller.getSnapshot, controller.getSnapshot);
}
