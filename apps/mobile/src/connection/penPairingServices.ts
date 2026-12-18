import type {
  AccountPhoneAdmitOptions,
  AccountPhoneAdmitResult,
  AccountRoomKeyFetchResult,
  AccountRoomNetworkState,
  AccountRoomPresenceSnapshot,
  MobileDeviceLoginStartOptions,
  MobileDeviceLoginStartResult,
  MobileDeviceTokenPollOptions,
  MobileDeviceTokenPollResult,
  NodeOptions,
  PairOptions,
  RegisterPushDeviceOptions,
  SocketOptions,
  SubscribeAccountRoomOptions,
  UnregisterPushDeviceOptions,
} from "./penNativeTypes";
import {
  beginPenServiceOperation,
  isPenServiceActivationCurrent,
  isPenServicesForeground,
  isPenServicesReloading,
  PEN_SERVICE_RUST_VERSION,
  penServiceUnavailable,
  settlePenServiceOperation,
  subscribePenServiceLifecycle,
  type PenServiceLifecycleEvent,
  type PenServiceOutcome,
  type PenServiceTicket,
} from "../lib/penServicesSwitch";
import { loadExpo } from "../native/lazyNativeModules";
import {
  freeRustHttpSlotsBeforeDial,
  PairDialCancelledError,
  untilCancelled,
  type PairDialGuard,
} from "./penPhoneSlots";
import { relayOriginKey } from "./penRelays";

/**
 * The pairing service group (goat.mobile.pen_services.v1 group "pairing", L2-A-wire) on Rust (GoatPenRs.Pairing): service
 * invite pairing and its Checking probe, the machine identity read, device and Apple login, account admission, the room
 * key, the account room and push. Mobile Pen L3-A: Rust is the only backend (no GoatPen call anywhere here).
 *
 * - Every operation takes a ticket right before it dispatches. A ticket that is not Rust (a binary without the group,
 *   a reload in progress) runs nothing and rejects with ERR_PEN_RS_UNAVAILABLE. A Rust fault (ERR_PEN_RS_FAULT, a missing
 *   native function) settles "fatal", which retires the group's activation. A result whose ticket comes back "stale" is
 *   dropped: what it opened is released and the call rejects with ERR_PEN_STALE.
 * - A Rust handle (pairing stream, account room) belongs to the activation it opened under: each later operation takes
 *   a ticket that must be Rust with that activation, and every retirement (background, reload, fatal) releases the
 *   group's Rust handles at once. Releasing (close, stop) never takes a ticket.
 * - Account rooms are virtual handles that run only while the app is in the foreground and no reload is pending (checked
 *   right before each native subscribe). A released room stays as a suspended handle and asks the session to start again
 *   (onAccountRoomEnded) once, at the next eligible edge; after a fatal retirement it waits for the next lifecycle or
 *   network edge instead of restarting at once. The facade keeps no credentials.
 */

/** GoatPenRs.Pairing's functions (ios/GoatPenRs+Pairing.swift, android/.../GoatPenRsPairing.kt), one options object each. */
export interface PairingRustNative {
  version(): number;
  newIdentity(): Promise<{ noiseKey: string; noisePub: string; signPub: string; nodeId: string }>;
  identityFromNoiseKey(options: { noiseKey: string }): Promise<{ noisePub: string; signPub: string; nodeId: string }>;
  compiledRelays(): Promise<string[]>;
  pairOpen(options: Record<string, unknown>): Promise<{ pairingId: string; code: string; sas: string; handshakeHash: string }>;
  pairRequest(options: Record<string, unknown>): Promise<{ status: number; body: string }>;
  pairClose(options: { pairingId: string }): Promise<void>;
  pairProbe(options: Record<string, unknown>): Promise<boolean>;
  readFirstFrame(options: Record<string, unknown>): Promise<string>;
  startDeviceLogin(options: Record<string, unknown>): Promise<string>;
  pollDeviceToken(options: Record<string, unknown>): Promise<string>;
  signInWithApple(options: Record<string, unknown>): Promise<string>;
  requestAccountPhoneAdmit(options: Record<string, unknown>): Promise<string>;
  fetchAccountRoomKey(options: Record<string, unknown>): Promise<string>;
  subscribeAccountRoom(options: Record<string, unknown>): Promise<string>;
  updateAccountRoomNetworkState(options: { roomId: string; state: string }): Promise<void>;
  stopAccountRoom(options: { roomId: string }): Promise<void>;
  registerPushDevice(options: Record<string, unknown>): Promise<{ deviceId: string; statusCode: number; registered: boolean; registeredAtMs: number }>;
  unregisterPushDevice(options: Record<string, unknown>): Promise<void>;
}

