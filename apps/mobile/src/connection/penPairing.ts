import { fromBase64Url, toBase64Url } from "../../../../packages/pen-protocol/src/client/bytes";
import { PenError } from "../../../../packages/pen-protocol/src/client/errors";
import { discardPairing, runPairing, resumePairing, noteSessionIssued, type PairingDeps, type PairingRecord, type PairingStore, type PairingView as ProtocolPairingView, type PairResponse } from "../../../../packages/pen-protocol/src/client/pairingFlow";
import type { Clock, Random } from "../../../../packages/pen-protocol/src/client/runtime";
import { allowedPenRelays, decodeMobilePenPairQr, loadPenRelays } from "./penRelays";
import { createPenMachines, penMachineDirect } from "./penMachines";
import { penPairingRecords, PEN_KEY_PREFIX, serialized, validNodeId, type SecureItems } from "./penSecureItems";
import { createPairDialGuard, PairDialCancelledError, type PairDialGuard } from "./penPhoneSlots";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";

type NativePen = import("./penNativeTypes").PenPairingModule;
/**
 * The GoatPen calls pairing makes (penPairingPlatform hands a bridge that loads GoatPen on first use). The two dials get
 * the attempt's guard: a bridge that waits before calling Go checks it again right before the call.
 */
export type PenPairingNative = Pick<NativePen, "pairRequest" | "closePairing" | "closeSocket"> & {
  pair(options: Parameters<NativePen["pair"]>[0], guard?: PairDialGuard): ReturnType<NativePen["pair"]>;
  openSocket(options: Parameters<NativePen["openSocket"]>[0], guard?: PairDialGuard): ReturnType<NativePen["openSocket"]>;
};
type Identity = { deviceId: string; environmentId: string; label: string };
export type PairingView = ProtocolPairingView & { readonly machineNodeId?: string };
const pairingBusy = new WeakSet<SecureItems>();
const recoveries = new WeakMap<SecureItems, Promise<Array<{ nodeId: string; outcome: "completed" | "pending" | "refused" }>>>();
// Native rejects a node's 4401 refusal at dial with this code (penbridge RefusedCode, mapped by Swift and Kotlin).
const refusedByNode = (error: unknown) =>
  typeof error === "object" && error !== null && (error as { code?: unknown }).code === "ERR_PEN_REFUSED";
// Only the node's explained "no longer listed" answer (Pen contract v1.8; penbridge UnlistedCode after RefusedCode) is
// definite. A plain 4401, and the node's "GOAT is not registered right now" answer (v1.15, ERR_PEN_UNREGISTERED: GOAT
// there quit, crashed, is updating or restarting), may pass, so they never mark a machine removed.
const unlistedByNode = (error: unknown) =>
  refusedByNode(error) &&
  typeof (error as { message?: unknown }).message === "string" &&
  ((error as { message: string }).message.startsWith("ERR_PEN_REFUSED: ERR_PEN_UNLISTED:"));
// Pen 2 derives the invite PSK from its channel's protocol name, so a Dev app and a release machine (or the reverse)
// meet as a 4401 refusal at dial. v1's flow reports any dial failure as unreachable; this names the real causes.
const REFUSED_INVITE = "the machine refused this invite: it was used, expired or cancelled, or the machine runs a different GOAT channel (Dev or release) than this app";
// A 409's reason is shown as is only when it is one the host is known to send: "mismatch", the one reason v1's flow
// names (pairingFlow.test.ts:244 @ 916b5ccc1b2), and the goat2 host's refusing phone_pairing_ended outcomes (R-D):
// "declined" (the person said no), "expired" (invite or pairing timed out, or a newer QR replaced it), "full" (8 phones).
const KNOWN_REFUSALS: ReadonlySet<string> = new Set(["mismatch", "declined", "expired", "full"]);
const REFUSED_PAIRING = "the machine refused this pairing";
/** v1 pairingFlow's reason for a pairing dial that reached nobody. */
const UNREACHABLE = "could not reach the server for pairing";
// A QR that names no relay (pairing QR v2, CONTRACT v1.7) was dialled on its addresses alone, so "unreachable" says
// which network to check (GOAT 1 apps/mobile/src/features/connection/pairingDiagnosticsCopy.ts:20-22 @ 916b5ccc1b2).
const UNREACHABLE_TAILNET =
  "Can't reach the machine over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the machine. If it is on, check the machine is awake.";
const UNREACHABLE_NETWORK =
  "Can't reach this machine. Check the phone is on the same network as the machine, or turn on Tailscale on both and pair again.";
