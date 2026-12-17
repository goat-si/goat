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
} from "@goat/mobile-pen-native";
import {
  beginPenServiceOperation,
  isPenServiceActivationCurrent,
  isPenServicesForeground,
  isPenServicesReloading,
  settlePenServiceOperation,
  subscribePenServiceLifecycle,
  type PenServiceLifecycleEvent,
  type PenServiceOutcome,
  type PenServiceTicket,
} from "../lib/penServicesSwitch";
import { loadExpo, loadPenNative } from "../native/lazyNativeModules";
import { loadPenRelays } from "./penRelays";

/**
 * The pairing service group's routing (goat.mobile.pen_services.v1 group "pairing", Phase 2 L2-A-wire): service
 * invite pairing and its Checking probe, the machine identity read, device and Apple login, account admission, the room
 * key, the account room and push, each on Go (GoatPen) or Rust (GoatPenRs.Pairing) as the switch decides.
 *
 * - Every operation that picks a backend takes a ticket right before it dispatches: a fallback ticket runs Go (GoatPen
 *   loads only then), a Rust one runs Rust and is settled once. A Rust fault (ERR_PEN_RS_FAULT, a missing native
 *   function) settles "fatal", which latches the group to Go. A result whose ticket comes back "stale" is dropped: what
 *   it opened is released and the call rejects with ERR_PEN_STALE.
 * - A handle (pairing stream, account room) keeps the backend it opened on. A Rust handle belongs to the activation it
 *   opened under: each later operation takes a ticket that must be Rust with that activation, and every retirement
 *   (background, reload, fatal) releases the group's Rust handles at once. Releasing (close, stop) never takes a ticket.
 * - Account rooms are virtual handles. A released Rust room stays as a suspended handle and asks the session to start
 *   again (onAccountRoomEnded) once the app is active and no reload is pending; the facade keeps no credentials.
 */