type PenTypes = import("./penNativeTypes").PenPairingModule;
type Subscription = { remove(): void };
type RustEventName = "onPairingAccountRoomPresence" | "onPairingAccountRoomState" | "onPairingAccountRoomError";

export interface PenPairingServicesDependencies {
  /** Resolves the native module once (GoatPenRs); every call awaits it before it dispatches. */
  readonly prepare: () => Promise<void>;
  /** GoatPenRs.Pairing, or null where GoatPenRs is not linked. */
  readonly rust: () => PairingRustNative | null;
  /** GoatPenRs's event emitter (the Pairing room events). */
  readonly rustEvents: () => { addListener(name: RustEventName, listener: (event: Record<string, unknown>) => void): Subscription } | null;
  /**
   * A node's direct candidates beside its own: LAN discovery's live ones and the identity-bound addresses the node told
   * this phone on earlier sessions (penShell.ts goFreeDirectCandidates). Absent: none.
   */
  readonly directCandidates?: (nodeId: string, noisePub: string) => Promise<PenDialCandidates>;
}

export interface PenDialCandidates {
  readonly lan: readonly string[];
  readonly cached: readonly string[];
  /** The relays the node told this phone on earlier sessions (identity-bound, same snapshot as `cached`); absent: none. */
  readonly cachedRelays?: readonly string[];
}

/** At most this many direct candidates per pairing dial (crates/goat2-client-ffi pen_pairing_ffi.rs MAX_PEN_SERVICE_DIRECT). */
export const MAX_PAIRING_DIRECT_CANDIDATES = 16;

/**
 * LAN discovery's candidates, then the node's own (pairing QR v2), then the ones it told this phone on earlier sessions,
 * each once and at most {@link MAX_PAIRING_DIRECT_CANDIDATES}: the order GoatPen built every pairing dial in
 * (PenbridgeNodeWithDirectHints). Each still has to pass the Noise handshake, and the relays stay in the race.
 */
export function mergePairingDirect(found: PenDialCandidates, own: readonly string[]): string[] {
  return [...new Set([...found.lan, ...own, ...found.cached])].slice(0, MAX_PAIRING_DIRECT_CANDIDATES);
}

/**
 * The relays the node told this phone on earlier sessions first, then the saved ones, each relay once by its origin (a
 * trailing slash or the wss/https spelling ignored, the first spelling kept): CONTRACT "Relay refresh (v1.11)", as
 * GoatPen built every pairing dial (the Go phone client's NodeFromSharedHints). The hint store keeps only relays on this build's
 * allowlist, and the Rust dialer enforces it again.
 */
export function mergePairingRelays(cached: readonly string[], saved: readonly string[]): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const url of [...cached, ...saved]) {
    const key = relayOriginKey(url);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(url);
  }
  return out;
}

export const ERR_PEN_STALE = "ERR_PEN_STALE";
const ERR_PEN_RS_FAULT = "ERR_PEN_RS_FAULT";
const MAX_PENDING_ROOM_EVENTS = 64;
const MAX_PENDING_RUST_ROOMS = 16;

function staleError(): Error {
  return Object.assign(new Error(ERR_PEN_STALE + ": the pairing service result is no longer current"), { code: ERR_PEN_STALE });
}

/** A native facility this binary should have (GoatPenRs events) is missing or failed: a fault. */
function facilityFault(): Error {
  return Object.assign(new Error(ERR_PEN_RS_FAULT + ": GoatPenRs pairing events are unavailable"), { code: ERR_PEN_RS_FAULT });
}

/** A Rust fault (or a function the binary lacks) retires the group's activation. */
function outcomeOf(error: unknown): PenServiceOutcome {
  if (error instanceof TypeError) return "fatal";
  // A cancelled attempt or an activation that retired while a dial waited is no Rust failure.
  if (error instanceof PairDialCancelledError) return "ok";
  const code = typeof error === "object" && error !== null ? (error as { code?: unknown }).code : undefined;
  return code === ERR_PEN_RS_FAULT ? "fatal" : code === ERR_PEN_STALE ? "ok" : "error";
}

function dialOptions(options: NodeOptions): Record<string, unknown> {
  return {
    nodeId: options.nodeId, noisePub: options.noisePub, noiseKey: options.noiseKey, relays: [...options.relays],
    direct: [...(options.direct ?? [])], service: options.service || "goat2", timeoutMs: options.timeoutMs,
  };
}