/** 100.64.0.0/10 or fd7a:115c:a1e0::/48 (canonical ip:port, as decodePairQr writes it). */
const isTailnetAddress = (address: string) => {
  if (address.startsWith("[fd7a:115c:a1e0:")) return true;
  const second = /^100\.(\d{1,3})\./.exec(address)?.[1];
  return second !== undefined && Number(second) >= 64 && Number(second) <= 127;
};
export function relaylessUnreachableReason(direct: readonly string[]): string {
  return direct.length > 0 && direct.every(isTailnetAddress) ? UNREACHABLE_TAILNET : UNREACHABLE_NETWORK;
}

/** A pairing, recovery or identity completion is already running on this storage; retry after it ends. */
export class PenPairingBusyError extends Error {
  constructor() { super("Pen pairing already in progress"); this.name = "PenPairingBusyError"; }
}

export type PenPairingDecodeErrorCode =
  | "qr/expired"
  | "qr/relay-not-allowed"
  | "qr/version"
  | "qr/link"
  | "qr/corrupt";

/**
 * Thrown when a scanned or pasted Pen pairing QR fails validation before any network dial.
 * Keeps `message = "Pen pairing failed"` and carries only a closed reason code (never a payload or cause)
 * so callers can show specific recovery copy without risking secret leakage.
 */
export class PenPairingDecodeError extends Error {
  readonly code: PenPairingDecodeErrorCode;
  constructor(code: PenPairingDecodeErrorCode) {
    super("Pen pairing failed");
    this.name = "PenPairingDecodeError";
    this.code = code;
  }
}

function mapPenQrDecodeCode(errorCode: string): PenPairingDecodeErrorCode {
  switch (errorCode) {
    case "qr/expired":
    case "qr/relay-not-allowed":
    case "qr/version":
    case "qr/link":
      return errorCode;
    default:
      return "qr/corrupt";
  }
}

/** A Pen QR decode failure as the PenPairingDecodeError the pairing screens explain; any other error unchanged. */
export function toPenPairingDecodeError(error: unknown): unknown {
  return error instanceof PenError && error.code.startsWith("qr/")
    ? new PenPairingDecodeError(mapPenQrDecodeCode(error.code))
    : error;
}

// The goat2 host answers 400 unless the name is 1-64 characters, trimmed, with no control or line/paragraph separator
// characters, and the lowercased platform matches ^[a-z0-9][a-z0-9._-]{0,31}$ (R-D, goat2_mesh_pairing).
const PLATFORM = /^[a-z0-9][a-z0-9._-]{0,31}$/;
export function pairingDevice(device: PairingDeps["device"]): PairingDeps["device"] {
  const name = [...device.name.replace(/[\p{Cc}\u2028\u2029]/gu, " ").trim()].slice(0, 64).join("").trim();
  const platform = device.platform.toLowerCase();
  return { ...device, name: name || "Phone", platform: PLATFORM.test(platform) ? platform : "unknown" };
}
// The host holds GET /api/pen/pair/result for up to 25 s before answering 204; the request waits longer than that.
const PAIR_REQUEST_TIMEOUT_MS = 35000;
const PAIR_CANCEL_TIMEOUT_MS = 5000;

/** v1's record with each private key replaced by the SecureStore item that holds it (goat.pen.key.<publicKey>). */
type StoredKey = { readonly publicKey: string; readonly privateKeyRef: string };
type StoredSlot = { readonly key: StoredKey } & Record<string, unknown>;
type StoredRecord = Partial<Record<Slot, StoredSlot>>;
type Slot = "pending" | "current" | "previous";
const SLOTS: readonly Slot[] = ["pending", "current", "previous"];
const keyRef = (publicKey: string) => PEN_KEY_PREFIX + publicKey;
const refsOf = (record: StoredRecord | undefined) =>
  new Set(SLOTS.flatMap((slot) => record?.[slot] ? [record[slot].key.privateKeyRef] : []));

interface PairingKeys {
  store: PairingStore;
  ids(): Promise<string[]>;
  pendingNodeIds(machineKeyRefs: ReadonlyMap<string, readonly string[]>): Promise<string[]>;
  /** Deletes those key items no pairing record and no machine refers to. */
  sweep(candidates: Iterable<string>): Promise<void>;
}
const pairingStores = new WeakMap<SecureItems, PairingKeys>();

/**
 * v1's PairingStore over one SecureStore item per node (goat.pen.pairing.<nodeId>, listed by goat.pen.pairings). Each
 * private key lives only in its key item, the one a machine's phoneKeyRef names; a new key's item is written before the
 * record that refers to it, and a key is deleted only after no record or machine refers to it.
 */
