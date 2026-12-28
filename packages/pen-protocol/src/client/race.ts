// Opening a Pen session over the relays (CONTRACT "Several relays"): the handshake race for kind 0x01 (Go
// daemon/race.go openSessionVia) and the ping race for kinds 0x03 and 0x04 (Go relay/socket.go Racer.Dial).
import { relayOrigin } from "../wire.ts";
import type { KeyPair } from "./crypto.ts";
import { PenError, reportListenerError } from "./errors.ts";
import { Kind, type SessionKeys, startInitiator } from "./noise.ts";
import {
  dialRelay,
  type PendingDial,
  type RelayLink,
  type RelaySocketFactory,
} from "./relayClient.ts";
import type { Clock, Random, Timer } from "./runtime.ts";

export const RACE_LIMITS = Object.freeze({
  /** Bounds the dials of a race (Go relay.DialRaceTimeout). */
  dialMs: 15_000,
  /** Each connected socket's handshake, from message 1 to a verified message 2 (Go session.HandshakeTimeout). */
  handshakeMs: 10_000,
  /** Records held before the stream takes the session. */
  heldRecords: 64,
  heldBytes: 1024 * 1024,
  /** Standby relays' wait for primary relays that neither answer nor fail. */
  standbyFailoverMs: 3_500,
} as const);

/** The race kind 0x03 service-pair uses: CONTRACT v1.3 races the handshake; join and kind 0x04 keep the ping race. */
export const SERVICE_PAIR_RACE: "handshake" | "ping" = "handshake";

export interface SessionOptions {
  /** Relay origins (normalized wss origins). */
  readonly relays: ReadonlyArray<string>;
  /**
   * Relays that only stand by, listed in `relays` or not: dialed once every other relay failed or stayed silent for
   * 3.5 s, and at once when there is no other.
   */
  readonly standbyRelays?: ReadonlyArray<string> | undefined;
  /**
   * Keeps how long an offline node is not looked for on a standby relay again: a browser's `localStorage`, so a reload
   * does not start the waits over, or a store of the caller's. Without one the page remembers. The waits are measured on
   * `clock.now()`, which is then the wall clock in Unix milliseconds.
   */
  readonly standbyStore?: StandbyBackoffStore | WebStorage | undefined;
  readonly nodeId: string;
  readonly serverNoisePub: Uint8Array;
  readonly kind: Kind;
  readonly payload: Readonly<Record<string, unknown>>;
  readonly psk?: Uint8Array;
  readonly localStatic: KeyPair;
  readonly factory: RelaySocketFactory;
  readonly clock: Clock;
  readonly random: Random;
  readonly entitlementToken?: string | undefined;
  readonly proto?: string | undefined;
}

export interface StandbyEntry {
  /** The node id. */
  readonly peer: string;
  /** Names the dials this entry belongs to: a new one is drawn after each time the node was reached. */
  readonly epoch: number;
  /** The current wait; 0 while the first dial of the epoch has no answer yet. */
  readonly waitSecs: number;
  /** When the wait ends, Unix seconds. */
  readonly nextAllowedUnixSecs: number;
}

export interface StandbyBackoffStore {
  /** The saved entries; none when there are none or they cannot be read. */
  load(): ReadonlyArray<StandbyEntry>;
  /** Replaces the saved entries; false when it could not. */
  save(entries: ReadonlyArray<StandbyEntry>): boolean;
}

/** What {@link SessionOptions.standbyStore} needs of a browser's storage. */
export type WebStorage = Pick<Storage, "getItem" | "setItem" | "removeItem">;

export interface OpenedSession {
  readonly session: SecureSession;
  readonly relay: string;
  readonly handshakeHash: Uint8Array;
}