export type AccountRoomEndedEvent = { readonly roomId: string };
type RoomEventMap = {
  presence: { roomId: string; snapshotJson: string; snapshot?: AccountRoomPresenceSnapshot };
  state: { roomId: string; state: string };
  error: { roomId: string; message: string };
  ended: AccountRoomEndedEvent;
};
type RoomEventKind = keyof RoomEventMap;
const ROOM_EVENT_KINDS: readonly RoomEventKind[] = ["presence", "state", "error", "ended"];

interface Room {
  readonly id: string;
  backend: "rust" | "none";
  nativeId: string | null;
  activation: number | null;
  /** Waiting for a restart: its backend room was released (or never started) and the session has to start again. */
  suspended: boolean;
  /** onAccountRoomEnded was sent for this suspension. */
  endedSent: boolean;
  stopped: boolean;
  readonly listeners: { [K in RoomEventKind]: Set<(event: RoomEventMap[K]) => void> };
  readonly queues: { [K in RoomEventKind]: Array<RoomEventMap[K]> };
}

interface RustStream {
  readonly nativeId: string;
  readonly activation: number | null;
}

function parseSnapshot(json: string): AccountRoomPresenceSnapshot | undefined {
  try {
    const parsed = JSON.parse(json) as AccountRoomPresenceSnapshot;
    return parsed && typeof parsed.accountId === "string" && Array.isArray(parsed.nodes) ? parsed : undefined;
  } catch {
    return undefined;
  }
}