function createPairingKeys(storage: SecureItems, phoneKeys: SecureItems, machineRefs: () => Promise<string[]>): PairingKeys {
  const items = penPairingRecords(storage);
  const write = <T>(operation: () => Promise<T>) => serialized(storage, "pen-pairings", operation);
  const readStored = async (nodeId: string): Promise<StoredRecord | undefined> => {
    const raw = await items.get(nodeId);
    if (raw === null) return undefined;
    const record = JSON.parse(raw) as StoredRecord;
    for (const slot of SLOTS) {
      const key = record[slot]?.key;
      if (key && (typeof key.publicKey !== "string" || key.privateKeyRef !== keyRef(key.publicKey) || "privateKey" in key)) {
        throw new Error("Pen pairing record is damaged");
      }
    }
    return record;
  };
  const sweep = async (candidates: Iterable<string>) => {
    const unused = new Set(candidates);
    if (unused.size === 0) return;
    for (const nodeId of await items.ids()) for (const ref of refsOf(await readStored(nodeId))) unused.delete(ref);
    for (const ref of await machineRefs()) unused.delete(ref);
    for (const ref of unused) await phoneKeys.removeItem(ref);
  };
  const store: PairingStore = {
    async load(nodeId) {
      const stored = await readStored(nodeId);
      if (stored === undefined) return undefined;
      const record: Record<string, unknown> = {};
      for (const slot of SLOTS) {
        const entry = stored[slot];
        if (!entry) continue;
        const privateKey = await phoneKeys.getItem(entry.key.privateKeyRef);
        if (privateKey === null) throw new Error("stored Pen key is missing");
        record[slot] = { ...entry, key: { privateKey, publicKey: entry.key.publicKey } };
      }
      return record as PairingRecord;
    },
    save: (nodeId, record) => write(async () => {
      const before = refsOf(await readStored(nodeId));
      const stored: StoredRecord = {};
      const newKeys: Array<[string, string]> = [];
      for (const slot of SLOTS) {
        const entry = record[slot];
        if (!entry) continue;
        const privateKeyRef = keyRef(entry.key.publicKey);
        if (!before.has(privateKeyRef)) newKeys.push([privateKeyRef, entry.key.privateKey]);
        stored[slot] = { ...entry, key: { publicKey: entry.key.publicKey, privateKeyRef } };
      }
      const value = JSON.stringify(stored);
      // A record that cannot be stored leaves no key item behind.
      await items.check(nodeId, value);
      for (const [ref, privateKey] of newKeys) await phoneKeys.setItem(ref, privateKey);
      await items.set(nodeId, value);
      const after = refsOf(stored);
      await sweep([...before].filter((ref) => !after.has(ref)));
    }),
    remove: (nodeId) => write(async () => {
      const before = refsOf(await readStored(nodeId));
      await items.remove(nodeId);
      await sweep(before);
    }),
  };
  return {
    store,
    ids: () => items.ids(),
    pendingNodeIds: async (machineKeyRefs) => {
      const pending: string[] = [];
      for (const nodeId of await items.ids()) {
        const record = await readStored(nodeId);
        const currentRef = record?.current?.key.privateKeyRef;
        const promotionInterrupted = currentRef !== undefined && !record?.pending
          && !machineKeyRefs.get(nodeId)?.includes(currentRef);
        if (record?.pending?.stage === "post-202" || promotionInterrupted) pending.push(nodeId);
      }
      return pending;
    },
    sweep: (candidates) => write(() => sweep(candidates)),
  };
}

export interface PenIdentityTarget { nodeId: string; noisePub: string; relays: readonly string[]; direct?: readonly string[]; phoneKeyRef: string }
export interface PenMachineIdentity { environmentId: string; label: string; phoneId: string }

export interface PenPairingOptions {
  native: PenPairingNative;
  /** Pairing records and machines, one item per node. */
  storage: SecureItems;
  /** The Noise private keys under goat.pen.key.<publicKey>, the store native reads a machine's phoneKeyRef from. */
  phoneKeys: SecureItems;
  register(target: Goat2PenConnectionTarget): Promise<void>;
  /**
   * Dials the machine with the stored key and reads the host's first frame (phone_hello: environmentId, label,
   * phoneId), closing the socket after. Fills a machine whose pairing 200 was lost; without it such a machine stays
   * pending until the host names it.
   */
  readIdentity?: (machine: PenIdentityTarget) => Promise<PenMachineIdentity>;
  random: Random;
  clock: Clock;
  device: PairingDeps["device"];
  show(view: PairingView): void;
  relays?: () => Promise<readonly string[]>;
  requestId(): string;
}