/** GoatPenRs.Pairing's functions (ios/GoatPenRs+Pairing.swift, android/.../GoatPenRsPairing.kt), one options object each. */
export interface PairingRustNative {
  version(): number;
  newIdentity(): { noiseKey: string; noisePub: string; signPub: string; nodeId: string };
  identityFromNoiseKey(options: { noiseKey: string }): { noisePub: string; signPub: string; nodeId: string };
  compiledRelays(): string[];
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

type GoNative = typeof import("@goat/mobile-pen-native");
type Subscription = { remove(): void };
type RustEventName = "onPairingAccountRoomPresence" | "onPairingAccountRoomState" | "onPairingAccountRoomError";

export interface PenPairingServicesDependencies {
  /** Resolves the native modules once (GoatPenRs, GoatPenAppleSignIn); every call awaits it before it dispatches. */
  readonly prepare: () => Promise<void>;
  /** GoatPenRs.Pairing, or null where GoatPenRs is not linked. */
  readonly rust: () => PairingRustNative | null;
  /** GoatPenRs's event emitter (the Pairing room events). */
  readonly rustEvents: () => { addListener(name: RustEventName, listener: (event: Record<string, unknown>) => void): Subscription } | null;
  /** The Go module (@goat/mobile-pen-native), loaded on first use. */
  readonly go: () => Promise<GoNative>;
  /** GoatPenAppleSignIn's Go exchange (iOS only), or null. */
  readonly goApple: () => { exchange(options: Readonly<Record<string, string>>): Promise<string> } | null;
  readonly goRelays: () => Promise<readonly string[]>;
}

export const ERR_PEN_STALE = "ERR_PEN_STALE";
const ERR_PEN_RS_FAULT = "ERR_PEN_RS_FAULT";
const MAX_PENDING_ROOM_EVENTS = 64;
const MAX_PENDING_RUST_ROOMS = 16;

function staleError(): Error {
  return Object.assign(new Error(ERR_PEN_STALE + ": the pairing service result is no longer current"), { code: ERR_PEN_STALE });
}

/** A Rust fault (or a function the binary lacks) must not repeat: the group latches to Go. */
function outcomeOf(error: unknown): PenServiceOutcome {
  if (error instanceof TypeError) return "fatal";
  const code = typeof error === "object" && error !== null ? (error as { code?: unknown }).code : undefined;
  return code === ERR_PEN_RS_FAULT ? "fatal" : "error";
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
  backend: "go" | "rust" | "none";
  nativeId: string | null;
  activation: number | null;
  goSubscriptions: Subscription[];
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

  // ---- Tickets ----

  async function routed<T>(
    go: () => Promise<T>,
    rust: (native: PairingRustNative, ticket: PenServiceTicket) => Promise<T>,
    release?: (value: T, native: PairingRustNative) => unknown,
  ): Promise<T> {
    await deps.prepare();
    const ticket = beginPenServiceOperation("pairing");
    if (ticket.backend !== "rust") {
      settlePenServiceOperation(ticket, "ok");
      return go();
    }
    const native = deps.rust();
    if (!native) {
      // The launch saw version >= 1; a binary that lost the module mid-run is a fault: latch, then serve Go.
      settlePenServiceOperation(ticket, "fatal");
      return go();
    }
    let value: T;
    try {
      value = await rust(native, ticket);
    } catch (error) {
      if (settlePenServiceOperation(ticket, outcomeOf(error)) !== "processed") throw staleError();
      throw error;
    }
    if (settlePenServiceOperation(ticket, "ok") !== "processed") {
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
    if (ticket.backend !== "rust" || ticket.activationId !== activation || !native) {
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

  function eligibleForRestart(): boolean {
    return isPenServicesForeground() && !isPenServicesReloading();
  }

  function installLifecycle(): void {
    if (lifecycleInstalled) return;
    lifecycleInstalled = true;
    subscribePenServiceLifecycle(onLifecycle);
  }

  function onLifecycle(event: PenServiceLifecycleEvent): void {
    if (event.kind === "restored" || event.kind === "active") {
      if (eligibleForRestart()) for (const room of rooms.values()) askRestart(room);
      return;
    }
    if (event.kind !== "retired" || event.group !== "pairing") return;
    for (const [id, stream] of [...streams]) {
      if (stream.activation === event.activationId) releaseStream(id);
    }
    for (const room of [...rooms.values()]) {
      if (room.backend === "rust" && room.activation === event.activationId) {
        suspendRoom(room);
        // A fatal fault fails back to Go at once; a background or reload restart waits for the next eligible edge.
        if (event.reason === "fatal" && eligibleForRestart()) askRestart(room);
      }
    }
  }

  // ---- Pairing streams, the probe and the identity read ----

  function releaseStream(id: string): void {
    const stream = streams.get(id);
    if (!stream) return;
    streams.delete(id);
    void deps.rust()?.pairClose({ pairingId: stream.nativeId }).catch(() => undefined);
  }

  /** The calls createPenPairing makes (penPairing.ts PenPairingNative), routed. */
  const pairingNative = {
    pair(options: PairOptions): ReturnType<GoNative["pair"]> {
      installLifecycle();
      return routed(
        async () => (await deps.go()).pair(options),
        async (native, ticket) => {
          const opened = await native.pairOpen({ ...dialOptions(options), inviteSecret: options.inviteSecret });
          const id = "rs-pair-" + String(++nextId);
          streams.set(id, { nativeId: opened.pairingId, activation: ticket.activationId });
          return { ...opened, pairingId: id };
        },
        (opened) => releaseStream(opened.pairingId),
      );
    },
    pairRequest(id: string, method: "GET" | "POST", path: string, body: string, timeoutMs: number): Promise<{ status: number; body: string }> {
      if (!id.startsWith("rs-pair-")) return deps.go().then((go) => go.pairRequest(id, method, path, body, timeoutMs));
      const stream = streams.get(id);
      if (!stream) return Promise.reject(staleError());
      return onHandle(
        stream.activation,
        (native) => native.pairRequest({ pairingId: stream.nativeId, method, path, body, timeoutMs }),
        () => releaseStream(id),
      );
    },
    async closePairing(id: string): Promise<void> {
      if (!id.startsWith("rs-pair-")) return (await deps.go()).closePairing(id);
      releaseStream(id);
    },
    openSocket(options: SocketOptions): Promise<string> {
      // Pairing opens sockets only for its Checking probe; anything else stays with GoatPen.
      if (options.purpose !== "pairing") return deps.go().then((go) => go.openSocket(options));
      return routed(
        async () => (await deps.go()).openSocket(options),
        async (native) => {
          if (!(await native.pairProbe({ ...dialOptions(options), path: options.path }))) {
            throw new Error("Pen probe: the key was not issued a session");
          }
          // Rust already closed the probe socket with 1000.
          return "rs-probe-" + String(++nextId);
        },
      );
    },
    async closeSocket(id: string, code: number, reason: string): Promise<void> {
      if (id.startsWith("rs-probe-")) return;
      return (await deps.go()).closeSocket(id, code, reason);
    },
  };

  /**
   * The machine's first frame (phone_hello) for a listed key, delivered to `read` as a socket that already holds it.
   * `viaGo` is the GoatPen PenSocket read (penPairingPlatform readMachineIdentity).
   */
  function readFirstFrame<T>(
    target: NodeOptions,
    read: (socket: { readyState: number; addEventListener: (type: string, fn: (event: { data?: unknown }) => void) => void; removeEventListener: (type: string, fn: (event: { data?: unknown }) => void) => void }) => Promise<T>,
    viaGo: () => Promise<T>,
  ): Promise<T> {
    return routed(viaGo, async (native) => {
      const text = await native.readFirstFrame({ ...dialOptions(target), path: "/ws" });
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

  /** This build's relay list for pairing (Rust's copy of the checked-in files on a Rust ticket, Go otherwise). */
  function loadPairingRelays(): Promise<readonly string[]> {
    return routed(deps.goRelays, async (native) => {
      const relays = native.compiledRelays();
      if (!Array.isArray(relays) || relays.length === 0) throw new Error("this build has no Pen relay list");
      return relays;
    });
  }

  // ---- Login, Apple, admission, room key, identity ----

  const parse = <T>(raw: string): T => JSON.parse(raw) as T;

  function startMobileDeviceLogin(options: MobileDeviceLoginStartOptions): Promise<MobileDeviceLoginStartResult> {
    return routed(
      async () => (await deps.go()).startMobileDeviceLoginNative(options),
      async (native) => parse(await native.startDeviceLogin({ ...options, timeoutMs: options.timeoutMs ?? 15_000 })),
    );
  }

  function pollMobileDeviceToken(options: MobileDeviceTokenPollOptions): Promise<MobileDeviceTokenPollResult> {
    return routed(
      async () => (await deps.go()).pollMobileDeviceTokenNative(options),
      async (native) => parse(await native.pollDeviceToken({ ...options, timeoutMs: options.timeoutMs ?? 15_000 })),
    );
  }

  /** Whether some backend can exchange an Apple credential on this build. */
  async function appleSignInAvailable(): Promise<boolean> {
    await deps.prepare();
    return deps.goApple() !== null || typeof deps.rust()?.signInWithApple === "function";
  }

  function exchangeAppleSignIn(options: Readonly<Record<string, string>>): Promise<string> {
    return routed(
      async () => {
        const go = deps.goApple();
        if (!go) throw new Error("Apple sign-in is unavailable.");
        return go.exchange(options);
      },
      (native) => native.signInWithApple({ ...options }),
    );
  }

  function requestAccountPhoneAdmit(options: AccountPhoneAdmitOptions): Promise<AccountPhoneAdmitResult> {
    return routed(
      async () => (await deps.go()).requestAccountPhoneAdmit(options),
      async (native) =>
        parse(await native.requestAccountPhoneAdmit({
          ...dialOptions(options), assertionJson: options.assertionJson, deviceName: options.deviceName, platform: options.platform,
        })),
    );
  }

  function fetchAccountRoomKey(options: NodeOptions): Promise<AccountRoomKeyFetchResult> {
    return routed(
      async () => (await deps.go()).fetchAccountRoomKeyNative(options),
      async (native) => parse(await native.fetchAccountRoomKey(dialOptions(options))),
    );
  }

  function newIdentity(): Promise<{ noiseKey: string; noisePub: string }> {
    return routed(
      async () => (await deps.go()).newIdentity(),
      async (native) => {
        const id = native.newIdentity();
        return { noiseKey: id.noiseKey, noisePub: id.noisePub };
      },
    );
  }

  function signPubFromKey(noiseKey: string): Promise<string> {
    return routed(
      async () => (await deps.go()).signPubFromKey(noiseKey),
      async (native) => native.identityFromNoiseKey({ noiseKey }).signPub,
    );
  }

  function noisePubFromKey(noiseKey: string): Promise<string> {
    return routed(
      async () => (await deps.go()).noisePubFromKey(noiseKey),
      async (native) => native.identityFromNoiseKey({ noiseKey }).noisePub,
    );
  }

  // ---- Push ----

  const pushNative = {
    registerPushDevice(options: RegisterPushDeviceOptions & { environment: "production" | "sandbox"; entitlement: string }) {
      return routed(
        async () => (await deps.go()).registerPushDevice(options),
        (native) => native.registerPushDevice({ ...options }),
      );
    },
    unregisterPushDevice(options: UnregisterPushDeviceOptions & { entitlement: string }): Promise<void> {
      return routed(
        async () => (await deps.go()).unregisterPushDevice(options),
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

  function ensureRustEvents(): void {
    if (rustEventSubscriptions) return;
    const emitter = deps.rustEvents();
    if (!emitter) return;
    rustEventSubscriptions = (["onPairingAccountRoomPresence", "onPairingAccountRoomState", "onPairingAccountRoomError"] as const)
      .map((name) => emitter.addListener(name, (event) => onRustEvent(name, event)));
  }

  /** Release a Rust room and keep its handle suspended; its undelivered events belong to the retired activation. */
  function suspendRoom(room: Room): void {
    if (room.backend === "rust" && room.nativeId !== null) {
      roomsByRustId.delete(room.nativeId);
      void deps.rust()?.stopAccountRoom({ roomId: room.nativeId }).catch(() => undefined);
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

  async function startRoom(room: Room, options: SubscribeAccountRoomOptions): Promise<void> {
    await deps.prepare();
    const ticket = beginPenServiceOperation("pairing");
    if (ticket.backend !== "rust") {
      settlePenServiceOperation(ticket, "ok");
      // A Rust group that refuses only for now (background, reload) never pins this room on Go: it waits suspended.
      if (ticket.reason === "background" || ticket.reason === "reloading") {
        room.suspended = true;
        return;
      }
      const go = await deps.go();
      const goId = await go.subscribeAccountRoom(options);
      if (room.stopped) {
        await go.stopAccountRoom(goId).catch(() => undefined);
        return;
      }
      room.backend = "go";
      room.nativeId = goId;
      room.goSubscriptions.push(
        go.onAccountRoomPresence(goId, (event) => deliver(room, "presence", { ...event, roomId: room.id })),
        go.onAccountRoomState(goId, (event) => deliver(room, "state", { ...event, roomId: room.id })),
        go.onAccountRoomError(goId, (event) => deliver(room, "error", { ...event, roomId: room.id })),
      );
      return;
    }
    const native = deps.rust();
    if (!native) {
      settlePenServiceOperation(ticket, "fatal");
      throw new Error("Rust pairing services are unavailable");
    }
    ensureRustEvents();
    let nativeId: string;
    try {
      nativeId = await native.subscribeAccountRoom({ ...options, entitlement: options.entitlement ?? "" });
    } catch (error) {
      if (settlePenServiceOperation(ticket, outcomeOf(error)) !== "processed") throw staleError();
      throw error;
    }
    const early = earlyRustEvents.get(nativeId) ?? [];
    earlyRustEvents.delete(nativeId);
    if (settlePenServiceOperation(ticket, "ok") !== "processed" || room.stopped) {
      // Stale (its activation retired while it opened) or already stopped: release it; a live handle waits suspended.
      await native.stopAccountRoom({ roomId: nativeId }).catch(() => undefined);
      if (!room.stopped) room.suspended = true;
      return;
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
      id, backend: "none", nativeId: null, activation: null, goSubscriptions: [], suspended: false, endedSent: false,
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
    const room = rooms.get(roomId);
    if (!room || room.stopped) return;
    if (room.backend === "go" && room.nativeId !== null) {
      return (await deps.go()).updateAccountRoomNetworkState(room.nativeId, state);
    }
    if (room.backend === "none") {
      if (state !== "offline" && state !== "background" && eligibleForRestart()) askRestart(room);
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

  /** Stop a room: no event after this is called. A Go stop that fails keeps the room so a retry with the same id works. */
  async function stopAccountRoom(roomId: string): Promise<void> {
    const room = rooms.get(roomId);
    if (!room) return;
    room.stopped = true;
    for (const kind of ROOM_EVENT_KINDS) {
      room.listeners[kind].clear();
      room.queues[kind].length = 0;
    }
    for (const sub of room.goSubscriptions.splice(0)) sub.remove();
    if (room.backend === "rust" && room.nativeId !== null) {
      roomsByRustId.delete(room.nativeId);
      const nativeId = room.nativeId;
      room.backend = "none";
      room.nativeId = null;
      rooms.delete(roomId);
      await deps.rust()?.stopAccountRoom({ roomId: nativeId });
      return;
    }
    if (room.backend === "go" && room.nativeId !== null) {
      await (await deps.go()).stopAccountRoom(room.nativeId);
    }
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
    /** Whether this binary links GoatPenRs.Pairing (the group may still run on Go). */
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

let natives: { readonly rs: GoatPenRsPairingModule | null; readonly apple: AppleExchange | null } | undefined;
type AppleExchange = { exchange(options: Readonly<Record<string, string>>): Promise<string> };

const productionDeps: PenPairingServicesDependencies = {
  // Expo loads on first use (lazyNativeModules), as for every other GoatPenRs lookup.
  prepare: async () => {
    if (natives) return;
    let expo: Awaited<ReturnType<typeof loadExpo>>;
    try {
      expo = await loadExpo();
    } catch {
      // No Expo runtime (Node tests, web): no native module at all, so the next call looks again and Go serves it.
      return;
    }
    natives ??= {
      rs: expo.requireOptionalNativeModule<GoatPenRsPairingModule>("GoatPenRs"),
      apple: expo.requireOptionalNativeModule<AppleExchange>("GoatPenAppleSignIn"),
    };
  },
  rust: () => natives?.rs?.Pairing ?? null,
  rustEvents: () => {
    const module = natives?.rs;
    return module?.addListener ? { addListener: module.addListener.bind(module) } : null;
  },
  go: () => loadPenNative(),
  goApple: () => natives?.apple ?? null,
  goRelays: () => loadPenRelays(),
};

const slot = globalThis as typeof globalThis & { __GOAT_PEN_PAIRING_SERVICES__?: PenPairingServices };

/** The app's routing (one per JS runtime). */
export function penPairingServices(): PenPairingServices {
  return (slot.__GOAT_PEN_PAIRING_SERVICES__ ??= createPenPairingServices(productionDeps));
}