/** The routing for one JS runtime (tests make their own with fake natives). */
export function createPenPairingServices(deps: PenPairingServicesDependencies) {
  let nextId = 0;
  const streams = new Map<string, RustStream>();
  const rooms = new Map<string, Room>();
  const roomsByRustId = new Map<string, Room>();
  /** Rust room events that arrived before their subscribe resolved, per native id (bounded). */
  const earlyRustEvents = new Map<string, Array<[RustEventName, Record<string, unknown>]>>();
  let rustEventSubscriptions: Subscription[] | null = null;
  let lifecycleInstalled = false;
  /** A fatal retirement holds room restarts until the next lifecycle or network edge (no immediate restart loop). */
  let restartHeld = false;

  /** The dial options of a node with its merged direct candidates and relays; a cancel while they load ends the dial. */
  async function dialWithCandidates(options: NodeOptions, guard?: PairDialGuard): Promise<Record<string, unknown>> {
    const found = deps.directCandidates
      ? await untilCancelled(deps.directCandidates(options.nodeId, options.noisePub), guard)
      : { lan: [], cached: [] };
    return {
      ...dialOptions(options),
      relays: mergePairingRelays(found.cachedRelays ?? [], options.relays),
      direct: mergePairingDirect(found, options.direct ?? []),
    };
  }

  // ---- Tickets ----

  async function routed<T>(
    rust: (native: PairingRustNative, ticket: PenServiceTicket) => Promise<T>,
    release?: (value: T, native: PairingRustNative) => unknown,
    guard?: PairDialGuard,
  ): Promise<T> {
    await deps.prepare();
    // A pairing attempt cancelled while the modules resolved dispatches nothing.
    if (guard?.cancelled()) throw new PairDialCancelledError();
    const ticket = beginPenServiceOperation("pairing");
    if (ticket.backend !== "rust") {
      settlePenServiceOperation(ticket, "ok");
      throw penServiceUnavailable("pairing", ticket.reason);
    }
    const native = deps.rust();
    if (!native) {
      // The launch saw version >= 1; a binary that lost the module mid-run is a fault. Nothing else can serve it.
      settlePenServiceOperation(ticket, "fatal");
      throw penServiceUnavailable("pairing", "native-missing");
    }
    // A switch subscriber may have retired the activation while the ticket was issued: never dispatch Rust then.
    if (!isPenServiceActivationCurrent("pairing", ticket.activationId)) {
      settlePenServiceOperation(ticket, "ok");
      throw staleError();
    }
    let value: T;
    try {
      value = await rust(native, ticket);
    } catch (error) {
      if (settlePenServiceOperation(ticket, outcomeOf(error)) !== "processed") throw staleError();
      throw error;
    }
    const settled = settlePenServiceOperation(ticket, "ok");
    // A handle is published only under a current activation (the settlement itself may have retired it).
    if (settled !== "processed" || (release && !isPenServiceActivationCurrent("pairing", ticket.activationId))) {
      try {
        await release?.(value, native);
      } catch {
        // Releasing is best effort; the native side also releases everything at teardown.
      }
      throw staleError();
    }
    return value;
  }

  /** One operation on a Rust handle opened under activation: its ticket must still be Rust with that activation. */
  async function onHandle<T>(activation: number | null, run: (native: PairingRustNative) => Promise<T>, invalidate: () => void): Promise<T> {
    await deps.prepare();
    const ticket = beginPenServiceOperation("pairing");
    const native = deps.rust();
    if (ticket.backend !== "rust" || ticket.activationId !== activation || !native ||
      !isPenServiceActivationCurrent("pairing", activation)) {
      settlePenServiceOperation(ticket, ticket.backend === "rust" ? (native ? "error" : "fatal") : "ok");
      invalidate();
      throw staleError();
    }
    let value: T;
    try {
      value = await run(native);
    } catch (error) {
      if (settlePenServiceOperation(ticket, outcomeOf(error)) !== "processed") throw staleError();
      throw error;
    }
    if (settlePenServiceOperation(ticket, "ok") !== "processed") {
      invalidate();
      throw staleError();
    }
    return value;
  }

  // ---- Lifecycle: retirements release Rust handles; active and restored edges ask suspended rooms to restart ----

  /** Whether a room may run now: foreground, no reload. Checked by the facade itself (the switch admits background work). */
  function roomEligible(): boolean {
    return isPenServicesForeground() && !isPenServicesReloading();
  }

  function eligibleForRestart(): boolean {
    return !restartHeld && roomEligible();
  }

  function installLifecycle(): void {
    if (lifecycleInstalled) return;
    lifecycleInstalled = true;
    subscribePenServiceLifecycle(onLifecycle);
  }

  function onLifecycle(event: PenServiceLifecycleEvent): void {
    retryRustRoomStops();
    if (event.kind === "restored" || event.kind === "active") {
      restartHeld = false;
      if (eligibleForRestart()) for (const room of rooms.values()) askRestart(room);
      return;
    }
    if (event.kind !== "retired" || event.group !== "pairing") return;
    // A fault retired the activation: rooms restart at the next edge, never in the same turn (a failing Rust room
    // cannot spin).
    if (event.reason === "fatal") restartHeld = true;
    for (const [id, stream] of [...streams]) {
      if (stream.activation === event.activationId) void releaseStream(id).catch(() => undefined);
    }
    for (const room of [...rooms.values()]) {
      if (!room.stopped && room.backend === "rust" && room.activation === event.activationId) {
        // Every restart waits for the next eligible edge (active, restored, a network update).
        suspendRoom(room);
      }
    }
  }

  // ---- Pairing streams, the probe and the identity read ----

  /** Close a Rust stream (idempotent): its id is forgotten at once, the native close is returned. */
  async function releaseStream(id: string): Promise<void> {
    const stream = streams.get(id);
    if (!stream) return;
    streams.delete(id);
    await deps.rust()?.pairClose({ pairingId: stream.nativeId });
  }

  /**
   * A Rust dial with a phone key takes a phone slot: the key's idle Rust HTTP sessions at the node give theirs back first
   * (as Go did, `socket.go:293`, `pairing.go:43`) for a listed session (the probe, the identity read; the Rust service
   * pairing frees them natively). The node's direct candidates load next (`dialWithCandidates`). The attempt and the
   * activation are checked after both waits and `dispatch` runs in the same synchronous step, so no cancel or retirement
   * falls between check and dial.
   */
  async function dialRustAfterSlots<T>(
    target: NodeOptions,
    ticket: PenServiceTicket,
    guard: PairDialGuard | undefined,
    session: "listed" | "service-pair",
    dispatch: (dial: Record<string, unknown>) => Promise<T>,
  ): Promise<T> {
    // The Rust service pairing frees Rust's natively; a listed session (the probe, the identity read) frees them here.
    if (session === "listed") await untilCancelled(freeRustHttpSlotsBeforeDial(target.noiseKey, target.nodeId), guard);
    const dial = await dialWithCandidates(target, guard);
    if (guard?.cancelled()) throw new PairDialCancelledError();
    if (!isPenServiceActivationCurrent("pairing", ticket.activationId)) throw staleError();
    return dispatch(dial);
  }

  /** The calls createPenPairing makes (penPairing.ts PenPairingNative), routed. */
  const pairingNative = {
    pair(options: PairOptions, guard?: PairDialGuard): ReturnType<PenTypes["pair"]> {
      installLifecycle();
      return routed(
        async (native, ticket) => {
          const opened = await dialRustAfterSlots(options, ticket, guard, "service-pair",
            (dial) => native.pairOpen({ ...dial, inviteSecret: options.inviteSecret }));
          const id = "rs-pair-" + String(++nextId);
          streams.set(id, { nativeId: opened.pairingId, activation: ticket.activationId });
          return { ...opened, pairingId: id };
        },
        (opened) => releaseStream(opened.pairingId),
        guard,
      );
    },
    pairRequest(id: string, method: "GET" | "POST", path: string, body: string, timeoutMs: number): Promise<{ status: number; body: string }> {
      const stream = streams.get(id);
      if (!stream) return Promise.reject(staleError());
      return onHandle(
        stream.activation,
        (native) => native.pairRequest({ pairingId: stream.nativeId, method, path, body, timeoutMs }),
        () => void releaseStream(id).catch(() => undefined),
      );
    },
    async closePairing(id: string): Promise<void> {
      // A failure reaches the caller (penPairing reports "could not close Pen pairing"); an unknown id has nothing open.
      await releaseStream(id);
    },
    openSocket(options: SocketOptions, guard?: PairDialGuard): Promise<string> {
      // Pairing opens sockets only for its Checking probe.
      if (options.purpose !== "pairing") return Promise.reject(penServiceUnavailable("pairing", "purpose"));
      return routed(
        async (native, ticket) => {
          if (!(await dialRustAfterSlots(options, ticket, guard, "listed",
            (dial) => native.pairProbe({ ...dial, path: options.path })))) {
            throw new Error("Pen probe: the key was not issued a session");
          }
          // Rust already closed the probe socket with 1000.
          return "rs-probe-" + String(++nextId);
        },
        undefined,
        guard,
      );
    },
    // Rust closed the probe socket with 1000 already; no other socket id comes from here.
    async closeSocket(_id: string, _code: number, _reason: string): Promise<void> {},
  };

  /** The machine's first frame (phone_hello) for a listed key, delivered to `read` as a socket that already holds it. */
  function readFirstFrame<T>(
    target: NodeOptions,
    read: (socket: { readyState: number; addEventListener: (type: string, fn: (event: { data?: unknown }) => void) => void; removeEventListener: (type: string, fn: (event: { data?: unknown }) => void) => void }) => Promise<T>,
  ): Promise<T> {
    return routed(async (native, ticket) => {
      const text = await dialRustAfterSlots(target, ticket, undefined, "listed",
        (dial) => native.readFirstFrame({ ...dial, path: "/ws" }));
      const listeners = new Set<(event: { data?: unknown }) => void>();
      const socket = {
        readyState: 1,
        addEventListener: (type: string, fn: (event: { data?: unknown }) => void) => { if (type === "message") listeners.add(fn); },
        removeEventListener: (type: string, fn: (event: { data?: unknown }) => void) => { if (type === "message") listeners.delete(fn); },
      };
      const out = read(socket);
      for (const fn of [...listeners]) fn({ data: text });
      return out;
    });
  }

  /** This build's relay list for pairing (Rust's copy of the checked-in files). */
  function loadPairingRelays(): Promise<readonly string[]> {
    return routed(async (native) => {
      const relays = await native.compiledRelays();
      if (!Array.isArray(relays) || relays.length === 0) throw new Error("this build has no Pen relay list");
      return relays;
    });
  }

  // ---- Login, Apple, admission, room key, identity ----

  const parse = <T>(raw: string): T => JSON.parse(raw) as T;

  function startMobileDeviceLogin(options: MobileDeviceLoginStartOptions): Promise<MobileDeviceLoginStartResult> {
    return routed(
      async (native) => parse(await native.startDeviceLogin({ ...options, timeoutMs: options.timeoutMs ?? 15_000 })),
    );
  }

  function pollMobileDeviceToken(options: MobileDeviceTokenPollOptions): Promise<MobileDeviceTokenPollResult> {
    return routed(
      async (native) => parse(await native.pollDeviceToken({ ...options, timeoutMs: options.timeoutMs ?? 15_000 })),
    );
  }

  /**
   * Whether this build can exchange an Apple credential (GoatPenRs.Pairing): the group at this JS's version, so an OTA
   * update on an older binary never shows the Apple sheet for an exchange that would then fail closed.
   */
  async function appleSignInAvailable(): Promise<boolean> {
    await deps.prepare();
    const native = deps.rust();
    if (typeof native?.signInWithApple !== "function") return false;
    try {
      return native.version() >= PEN_SERVICE_RUST_VERSION;
    } catch {
      return false;
    }
  }

  function exchangeAppleSignIn(options: Readonly<Record<string, string>>): Promise<string> {
    return routed((native) => native.signInWithApple({ ...options }));
  }

  function requestAccountPhoneAdmit(options: AccountPhoneAdmitOptions): Promise<AccountPhoneAdmitResult> {
    return routed(
      async (native, ticket) => {
        const dial = await dialWithCandidates(options);
        if (!isPenServiceActivationCurrent("pairing", ticket.activationId)) throw staleError();
        return parse(await native.requestAccountPhoneAdmit({
          ...dial, assertionJson: options.assertionJson, deviceName: options.deviceName, platform: options.platform,
        }));
      },
    );
  }

  function fetchAccountRoomKey(options: NodeOptions): Promise<AccountRoomKeyFetchResult> {
    return routed(
      async (native, ticket) => {
        const dial = await dialWithCandidates(options);
        if (!isPenServiceActivationCurrent("pairing", ticket.activationId)) throw staleError();
        return parse(await native.fetchAccountRoomKey(dial));
      },
    );
  }

  function newIdentity(): Promise<{ noiseKey: string; noisePub: string }> {
    return routed(
      async (native) => {
        const id = await native.newIdentity();
        return { noiseKey: id.noiseKey, noisePub: id.noisePub };
      },
    );
  }

  function signPubFromKey(noiseKey: string): Promise<string> {
    return routed(
      async (native) => (await native.identityFromNoiseKey({ noiseKey })).signPub,
    );
  }

  function noisePubFromKey(noiseKey: string): Promise<string> {
    return routed(
      async (native) => (await native.identityFromNoiseKey({ noiseKey })).noisePub,
    );
  }

  // ---- Push ----

  const pushNative = {
    registerPushDevice(options: RegisterPushDeviceOptions & { environment: "production" | "sandbox"; entitlement: string }) {
      return routed(
        (native) => native.registerPushDevice({ ...options }),
      );
    },
    unregisterPushDevice(options: UnregisterPushDeviceOptions & { entitlement: string }): Promise<void> {
      return routed(
        (native) => native.unregisterPushDevice({ ...options }),
      );
    },
  };

  // ---- Account rooms ----

  function deliver<K extends RoomEventKind>(room: Room, kind: K, event: RoomEventMap[K]): void {
    if (room.stopped) return;
    const listeners = room.listeners[kind];
    if (listeners.size > 0) {
      for (const listener of [...listeners]) listener(event);
      return;
    }
    const queue = room.queues[kind];
    if (queue.length >= MAX_PENDING_ROOM_EVENTS) queue.shift();
    queue.push(event);
  }

  function onRustEvent(name: RustEventName, raw: Record<string, unknown>): void {
    const nativeId = typeof raw.roomId === "string" ? raw.roomId : null;
    if (nativeId === null) return;
    const room = roomsByRustId.get(nativeId);
    if (!room) {
      // Before its subscribe resolved: keep a bounded few until it does (a released room's never resolve and age out).
      let queue = earlyRustEvents.get(nativeId);
      if (!queue) {
        if (earlyRustEvents.size >= MAX_PENDING_RUST_ROOMS) earlyRustEvents.delete(earlyRustEvents.keys().next().value!);
        earlyRustEvents.set(nativeId, (queue = []));
      }
      if (queue.length >= MAX_PENDING_ROOM_EVENTS) queue.shift();
      queue.push([name, raw]);
      return;
    }
    if (room.backend !== "rust" || room.nativeId !== nativeId || !isPenServiceActivationCurrent("pairing", room.activation)) return;
    if (name === "onPairingAccountRoomPresence") {
      const snapshotJson = typeof raw.snapshotJson === "string" ? raw.snapshotJson : "";
      deliver(room, "presence", { roomId: room.id, snapshotJson, snapshot: parseSnapshot(snapshotJson) });
    } else if (name === "onPairingAccountRoomState") {
      deliver(room, "state", { roomId: room.id, state: typeof raw.state === "string" ? raw.state : "" });
    } else {
      deliver(room, "error", { roomId: room.id, message: typeof raw.message === "string" ? raw.message : "" });
    }
  }

  /** GoatPenRs's room events, installed once and before the first subscribe; a missing or failing emitter is a fault. */
  function ensureRustEvents(): void {
    if (rustEventSubscriptions) return;
    const emitter = deps.rustEvents();
    if (!emitter) throw facilityFault();
    const installed: Subscription[] = [];
    try {
      for (const name of ["onPairingAccountRoomPresence", "onPairingAccountRoomState", "onPairingAccountRoomError"] as const) {
        installed.push(emitter.addListener(name, (event) => onRustEvent(name, event)));
      }
    } catch {
      for (const sub of installed) sub.remove();
      throw facilityFault();
    }
    rustEventSubscriptions = installed;
  }

  /** Native Rust rooms whose stop failed: retried at every lifecycle edge, subscribe and stop until one succeeds. */
  const rustRoomsToStop = new Set<string>();

  function stopRustRoom(nativeId: string): Promise<void> {
    const native = deps.rust();
    if (!native) {
      rustRoomsToStop.add(nativeId);
      return Promise.reject(new Error("GoatPenRs is unavailable"));
    }
    return native.stopAccountRoom({ roomId: nativeId }).then(
      () => { rustRoomsToStop.delete(nativeId); },
      (error: unknown) => {
        rustRoomsToStop.add(nativeId);
        throw error;
      },
    );
  }

  function retryRustRoomStops(): void {
    for (const id of [...rustRoomsToStop]) void stopRustRoom(id).catch(() => undefined);
  }

  /** Release a Rust room and keep its handle suspended; its undelivered events belong to the retired activation. */
  function suspendRoom(room: Room): void {
    if (room.backend === "rust" && room.nativeId !== null) {
      roomsByRustId.delete(room.nativeId);
      void stopRustRoom(room.nativeId).catch(() => undefined);
    }
    room.backend = "none";
    room.nativeId = null;
    room.activation = null;
    room.suspended = true;
    room.endedSent = false;
    room.queues.presence.length = 0;
    room.queues.state.length = 0;
    room.queues.error.length = 0;
  }

  function askRestart(room: Room): void {
    if (!room.suspended || room.endedSent || room.stopped) return;
    room.endedSent = true;
    deliver(room, "ended", { roomId: room.id });
  }

  /** Leave a live handle waiting for a restart, and ask for it now when the app is active and no reload is pending. */
  function awaitRestart(room: Room): void {
    if (room.stopped) return;
    room.backend = "none";
    room.nativeId = null;
    room.activation = null;
    room.suspended = true;
    room.endedSent = false;
    if (eligibleForRestart()) askRestart(room);
  }

  async function startRoom(room: Room, options: SubscribeAccountRoomOptions): Promise<void> {
    await deps.prepare();
    retryRustRoomStops();
    // A room runs only in the foreground with no reload pending: checked here, after any credential read the session
    // made and right before the ticket and the native subscribe, since the switch itself admits background work.
    if (!roomEligible()) return awaitRestart(room);
    const ticket = beginPenServiceOperation("pairing");
    if (ticket.backend !== "rust") {
      settlePenServiceOperation(ticket, "ok");
      // A reload refuses only for now: the room waits suspended.
      if (ticket.reason === "reloading") return awaitRestart(room);
      throw penServiceUnavailable("pairing", ticket.reason);
    }
    const native = deps.rust();
    if (!native) {
      settlePenServiceOperation(ticket, "fatal");
      throw penServiceUnavailable("pairing", "native-missing");
    }
    if (!isPenServiceActivationCurrent("pairing", ticket.activationId) || !roomEligible()) {
      settlePenServiceOperation(ticket, "ok");
      return awaitRestart(room);
    }
    let nativeId: string;
    try {
      ensureRustEvents();
      nativeId = await native.subscribeAccountRoom({ ...options, entitlement: options.entitlement ?? "" });
    } catch (error) {
      const outcome = outcomeOf(error);
      // Stale: the activation retired while it opened; the handle waits for a restart.
      if (settlePenServiceOperation(ticket, outcome) !== "processed") return awaitRestart(room);
      throw error;
    }
    const early = earlyRustEvents.get(nativeId) ?? [];
    earlyRustEvents.delete(nativeId);
    const settled = settlePenServiceOperation(ticket, "ok");
    if (settled !== "processed" || !isPenServiceActivationCurrent("pairing", ticket.activationId) || room.stopped) {
      void stopRustRoom(nativeId).catch(() => undefined);
      return awaitRestart(room);
    }
    room.backend = "rust";
    room.nativeId = nativeId;
    room.activation = ticket.activationId;
    room.suspended = false;
    roomsByRustId.set(nativeId, room);
    for (const [name, raw] of early) onRustEvent(name, raw);
  }

  function newRoom(): Room {
    const id = "acct-room-" + String(++nextId);
    const room: Room = {
      id, backend: "none", nativeId: null, activation: null, suspended: false, endedSent: false,
      stopped: false,
      listeners: { presence: new Set(), state: new Set(), error: new Set(), ended: new Set() },
      queues: { presence: [], state: [], error: [], ended: [] },
    };
    rooms.set(id, room);
    return room;
  }

  async function subscribeAccountRoom(options: SubscribeAccountRoomOptions): Promise<string> {
    installLifecycle();
    const room = newRoom();
    try {
      await startRoom(room, options);
    } catch (error) {
      rooms.delete(room.id);
      room.stopped = true;
      throw error;
    }
    return room.id;
  }

  async function updateAccountRoomNetworkState(roomId: string, state: AccountRoomNetworkState): Promise<void> {
    retryRustRoomStops();
    const room = rooms.get(roomId);
    if (!room || room.stopped) return;
    if (room.backend === "none") {
      // A network edge also ends a hold a fatal retirement left.
      if (state !== "offline" && state !== "background") {
        restartHeld = false;
        if (eligibleForRestart()) askRestart(room);
      }
      return;
    }
    const nativeId = room.nativeId!;
    try {
      await onHandle(room.activation, (native) => native.updateAccountRoomNetworkState({ roomId: nativeId, state }), () => {
        suspendRoom(room);
        if (eligibleForRestart()) askRestart(room);
      });
    } catch (error) {
      if ((error as { code?: unknown }).code !== ERR_PEN_STALE) throw error;
    }
  }

  async function updateActiveAccountRoomsNetworkState(state: AccountRoomNetworkState): Promise<void> {
    await Promise.allSettled([...rooms.keys()].map((id) => updateAccountRoomNetworkState(id, state)));
  }

  /**
   * Stop a room: no event after this is called. A stop the backend refuses keeps a record of the backend room (no
   * credentials), so a retry with the same id stops it.
   */
  async function stopAccountRoom(roomId: string): Promise<void> {
    const room = rooms.get(roomId);
    if (!room) return;
    room.stopped = true;
    for (const kind of ROOM_EVENT_KINDS) {
      room.listeners[kind].clear();
      room.queues[kind].length = 0;
    }
    if (room.backend === "rust" && room.nativeId !== null) {
      roomsByRustId.delete(room.nativeId);
      await stopRustRoom(room.nativeId);
    }
    room.backend = "none";
    room.nativeId = null;
    rooms.delete(roomId);
  }

  function onRoomEvent<K extends RoomEventKind>(kind: K) {
    return (roomId: string, listener: (event: RoomEventMap[K]) => void): Subscription => {
      const room = rooms.get(roomId);
      if (!room || room.stopped) return { remove() {} };
      room.listeners[kind].add(listener);
      const queued = room.queues[kind].splice(0);
      for (const event of queued) listener(event);
      return { remove() { room.listeners[kind].delete(listener); } };
    };
  }

  /** mobileCloudSession's MobileAccountRoomBridge, routed. */
  const accountBridge = {
    newIdentity,
    signPubFromKey,
    noisePubFromKey,
    subscribeAccountRoom,
    updateAccountRoomNetworkState,
    stopAccountRoom,
    onAccountRoomPresence: onRoomEvent("presence"),
    onAccountRoomState: onRoomEvent("state"),
    onAccountRoomError: onRoomEvent("error"),
    onAccountRoomEnded: onRoomEvent("ended"),
    requestAccountPhoneAdmit,
  };

  return {
    /** Whether this binary links GoatPenRs.Pairing. */
    rustLinked: async () => {
      await deps.prepare();
      return deps.rust() !== null;
    },
    pairingNative,
    readFirstFrame,
    loadPairingRelays,
    startMobileDeviceLogin,
    pollMobileDeviceToken,
    appleSignInAvailable,
    exchangeAppleSignIn,
    requestAccountPhoneAdmit,
    fetchAccountRoomKey,
    accountBridge,
    pushNative,
    updateActiveAccountRoomsNetworkState,
  };
}