/** The native pairing bridge supplies the handshake hash; the v1 flow owns all transitions. */
export function createPenPairing(options: PenPairingOptions) {
  const filter = async (relays: readonly string[], direct?: readonly string[]) =>
    allowedPenRelays(await (options.relays ?? loadPenRelays)(), relays, direct);
  const directOf = (direct?: readonly string[]) => (direct !== undefined && direct.length > 0 ? { direct: [...direct] } : {});
  const machines = createPenMachines(options.storage, options.register, filter);
  let keys = pairingStores.get(options.storage);
  if (!keys) {
    // A key an account approval set aside (previousPhoneKeyRef) is still in use: signing out restores it.
    keys = createPairingKeys(options.storage, options.phoneKeys, async () =>
      (await machines.list()).flatMap((machine) =>
        machine.previousPhoneKeyRef ? [machine.phoneKeyRef, machine.previousPhoneKeyRef] : [machine.phoneKeyRef]));
    pairingStores.set(options.storage, keys);
  }
  const pairingKeys = keys;
  const pairingStore = pairingKeys.store;
  let identity: Identity | undefined;
  let probedKey: Uint8Array | undefined;
  let refusedAtDial = false;
  // The dial answered: a later failure (a bad handshake hash) is not a network problem, so it keeps v1's reason.
  let dialAnswered = false;
  let unreachableReason: string | undefined;
  let closing: Promise<void> = Promise.resolve();
  let closeFailed = false;
  let cancelled = false;
  // The running attempt's guard: cancelActivePairing cancels it, so a dial still waiting in the bridge never reaches Go.
  let dialGuard = createPairDialGuard();
  let activeNodeId: string | null = null;
  let lastNodeId: string | null = null;
  let activePairingId: string | null = null;
  let activePairSubmitted = false;
  let activePairPromise: Promise<PairingView | undefined> | null = null;
  const closePromiseById = new Map<string, Promise<void>>();
  const cancelPromiseById = new Map<string, Promise<void>>();
  const cancelRemotePairing = (pairingId: string): Promise<void> => {
    const existing = cancelPromiseById.get(pairingId);
    if (existing) return existing;
    const p = options.native
      .pairRequest(pairingId, "POST", "/api/pen/pair/cancel", "", PAIR_CANCEL_TIMEOUT_MS)
      .then(() => undefined)
      .catch(() => undefined);
    cancelPromiseById.set(pairingId, p);
    return p;
  };
  const closePairingStream = (pairingId: string, sendCancel: boolean): Promise<void> => {
    const existing = closePromiseById.get(pairingId);
    if (existing) return existing;
    if (activePairingId === pairingId) {
      activePairingId = null;
      activePairSubmitted = false;
    }
    const p = (async () => {
      if (sendCancel) await cancelRemotePairing(pairingId);
      await options.native.closePairing(pairingId).catch(() => {
        if (!cancelled) closeFailed = true;
      });
    })().finally(() => {
      closePromiseById.delete(pairingId);
      cancelPromiseById.delete(pairingId);
    });
    closePromiseById.set(pairingId, p);
    closing = p;
    return p;
  };
  // Tracked timers from checking()'s sleep/deadline so cancelActivePairing wakes checking() immediately after discard.
  const activeTimers = new Set<{ readonly cancel: () => void; readonly fire: () => void }>();
  const wrappedClock: Clock = {
    now: () => options.clock.now(),
    setTimer(ms, fn) {
      let fired = false;
      const entry = {
        cancel() {
          if (fired) return;
          fired = true;
          activeTimers.delete(entry);
          inner.cancel();
        },
        fire() {
          if (fired) return;
          fired = true;
          activeTimers.delete(entry);
          inner.cancel();
          fn();
        },
      };
      const inner = options.clock.setTimer(ms, () => {
        if (fired) return;
        fired = true;
        activeTimers.delete(entry);
        fn();
      });
      activeTimers.add(entry);
      if (cancelled) queueMicrotask(entry.fire);
      return { cancel: entry.cancel };
    },
  };
  const flushTimers = () => {
    for (const timer of [...activeTimers]) timer.fire();
  };
  const explain = (view: PairingView): PairingView => {
    if (view.tag !== "not-paired") return view;
    if (refusedAtDial) return { tag: "not-paired", reason: REFUSED_INVITE };
    return view.reason === UNREACHABLE && unreachableReason !== undefined && !dialAnswered ? { tag: "not-paired", reason: unreachableReason } : view;
  };
  const deps: PairingDeps = {
    store: pairingStore, random: options.random, clock: wrappedClock, device: pairingDevice(options.device),
    show: (view) => { if (!cancelled && view.tag !== "paired") options.show(explain(view)); },
    async openPairing({ qr, key }) {
      if (cancelled) throw new Error("pairing cancelled");
      const guard = dialGuard;
      // inviteId/psk from v1's flow use v1's "pen/1" labels; Pen 2 derives both in Go from the raw invite secret.
      let opened: Awaited<ReturnType<NativePen["pair"]>>;
      try {
        opened = await options.native.pair({
          nodeId: qr.nodeId, noisePub: toBase64Url(qr.serverNoisePub), relays: [...qr.relays],
          ...directOf(qr.direct),
          noiseKey: toBase64Url(key.privateKey), inviteSecret: toBase64Url(qr.secret),
          service: "goat2", timeoutMs: 120000, requestId: options.requestId(),
        }, guard);
      } catch (error) {
        if (error instanceof PairDialCancelledError) throw error;
        refusedAtDial = refusedByNode(error);
        throw error;
      }
      activePairingId = opened.pairingId;
      if (cancelled) {
        activePairingId = null;
        await options.native.closePairing(opened.pairingId).catch(() => undefined);
        throw new Error("pairing cancelled");
      }
      dialAnswered = true;
      const hash = fromBase64Url(opened.handshakeHash);
      if (hash === null || hash.length !== 32) {
        activePairingId = null;
        await options.native.closePairing(opened.pairingId);
        throw new Error("invalid Pen handshake hash");
      }
      const response = async (method: "GET" | "POST", path: string, body: string): Promise<PairResponse> => {
        if (cancelled) throw new Error("pairing cancelled");
        const result = await options.native.pairRequest(opened.pairingId, method, path, body, PAIR_REQUEST_TIMEOUT_MS);
        // Once cancelled is set, reject every response (including 200) still inside the wrapper.
        // Only a 200 that already returned into promoteAttempt before cancel still commits.
        if (cancelled) throw new Error("pairing cancelled");
        if (result.status === 202 || result.status === 204) return { status: result.status };
        if (result.status === 409) {
          let body: unknown;
          try { body = JSON.parse(result.body); } catch { throw new Error("invalid pairing refusal"); }
          if (body === null || typeof body !== "object" || typeof (body as Record<string, unknown>).reason !== "string") throw new Error("invalid pairing refusal");
          const reason = (body as { reason: string }).reason;
          return { status: 409, reason: KNOWN_REFUSALS.has(reason) ? reason : REFUSED_PAIRING };
        }
        if (result.status === 200) {
          let parsed: unknown;
          try { parsed = JSON.parse(result.body); } catch { throw new Error("invalid pairing response"); }
          if (parsed === null || typeof parsed !== "object") throw new Error("invalid pairing response");
          const value = parsed as Record<string, unknown>;
          if (typeof value.deviceId !== "string" || !value.deviceId || typeof value.environmentId !== "string" || !value.environmentId || typeof value.label !== "string" || !value.label.trim()) throw new Error("invalid pairing response");
          identity = { deviceId: value.deviceId, environmentId: value.environmentId, label: value.label };
          return { status: 200, ...identity };
        }
        throw new Error("unexpected pairing response");
      };
      return {
        handshakeHash: hash,
        request: (body) => {
          activePairSubmitted = true;
          return response("POST", "/api/pen/pair", JSON.stringify(body));
        },
        poll: () => response("GET", "/api/pen/pair/result", ""),
        cancel: () => cancelRemotePairing(opened.pairingId),
        close: () => {
          void closePairingStream(opened.pairingId, cancelled && activePairSubmitted);
        },
      };
    },
    async probe({ server, key }) {
      if (cancelled) return { issued: false };
      const guard = dialGuard;
      let socket: string;
      try {
        socket = await options.native.openSocket({ nodeId: server.nodeId, noisePub: server.noisePub,
          relays: await filter(server.relays, server.direct), ...directOf(server.direct),
          noiseKey: toBase64Url(key.privateKey), service: "goat2",
          path: "/ws", timeoutMs: 30000, requestId: options.requestId(), purpose: "pairing" }, guard);
      } catch (error) {
        if (error instanceof PairDialCancelledError || cancelled) return { issued: false };
        if (refusedByNode(error)) return { issued: false };
        throw new Error("Pen probe failed");
      }
      await options.native.closeSocket(socket, 1000, "");
      if (cancelled) return { issued: false };
      probedKey = key.publicKey;
      return { issued: true };
    },
  };
  const persistPaired = async (nodeId: string, view: PairingView) => {
    if (view.tag !== "paired") return view;
    const current = (await pairingStore.load(nodeId))?.current;
    if (!current) throw new Error("paired Pen key is unavailable");
    // The pairing store already holds the key under this item: load() just read it from there.
    const phoneKeyRef = keyRef(current.key.publicKey);
    const relays = await filter(current.server.relays, current.server.direct);
    const existing = await machines.load(nodeId);
    const retained = existing?.phoneKeyRef === phoneKeyRef ? existing : undefined;
    await machines.put({ ...retained, ...current.server, relays, phoneKeyRef, pairedAt: retained?.pairedAt ?? options.clock.now(),
      ...(current.deviceId === null ? {} : { deviceId: current.deviceId }) });
    // The machine's earlier key goes once no pairing record keeps it either (a replacement keeps it as previous).
    if (existing && existing.phoneKeyRef !== phoneKeyRef) await pairingKeys.sweep([existing.phoneKeyRef]);
    const knownIdentity = identity ?? (retained?.environmentId && retained.label
      ? { environmentId: retained.environmentId, label: retained.label }
      : undefined);
    const savedView = { ...view, machineNodeId: nodeId };
    if (knownIdentity) {
      await machines.completeMachineIdentity(nodeId, knownIdentity, phoneKeyRef);
      if (probedKey) await noteSessionIssued({ store: pairingStore }, nodeId, probedKey);
      options.show(savedView);
      return savedView;
    }
    // A pairing whose 200 was lost: the probe proved the key, so the phone is paired now. The machine's name comes
    // from the host's phone_hello afterwards, outside the pairing's busy flag (the write queues serialize it).
    options.show(savedView);
    const issued = probedKey;
    identifying = identify({ nodeId, noisePub: current.server.noisePub, relays, ...directOf(current.server.direct), phoneKeyRef }, issued);
    return savedView;
  };
  type IdentityOutcome = "completed" | "pending" | "refused";
  /**
   * Asks the host for the machine's phone_hello and records the result: completed (identity stored, target
   * registered), refused (the node answered that GOAT there no longer lists this phone: removed or replaced;
   * recorded on the machine so recovery stops dialling it and the UI can offer to pair again) or pending
   * (no hook, unreachable, a plain 4401 or GOAT not registered with Pen right now, a bad first frame or a store
   * failure: retried on the next recovery).
   */
  const identify = async (target: PenIdentityTarget, issuedKey?: Uint8Array, revalidating = false): Promise<IdentityOutcome> => {
    let outcome: IdentityOutcome = "pending";
    let phoneId: string | undefined;
    if (options.readIdentity) {
      try {
        const hello = await options.readIdentity(target);
        // The answer counts only for the key it came through: a re-pairing may have replaced it meanwhile.
        if (!revalidating) {
          await machines.completeMachineIdentity(target.nodeId, { environmentId: hello.environmentId, label: hello.label }, target.phoneKeyRef);
        }
        phoneId = hello.phoneId;
        outcome = "completed";
      } catch (error) {
        if (unlistedByNode(error)) {
          try { if (await machines.markRefused(target.nodeId, options.clock.now(), target.phoneKeyRef)) outcome = "refused"; } catch { /* stays pending */ }
        }
      }
    }
    if (issuedKey) {
      // phone_hello.phoneId is the pairing 200's deviceId (R-D; contract subscribe.rs, phones.rs:776,821).
      try { await noteSessionIssued({ store: pairingStore }, target.nodeId, issuedKey, phoneId); } catch { /* the next session notes it */ }
    }
    return outcome;
  };
  let identifying: Promise<IdentityOutcome> | undefined;
  const listPendingNodeIds = async () => {
    const machineKeyRefs = new Map((await machines.list()).map((machine) => [
      machine.nodeId,
      machine.previousPhoneKeyRef ? [machine.phoneKeyRef, machine.previousPhoneKeyRef] : [machine.phoneKeyRef],
    ]));
    return pairingKeys.pendingNodeIds(machineKeyRefs);
  };

  return {
    machines: {
      async list() { try { return await machines.list(); } catch { throw new Error("could not load Pen machines"); } },
      async load(nodeId: string) { try { return await machines.load(nodeId); } catch { throw new Error("could not load Pen machine"); } },
      /** Part 8 TS-4: the routes the person added for a machine; its refusal message says why a route was not taken. */
      setManualDirect: (nodeId: string, routes: readonly string[]) => machines.setManualDirect(nodeId, routes),
    },
    /**
     * Asks each stored machine that still lacks its identity (saved after a lost 200) and was not refused for its
     * phone_hello, one at a time. It holds no busy flag (a pairing can start meanwhile); concurrent calls share one run.
     */
    recoverMachineIdentities(): Promise<Array<{ nodeId: string; outcome: IdentityOutcome }>> {
      const running = recoveries.get(options.storage);
      if (running) return running;
      const run = (async () => {
        let pending: Awaited<ReturnType<typeof machines.list>>;
        try { pending = (await machines.list()).filter((machine) => (!machine.environmentId || !machine.label) && machine.refusedAt === undefined); }
        catch { throw new Error("could not load Pen machines"); }
        const results: Array<{ nodeId: string; outcome: IdentityOutcome }> = [];
        for (const machine of pending) results.push({ nodeId: machine.nodeId, outcome: await identify(machine) });
        return results;
      })().finally(() => recoveries.delete(options.storage));
      recoveries.set(options.storage, run);
      return run;
    },
    /** A refused live socket can carry an ambiguous 4401. Ask the host using the same saved phone key. */
    async revalidateMachineIdentity(nodeId: string, phoneKeyRef: string): Promise<IdentityOutcome> {
      const machine = await machines.load(nodeId);
      if (!machine || machine.phoneKeyRef !== phoneKeyRef || machine.refusedAt !== undefined) return "pending";
      return identify({ ...machine, direct: penMachineDirect(machine) }, undefined, true);
    },
    /** Settles once the identity read started by the last lost-200 pairing has finished (tests, and a UI that waits). */
    async identified(): Promise<IdentityOutcome | undefined> { return identifying; },
    async pairingNodeIds() {
      try { return await pairingKeys.ids(); } catch { throw new Error("could not load Pen pairings"); }
    },
    async pair(input: string | Uint8Array): Promise<PairingView> {
      if (pairingBusy.has(options.storage)) throw new PenPairingBusyError();
      pairingBusy.add(options.storage);
      cancelled = false;
      dialGuard = createPairDialGuard();
      activeNodeId = null;
      activePairingId = null;
      activePairSubmitted = false;
      const run = (async (): Promise<PairingView> => {
        try {
          const compiledRelays = await (options.relays ?? loadPenRelays)();
          if (cancelled) return { tag: "superseded" };
          const qr = decodeMobilePenPairQr(input, { nowSeconds: Math.floor(options.clock.now() / 1000), compiledRelays });
          // Stored synchronously right after decode and before runPairing so a cancel during dial never skips discard.
          activeNodeId = qr.nodeId;
          lastNodeId = qr.nodeId;
          identity = undefined;
          probedKey = undefined;
          refusedAtDial = false;
          dialAnswered = false;
          unreachableReason = qr.relays.length === 0 ? relaylessUnreachableReason(qr.direct) : undefined;
          closeFailed = false;
          closing = Promise.resolve();
          const view = await runPairing(deps, qr);
          await closing;
          if (closeFailed && !cancelled) throw new Error("could not close Pen pairing");
          return await persistPaired(qr.nodeId, explain(view));
        } catch (error) {
          if (cancelled) return { tag: "superseded" };
          if (error instanceof Error && error.message === "this build has no Pen relay list") throw error;
          if (error instanceof PenError && error.code.startsWith("qr/")) throw toPenPairingDecodeError(error);
          throw new Error("Pen pairing failed");
        } finally {
          activeNodeId = null;
          activePairingId = null;
          activePairSubmitted = false;
          activePairPromise = null;
          pairingBusy.delete(options.storage);
        }
      })();
      activePairPromise = run;
      return run;
    },
    /**
     * Cancels an active pairing attempt cleanly. Always runs `discardPairing` before `closePairing` when
     * `discardPending` is true so `checking()` exits as `superseded` immediately instead of polling for 10 min.
     * Leaves `pairingBusy` held until the original `pair()` settles in `finally`.
     * Residual: if `promoteAttempt`'s `update()` already committed a 200 before discard queued, the pairing commits.
     */
    async cancelActivePairing(cancelOptions?: { readonly discardPending?: boolean }): Promise<void> {
      cancelled = true;
      dialGuard.cancel();
      const nodeId = activeNodeId ?? lastNodeId;
      const pairingId = activePairingId;
      const wasSubmitted = activePairSubmitted;
      const pendingPromise = activePairPromise;
      if (cancelOptions?.discardPending && nodeId !== null) {
        await discardPairing(deps, nodeId).catch(() => undefined);
      }
      // Wake any checking() sleep/deadline timers now that pending has been discarded so pair() exits immediately.
      flushTimers();
      if (pairingId !== null) {
        await closePairingStream(pairingId, wasSubmitted);
      }
      if (pendingPromise !== null) {
        await pendingPromise.catch(() => undefined);
      }
    },
    /** Discards a stuck pending pairing record (e.g. `pending-unresolved` or `not-confirmed`) for `nodeId` or the last QR's node. */
    async discardPending(nodeId?: string): Promise<PairingView | undefined> {
      const target = nodeId ?? activeNodeId ?? lastNodeId;
      if (target === null || !validNodeId(target)) return undefined;
      if (!pairingBusy.has(options.storage)) {
        const record = await pairingStore.load(target);
        if (record?.current && !record.pending && (await listPendingNodeIds()).includes(target)) {
          if (record.previous) await pairingStore.save(target, { current: record.previous });
          else await pairingStore.remove(target);
          return { tag: "discarded" };
        }
      }
      return await discardPairing(deps, target);
    },
    listPendingNodeIds,
    async resume(nodeId: string): Promise<PairingView | undefined> {
      if (!validNodeId(nodeId)) throw new Error("invalid Pen node id");
      if (pairingBusy.has(options.storage)) throw new PenPairingBusyError();
      pairingBusy.add(options.storage);
      cancelled = false;
      dialGuard = createPairDialGuard();
      activeNodeId = lastNodeId = nodeId;
      identity = undefined;
      probedKey = undefined;
      refusedAtDial = false;
      dialAnswered = false;
      unreachableReason = undefined;
      const run = (async () => {
        try {
          const view = await resumePairing(deps, nodeId);
          return view === undefined ? undefined : await persistPaired(nodeId, explain(view));
        } catch { throw new Error("Pen pairing recovery failed"); }
        finally {
          activeNodeId = null;
          activePairPromise = null;
          pairingBusy.delete(options.storage);
        }
      })();
      activePairPromise = run;
      return run;
    },
    async completeMachineIdentity(nodeId: string, value: { environmentId: string; label: string }) {
      if (!validNodeId(nodeId)) throw new Error("invalid Pen node id");
      if (pairingBusy.has(options.storage)) throw new PenPairingBusyError();
      pairingBusy.add(options.storage);
      try { return await machines.completeMachineIdentity(nodeId, value); }
      catch { throw new Error("could not complete Pen machine identity"); }
      finally { pairingBusy.delete(options.storage); }
    },
    async registerAccountApprovedMachine(params: {
      readonly nodeId: string;
      readonly noisePub: string;
      readonly relays: readonly string[];
      readonly fallbackLabel: string;
      readonly phoneKeyRef: string;
      readonly isSessionCurrent?: () => boolean;
    }) {
      if (!validNodeId(params.nodeId)) throw new Error("invalid Pen node id");
      if (!options.readIdentity) throw new Error("machine identity reader is unavailable");
      if (params.isSessionCurrent && !params.isSessionCurrent()) return;
      if (pairingBusy.has(options.storage)) throw new PenPairingBusyError();
      pairingBusy.add(options.storage);
      try {
        const relays = await filter(params.relays);
        if (params.isSessionCurrent && !params.isSessionCurrent()) return;
        const hello = await options.readIdentity({
          nodeId: params.nodeId,
          noisePub: params.noisePub,
          relays,
          phoneKeyRef: params.phoneKeyRef,
        });
        if (params.isSessionCurrent && !params.isSessionCurrent()) return;
        await machines.putCompletedMachine(
          {
            nodeId: params.nodeId,
            noisePub: params.noisePub,
            relays,
            phoneKeyRef: params.phoneKeyRef,
            pairedAt: options.clock.now(),
          },
          {
            environmentId: hello.environmentId,
            label: hello.label?.trim() || params.fallbackLabel,
          },
          params.isSessionCurrent,
        );
      } finally {
        pairingBusy.delete(options.storage);
      }
    },
    async noteMachineSession(nodeId: string, phoneKeyRef: string, deviceId?: string) {
      if (!validNodeId(nodeId)) throw new Error("invalid Pen node id");
      try {
        const key = phoneKeyRef.startsWith(PEN_KEY_PREFIX) ? fromBase64Url(phoneKeyRef.slice(PEN_KEY_PREFIX.length)) : null;
        if (!key || key.length !== 32) throw new Error("key unavailable");
        await noteSessionIssued({ store: pairingStore }, nodeId, key, deviceId);
      } catch { throw new Error("could not record Pen machine session"); }
    },
    /**
     * Forgets the machines an account approved for this phone (stored with the account's phone key) when the account
     * signs out, so no record keeps pointing at the deleted key. Machines paired with their own keys stay, and one
     * the phone paired itself before the approval goes back to its own key.
     */
    async removeAccountApprovedMachines(
      phoneKeyRef: string,
      forgetDirectAddrs?: (nodeIds: readonly string[], storedBeforeMs: number) => Promise<void>,
    ): Promise<{ readonly removed: readonly string[]; readonly restored: readonly string[]; readonly hintsForgotten?: boolean }> {
      try {
        const outcome = await machines.removeByPhoneKeyRef(phoneKeyRef, forgetDirectAddrs);
        return {
          removed: outcome.removed.map((machine) => machine.nodeId),
          restored: outcome.restored.map((machine) => machine.nodeId),
          ...("hintsForgotten" in outcome ? { hintsForgotten: outcome.hintsForgotten } : {}),
        };
      }
      catch { throw new Error("could not remove the account's Pen machines"); }
    },
  };
}