/** A confirmed Noise session on one relay socket: records in order, record cap and rekey, 4400 on a bad record. */
export class SecureSession {
  readonly closed: Promise<number>;
  readonly link: RelayLink;
  readonly keys: SessionKeys;
  #held: Array<Uint8Array> = [];
  #heldBytes = 0;
  #onRecord: ((plaintext: Uint8Array) => void) | undefined;
  #onClose: Array<(code: number) => void> = [];
  #closedCode: number | undefined;
  /** Counts close() calls: one made during the held-record drain stops it, even when the link had closed already. */
  #closeRequests = 0;
  /** While held records are handed over, a link close waits: observers hear of it after the drain. */
  #draining = false;
  #receiving = false;

  constructor(link: RelayLink, keys: SessionKeys) {
    this.link = link;
    this.keys = keys;
    this.closed = link.closed;
    link.attach(
      (message) => this.#onMessage(message),
      (code) => this.#onLinkClose(code),
    );
  }

  #onMessage(message: Uint8Array): void {
    let plaintext: Uint8Array;
    try {
      plaintext = this.keys.recv.open(message);
    } catch {
      this.close(4400);
      return;
    }
    if (this.#onRecord !== undefined) {
      this.#deliver(this.#onRecord, plaintext);
      return;
    }
    if (
      this.#held.length >= RACE_LIMITS.heldRecords ||
      this.#heldBytes + plaintext.length > RACE_LIMITS.heldBytes
    ) {
      this.close(4408);
      return;
    }
    this.#held.push(plaintext);
    this.#heldBytes += plaintext.length;
  }

  /** A receiver that throws ends its session (1011, WebSocket's internal error) and is reported; nothing escapes. */
  #deliver(handler: (plaintext: Uint8Array) => void, plaintext: Uint8Array): void {
    try {
      handler(plaintext);
    } catch (error) {
      this.close(1011);
      reportListenerError(error);
    }
  }

  #onLinkClose(code: number): void {
    this.#closedCode = code;
    if (this.#closeWaits()) return;
    for (const fn of this.#onClose.splice(0)) notify(fn, code);
  }

  /**
   * Close notices wait while records are held for a receiver (none attached yet, or a drain under way), so nobody
   * hears of a close before records that arrived first. The closed promise settles at once regardless.
   */
  #closeWaits(): boolean {
    return this.#draining || (this.#onRecord === undefined && this.#held.length > 0);
  }

  /** Takes the session's records, held ones first. */
  onRecord(handler: (plaintext: Uint8Array) => void): void {
    // One receiver per session (a stream takes it): a second, reentrant or later, would split the records.
    if (this.#receiving)
      throw new PenError("session-receiver", "a session takes one record receiver");
    this.#receiving = true;
    const requests = this.#closeRequests;
    // Held records go first and in order, with any that arrive meanwhile. They arrived before any close, so a link
    // close does not stop the drain; only a close() this side makes (a protocol error, a throwing receiver) does, and
    // nothing after that record is delivered. Observers hear of a close during the drain after it.
    this.#draining = true;
    try {
      while (this.#closeRequests === requests) {
        const record = this.#held.shift();
        if (record === undefined) break;
        this.#heldBytes -= record.length;
        this.#deliver(handler, record);
      }
    } finally {
      this.#draining = false;
    }
    this.#held = [];
    this.#heldBytes = 0;
    this.#onRecord = handler;
    const code = this.#closedCode;
    if (code !== undefined) for (const fn of this.#onClose.splice(0)) notify(fn, code);
  }

  onClose(handler: (code: number) => void): void {
    if (this.#closedCode !== undefined && !this.#closeWaits()) notify(handler, this.#closedCode);
    else this.#onClose.push(handler);
  }

  send(plaintext: Uint8Array): void {
    this.link.send(this.keys.send.seal(plaintext));
  }

  writable(): Promise<void> {
    return this.link.writable();
  }

  close(code: number): void {
    this.#closeRequests += 1;
    this.link.close(code);
  }
}

const isClose = (error: unknown): number | undefined =>
  error instanceof PenError && error.code === "relay-closed" ? error.closeCode : undefined;

/** Tells a close observer, reporting what it throws instead of passing it to whoever closed the session. */
function notify(observer: (code: number) => void, code: number): void {
  try {
    observer(code);
  } catch (error) {
    reportListenerError(error);
  }
}

/** A close only the node sends: 4401, or 4400 from the far side. A local bad-message-2 is not one (it may be forged). */
function nodeRefused(error: unknown): boolean {
  const code = isClose(error);
  return code === 4401 || code === 4400;
}

interface Handshaken {
  readonly keys: SessionKeys;
}

async function handshake(link: RelayLink, options: SessionOptions): Promise<Handshaken> {
  const initiator = startInitiator({
    kind: options.kind,
    nodeId: options.nodeId,
    remoteStatic: options.serverNoisePub,
    localStatic: options.localStatic,
    payload: options.payload,
    ...(options.psk === undefined ? {} : { psk: options.psk }),
    ...(options.proto === undefined ? {} : { proto: options.proto }),
    random: options.random,
  });
  link.send(initiator.message1);
  let timer: Timer | undefined;
  const timeout = new Promise<never>((_resolve, reject) => {
    timer = options.clock.setTimer(RACE_LIMITS.handshakeMs, () => {
      reject(new PenError("handshake-timeout", "no message 2 within 10 s", { closeCode: 4408 }));
      link.close(4408);
    });
  });
  try {
    const message2 = await Promise.race([link.receive(), timeout]);
    try {
      return { keys: initiator.readMessage2(message2) };
    } catch (error) {
      link.close(4400);
      throw error;
    }
  } finally {
    timer?.cancel();
  }
}

// How long a node that was offline (4404) on a standby relay is not looked for there again: 60 s, doubling to an hour.
// The rules are those of the Rust node (goat2-pen-net pathrace/standby_backoff.rs). The full wait holds while a primary
// relay answers 4404: the primary works and the node is not there. When the primaries themselves are down the node may be
// moving to the standby relay right now, so only the first 30 s hold. Tabs share one storage, so every use reads it again
// and a change is made on what it holds then.

const STANDBY_BACKOFF = Object.freeze({
  firstSeconds: 60,
  maxSeconds: 3600,
  /** The part of a wait that holds while no primary relay answers. */
  outageSeconds: 30,
  /** Past it the node whose wait ends first is forgotten. */
  maxPeers: 512,
  /** How long an entry without an answer is kept: longer than any race. */
  unansweredSeconds: 60,
} as const);

const STANDBY_STORAGE_KEY = "goat2-pen-standby-offline";

let pageEntries: ReadonlyArray<StandbyEntry> = [];
/** The waits of sessions that bring no store: shared by the page, gone with it. */
const pageStore: StandbyBackoffStore = {
  load: () => pageEntries,
  save: (entries) => {
    pageEntries = entries;
    return true;
  },
};

function isEntry(value: unknown): value is StandbyEntry {
  if (typeof value !== "object" || value === null) return false;
  const entry = value as Readonly<Record<string, unknown>>;
  return (
    typeof entry["peer"] === "string" &&
    entry["peer"] !== "" &&
    [entry["epoch"], entry["waitSecs"], entry["nextAllowedUnixSecs"]].every(
      (n) => typeof n === "number" && Number.isFinite(n) && n >= 0,
    )
  );
}

/** A store that never throws: a race goes on without its memory. */
function asStore(store: StandbyBackoffStore | WebStorage): StandbyBackoffStore {
  const web = "getItem" in store ? store : undefined;
  const own = "load" in store ? store : undefined;
  return {
    load: () => {
      try {
        const saved: unknown =
          own?.load() ?? JSON.parse(web?.getItem(STANDBY_STORAGE_KEY) ?? "[]");
        return Array.isArray(saved) ? saved.filter(isEntry) : [];
      } catch {
        // Damaged, or storage is blocked: nothing is remembered.
        return [];
      }
    },
    save: (entries) => {
      try {
        if (own !== undefined) return own.save(entries);
        if (entries.length === 0) web?.removeItem(STANDBY_STORAGE_KEY);
        else web?.setItem(STANDBY_STORAGE_KEY, JSON.stringify(entries));
        return true;
      } catch {
        return false;
      }
    },
  };
}

type Table = Map<string, StandbyEntry>;

/**
 * Reads entries, bounding every value: a wait lies between the first and the longest one and ends at most one wait from
 * now (a clock set back would otherwise hold a node for as long as it was set back).
 */
function bounded(entries: ReadonlyArray<StandbyEntry>, now: number): Table {
  const table: Table = new Map();
  for (const entry of entries) {
    if (table.size >= STANDBY_BACKOFF.maxPeers) break;
    const answered = entry.waitSecs > 0;
    if (!answered && entry.nextAllowedUnixSecs + STANDBY_BACKOFF.unansweredSeconds <= now) continue;
    const waitSecs = answered
      ? Math.min(Math.max(entry.waitSecs, STANDBY_BACKOFF.firstSeconds), STANDBY_BACKOFF.maxSeconds)
      : 0;
    const nextAllowedUnixSecs = Math.min(entry.nextAllowedUnixSecs, now + waitSecs);
    table.set(entry.peer, { peer: entry.peer, epoch: entry.epoch, waitSecs, nextAllowedUnixSecs });
  }
  return table;
}

function makeRoom(table: Table): void {
  if (table.size < STANDBY_BACKOFF.maxPeers) return;
  let first: StandbyEntry | undefined;
  for (const entry of table.values()) {
    if (first === undefined || entry.nextAllowedUnixSecs < first.nextAllowedUnixSecs) first = entry;
  }
  if (first !== undefined) table.delete(first.peer);
}

/** Whether the entry's wait still holds. Only its first part does while no primary answers. */
function holds(entry: StandbyEntry, now: number, primaryOffline: boolean): boolean {
  const part = primaryOffline
    ? entry.waitSecs
    : Math.min(entry.waitSecs, STANDBY_BACKOFF.outageSeconds);
  return now < entry.nextAllowedUnixSecs - entry.waitSecs + part;
}

const newEpoch = () => Math.floor(Math.random() * Number.MAX_SAFE_INTEGER);

/**
 * Nodes whose last change a store did not take, for this page only. They are never written later: another tab may have
 * saved something newer by then.
 */
const unsaved = new WeakMap<object, Table>();

/** One session's view of the standby backoff. */
class StandbyDial {
  readonly #store: StandbyBackoffStore;
  readonly #own: Table;
  readonly #clock: Clock;
  readonly #peer: string;
  /** The entry this session went to a standby relay under. */
  #epoch: number | undefined;

  constructor(store: StandbyBackoffStore, key: object, clock: Clock, peer: string) {
    this.#store = store;
    this.#own = unsaved.get(key) ?? new Map();
    unsaved.set(key, this.#own);
    this.#clock = clock;
    this.#peer = peer;
  }

  #now(): number {
    return Math.floor(this.#clock.now() / 1000);
  }

  /** The saved entries. Those cut to the present clock are written back, or every read would cut them again. */
  #saved(now: number): Table {
    const read = this.#store.load();
    const table = bounded(read, now);
    const cut = read.some((e) => {
      const kept = table.get(e.peer);
      return kept !== undefined && kept.nextAllowedUnixSecs < e.nextAllowedUnixSecs;
    });
    if (cut) this.#store.save([...table.values()]);
    return table;
  }

  /** The page's own entry while it stands in for the saved one. */
  #ownEntry(now: number): StandbyEntry | undefined {
    const kept = this.#own.get(this.#peer);
    if (kept === undefined) return undefined;
    const own = bounded([kept], now).get(this.#peer);
    if (own === undefined) this.#own.delete(this.#peer);
    else this.#own.set(this.#peer, own);
    return own?.waitSecs === 0 || now < (own?.nextAllowedUnixSecs ?? 0) ? own : undefined;
  }

  #entry(now: number): StandbyEntry | undefined {
    // Where storage is blocked for good there is no saved entry, and the page's own wait goes on growing.
    return this.#ownEntry(now) ?? this.#saved(now).get(this.#peer) ?? this.#own.get(this.#peer);
  }

  #set(next: StandbyEntry, now: number): void {
    if (this.#ownEntry(now) === undefined) {
      const table = this.#saved(now);
      if (!table.has(this.#peer)) makeRoom(table);
      table.set(this.#peer, next);
      if (this.#store.save([...table.values()])) {
        this.#own.delete(this.#peer);
        return;
      }
    }
    if (!this.#own.has(this.#peer)) makeRoom(this.#own);
    this.#own.set(this.#peer, next);
  }

  /**
   * Whether this session may go to a standby relay now; `primaryOffline` is whether a primary relay answered 4404. A yes
   * is saved before the relay is dialed, so a success in any tab while it is under way finds it. It holds for every
   * standby relay of the session.
   */
  start(primaryOffline: boolean): boolean {
    if (this.#epoch !== undefined) return true;
    const now = this.#now();
    const known = this.#entry(now);
    if (known !== undefined) {
      if (holds(known, now, primaryOffline)) return false;
      this.#epoch = known.epoch;
      return true;
    }
    this.#epoch = newEpoch();
    const [peer, epoch] = [this.#peer, this.#epoch];
    this.#set({ peer, epoch, waitSecs: 0, nextAllowedUnixSecs: now }, now);
    return true;
  }

  /** A standby relay answered 4404. */
  offline(): void {
    if (this.#epoch === undefined) return;
    const now = this.#now();
    const entry = this.#entry(now);
    // Another epoch, or none: the node was reached after this dial started.
    if (entry === undefined || entry.epoch !== this.#epoch) return;
    // The wait doubles once the previous one ended. An answer inside it (several standby relays or dials at once, or a
    // dial made while the primaries were down) starts the same wait again.
    let { waitSecs } = entry;
    if (waitSecs === 0) waitSecs = STANDBY_BACKOFF.firstSeconds;
    else if (now >= entry.nextAllowedUnixSecs)
      waitSecs = Math.min(waitSecs * 2, STANDBY_BACKOFF.maxSeconds);
    this.#set({ ...entry, waitSecs, nextAllowedUnixSecs: now + waitSecs }, now);
  }

  /** The node was reached, on any relay: it is forgotten, and a dial under way in any tab records nothing more. */
  reached(): void {
    const now = this.#now();
    const peer = this.#peer;
    this.#own.delete(peer);
    const table = this.#saved(now);
    if (!table.delete(peer) || this.#store.save([...table.values()])) return;
    // The saved entry could not go: one that holds nobody back takes its place on this page.
    this.#own.set(peer, { peer, epoch: newEpoch(), waitSecs: 0, nextAllowedUnixSecs: now });
  }
}

/** What one session's races know about its standby relays. */
interface StandbyContext {
  readonly dial: StandbyDial;
  /** Whether a primary relay answered 4404, in this race or in an earlier one of the same session. */
  primaryOffline: boolean;
  /** Relays that failed in an earlier ping race of the session: no standby relay waits for one again. */
  readonly failed: Set<string>;
}

interface Waiting {
  readonly go: () => void;
  readonly over: () => void;
}

/** When a race may dial its standby relays: once every primary relay failed, or stayed silent too long. */
class StandbyGate {
  readonly #context: StandbyContext;
  /** Primary relays that may still answer. */
  readonly #primaries: Set<string>;
  #state: "waiting" | "open" | "over";
  #waiting: Array<Waiting> = [];
  #timer: Timer | undefined;

  /** With no primary relay that may still answer the standby relays need not wait. */
  constructor(clock: Clock, relays: RelayRoles, context: StandbyContext) {
    this.#context = context;
    this.#primaries = new Set(relays.primary.filter((relay) => !context.failed.has(relay)));
    this.#state = this.#primaries.size === 0 ? "open" : "waiting";
    if (this.#state === "waiting" && relays.standby.length > 0)
      this.#timer = clock.setTimer(RACE_LIMITS.standbyFailoverMs, () => this.#open());
  }

  /** A relay of the race failed, with the close code `code` when it had one. */
  failed({ relay, standby }: RacedDial, code: number | undefined): void {
    this.#context.failed.add(relay);
    if (standby) {
      if (code === 4404) this.#context.dial.offline();
      return;
    }
    if (code === 4404) this.#context.primaryOffline = true;
    this.#primaries.delete(relay);
    if (this.#primaries.size === 0) this.#open();
  }

  /** The race ended: no standby relay is dialed any more. */
  over(): void {
    if (this.#state === "waiting") this.#timer?.cancel();
    this.#state = "over";
    for (const { over } of this.#waiting.splice(0)) over();
  }

  #open(): void {
    if (this.#state !== "waiting") return;
    this.#state = "open";
    this.#timer?.cancel();
    for (const { go } of this.#waiting.splice(0)) go();
  }

  /** A standby relay's dial: `start` runs once its turn has come and the node's wait there is over. */
  dial(start: () => PendingDial): PendingDial {
    let inner: PendingDial | undefined;
    let giveUp: (() => void) | undefined;
    const opened = new Promise<RelayLink>((resolve, reject) => {
      const over = () => reject(new PenError("dial-failed", "the standby relay was not dialed"));
      const go = () => {
        if (!this.#context.dial.start(this.#context.primaryOffline)) {
          reject(
            new PenError("relay-closed", "the node was offline on a standby relay a moment ago", {
              closeCode: 4404,
            }),
          );
          return;
        }
        try {
          inner = start();
          inner.opened.then(resolve, reject);
        } catch (error) {
          reject(error);
        }
      };
      giveUp = over;
      if (this.#state === "open") go();
      else if (this.#state === "over") over();
      else this.#waiting.push({ go, over });
    });
    return {
      opened,
      abandon: () => {
        if (inner !== undefined) inner.abandon();
        else giveUp?.();
      },
    };
  }
}

interface RelayRoles {
  readonly primary: ReadonlyArray<string>;
  readonly standby: ReadonlyArray<string>;
}

function relayKey(url: string): string {
  try {
    return relayOrigin(url);
  } catch {
    return url;
  }
}

/** Splits the relays by role. A role belongs to a relay's origin, whatever its spelling. */
function splitRoles(
  relays: ReadonlyArray<string>,
  standbyRelays: ReadonlyArray<string>,
): RelayRoles {
  const marked = new Set(standbyRelays.map(relayKey));
  const standby = new Map<string, string>();
  for (const url of [...relays, ...standbyRelays]) {
    const key = relayKey(url);
    if (marked.has(key) && !standby.has(key)) standby.set(key, url);
  }
  return {
    primary: relays.filter((url) => !marked.has(relayKey(url))),
    standby: [...standby.values()],
  };
}

/**
 * The race CONTRACT "Several relays" gives a session: kind 0x01 and service-pair race message 1 on every relay; a join
 * names a single-use invite and kind 0x04 reserves an account slot at message 1, so they ping first and send it once.
 */
export function raceFor(
  kind: Kind,
  payload: Readonly<Record<string, unknown>>,
): "handshake" | "ping" {
  if (kind === Kind.Session) return "handshake";
  if (kind === Kind.Join && payload["stream"] === "service-pair") return SERVICE_PAIR_RACE;
  return "ping";
}

/** Opens a session to nodeId over its relays, by the race its kind and stream call for. */
export function openSession(options: SessionOptions): Promise<OpenedSession> {
  const relays = splitRoles(options.relays, options.standbyRelays ?? []);
  if (relays.primary.length + relays.standby.length === 0)
    return Promise.reject(new PenError("no-relays", "no relays to dial"));
  const context: StandbyContext = {
    dial: new StandbyDial(
      options.standbyStore === undefined ? pageStore : asStore(options.standbyStore),
      options.standbyStore ?? pageStore,
      options.clock,
      options.nodeId,
    ),
    primaryOffline: false,
    failed: new Set(),
  };
  return raceFor(options.kind, options.payload) === "ping"
    ? pingRace(options, relays, context)
    : handshakeRace(options, relays, context);
}

function pickError(
  errors: ReadonlyArray<{ readonly error: unknown; readonly handshake: boolean }>,
): unknown {
  const handshakeError = errors.find((entry) => entry.handshake && isClose(entry.error) !== 4404);
  if (handshakeError !== undefined) return handshakeError.error;
  const offline = errors.find((entry) => isClose(entry.error) === 4404);
  if (offline !== undefined) return offline.error;
  return errors.at(-1)?.error ?? new PenError("dial-failed", "no relay connected");
}

/**
 * The dial deadline outlives the race's decision: dials still connecting when it fires are abandoned, whatever the
 * race already decided (Go keeps the dial context until the losers drain). It stops once every dial has settled.
 * It is only the dials' deadline: a race that waits on open sockets keeps its own timer.
 */
function dialDeadline(
  options: SessionOptions,
  dials: ReadonlyArray<{ readonly dial: PendingDial }>,
): void {
  let unsettled = dials.length;
  const timer = options.clock.setTimer(RACE_LIMITS.dialMs, () => {
    for (const { dial } of dials) dial.abandon();
  });
  for (const { dial } of dials) {
    void dial.opened
      .then(
        () => undefined,
        () => undefined,
      )
      .finally(() => {
        unsettled -= 1;
        if (unsettled === 0) timer.cancel();
      });
  }
}

interface RacedDial {
  readonly relay: string;
  readonly standby: boolean;
  readonly dial: PendingDial;
}

/** Dials the primary relays now and the standby relays when `gate` lets them. */
function dialAll(options: SessionOptions, relays: RelayRoles, gate: StandbyGate): Array<RacedDial> {
  const dial = (relay: string) =>
    dialRelay({
      relay,
      nodeId: options.nodeId,
      factory: options.factory,
      clock: options.clock,
      entitlementToken: options.entitlementToken,
    });
  const primary = relays.primary.map((relay): RacedDial => {
    try {
      return { relay, standby: false, dial: dial(relay) };
    } catch (error) {
      // A relay whose socket cannot be made has failed like a dial that did not connect; the others still race.
      const failed = { opened: Promise.reject(error), abandon: () => undefined };
      return { relay, standby: false, dial: failed };
    }
  });
  const standby = relays.standby.map(
    (relay): RacedDial => ({ relay, standby: true, dial: gate.dial(() => dial(relay)) }),
  );
  return [...primary, ...standby];
}

function handshakeRace(
  options: SessionOptions,
  relays: RelayRoles,
  context: StandbyContext,
): Promise<OpenedSession> {
  return new Promise((resolve, reject) => {
    let decided = false;
    let remaining = relays.primary.length + relays.standby.length;
    const errors: Array<{ error: unknown; handshake: boolean }> = [];
    const live = new Set<RelayLink>();
    const gate = new StandbyGate(options.clock, relays, context);
    const dials = dialAll(options, relays, gate);
    dialDeadline(options, dials);
    const decide = (keep: RelayLink | undefined) => {
      decided = true;
      gate.over();
      for (const link of live) if (link !== keep) link.close(1000);
    };
    const settle = (error: unknown, handshakeError: boolean, raced: RacedDial) => {
      errors.push({ error, handshake: handshakeError });
      gate.failed(raced, isClose(error));
      remaining -= 1;
      if (remaining === 0 && !decided) {
        decide(undefined);
        reject(pickError(errors));
      }
    };
    for (const raced of dials) {
      raced.dial.opened.then(
        async (link) => {
          // Losers finish their dial, then close 1000 (an aborted WebSocket handshake reaches the node as 1006).
          if (decided) {
            link.close(1000);
            return;
          }
          live.add(link);
          let result: Handshaken;
          try {
            result = await handshake(link, options);
          } catch (error) {
            live.delete(link);
            if (decided) return;
            if (error instanceof PenError && error.code === "random-unavailable") {
              link.close(1000);
              decide(undefined);
              reject(error);
              return;
            }
            if (nodeRefused(error)) {
              decide(undefined);
              reject(error);
              return;
            }
            link.close(1000);
            settle(error, true, raced);
            return;
          }
          if (decided) {
            link.close(1000);
            return;
          }
          decide(link);
          try {
            link.send(result.keys.send.seal(new Uint8Array(0)));
          } catch (error) {
            link.close(1000);
            reject(error);
            return;
          }
          context.dial.reached();
          resolve({
            session: new SecureSession(link, result.keys),
            relay: raced.relay,
            handshakeHash: result.keys.handshakeHash,
          });
        },
        (error: unknown) => {
          if (!decided) settle(error, false, raced);
        },
      );
    }
  });
}

/** The ping race: first pong wins, losers close 1000 before any other byte; message 1 only on the winner. */
async function pingRace(
  options: SessionOptions,
  relays: RelayRoles,
  context: StandbyContext,
): Promise<OpenedSession> {
  const winner = await new Promise<{ relay: string; standby: boolean; link: RelayLink }>((resolve, reject) => {
    let decided = false;
    let remaining = relays.primary.length + relays.standby.length;
    const errors: Array<{ error: unknown; handshake: boolean }> = [];
    const live = new Set<RelayLink>();
    const gate = new StandbyGate(options.clock, relays, context);
    const dials = dialAll(options, relays, gate);
    dialDeadline(options, dials);
    // The race's own 15 s: it runs until a pong, every relay failing, or expiry, open sockets or not.
    const deadline = options.clock.setTimer(RACE_LIMITS.dialMs, () => {
      if (decided) return;
      decided = true;
      gate.over();
      for (const link of live) link.close(1000);
      reject(new PenError("dial-timeout", "no relay answered within 15 s"));
    });
    const fail = (error: unknown, raced: RacedDial) => {
      errors.push({ error, handshake: false });
      gate.failed(raced, isClose(error));
      remaining -= 1;
      if (remaining === 0 && !decided) {
        decided = true;
        deadline.cancel();
        reject(pickError(errors));
      }
    };
    for (const raced of dials) {
      raced.dial.opened.then(
        (link) => {
          if (decided) {
            link.close(1000);
            return;
          }
          live.add(link);
          try {
            link.ping();
          } catch (error) {
            // A relay whose ping cannot be sent has failed; the race goes on without it.
            live.delete(link);
            link.close(1000);
            fail(error, raced);
            return;
          }
          const closedEarly = link.closed.then((code) => {
            throw new PenError("relay-closed", "closed " + code, { closeCode: code });
          });
          Promise.race([link.pong, closedEarly]).then(
            () => {
              if (decided) {
                link.close(1000);
                return;
              }
              decided = true;
              gate.over();
              deadline.cancel();
              for (const other of live) if (other !== link) other.close(1000);
              resolve({ relay: raced.relay, standby: raced.standby, link });
            },
            (error: unknown) => {
              live.delete(link);
              if (!decided) fail(error, raced);
            },
          );
        },
        (error: unknown) => {
          if (!decided) fail(error, raced);
        },
      );
    }
  });
  let result: Handshaken;
  try {
    result = await handshake(winner.link, options);
  } catch (error) {
    winner.link.close(1000);
    const badAnswer = error instanceof PenError && error.code === "bad-message-2";
    const without = (list: ReadonlyArray<string>) => list.filter((relay) => relay !== winner.relay);
    const rest = {
      primary: without(relays.primary),
      // A standby relay that failed is not asked again; one that only lost to the winner is.
      standby: without(relays.standby).filter((relay) => !context.failed.has(relay)),
    };
    if (isClose(error) === 4404) {
      if (winner.standby) context.dial.offline();
      else context.primaryOffline = true;
    }
    if (
      nodeRefused(error) ||
      badAnswer ||
      rest.primary.length + rest.standby.length === 0 ||
      (error instanceof PenError && error.code === "random-unavailable")
    ) {
      throw error;
    }
    return pingRace(options, rest, context);
  }
  try {
    winner.link.send(result.keys.send.seal(new Uint8Array(0)));
  } catch (error) {
    winner.link.close(1000);
    throw error;
  }
  context.dial.reached();
  return {
    session: new SecureSession(winner.link, result.keys),
    relay: winner.relay,
    handshakeHash: result.keys.handshakeHash,
  };
}