export type PenPairingServices = ReturnType<typeof createPenPairingServices>;

type GoatPenRsPairingModule = {
  Pairing?: PairingRustNative;
  addListener?(name: RustEventName, listener: (event: Record<string, unknown>) => void): Subscription;
};

let natives: { readonly rs: GoatPenRsPairingModule | null } | undefined;

const productionDeps: PenPairingServicesDependencies = {
  // Expo loads on first use (lazyNativeModules), as for every other GoatPenRs lookup.
  prepare: async () => {
    if (natives) return;
    let expo: Awaited<ReturnType<typeof loadExpo>>;
    try {
      expo = await loadExpo();
    } catch {
      // No Expo runtime (Node tests, web): no native module at all; the next call looks again.
      return;
    }
    natives ??= { rs: expo.requireOptionalNativeModule<GoatPenRsPairingModule>("GoatPenRs") };
  },
  rust: () => natives?.rs?.Pairing ?? null,
  rustEvents: () => {
    const module = natives?.rs;
    return module?.addListener ? { addListener: module.addListener.bind(module) } : null;
  },
  directCandidates: async (nodeId, noisePub) => (await import("./penShell")).goFreeDirectCandidates(nodeId, noisePub),
};

const slot = globalThis as typeof globalThis & { __GOAT_PEN_PAIRING_SERVICES__?: PenPairingServices };

/** The app's routing (one per JS runtime). */
export function penPairingServices(): PenPairingServices {
  return (slot.__GOAT_PEN_PAIRING_SERVICES__ ??= createPenPairingServices(productionDeps));
}
