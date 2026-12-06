// Opening a Pen session over the relays (CONTRACT "Several relays"): the handshake race for kind 0x01 (Go
// daemon/race.go openSessionVia) and the ping race for kinds 0x03 and 0x04 (Go relay/socket.go Racer.Dial).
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
} as const);

/** The race kind 0x03 service-pair uses: CONTRACT v1.3 races the handshake; join and kind 0x04 keep the ping race. */
export const SERVICE_PAIR_RACE: "handshake" | "ping" = "handshake";

export interface SessionOptions {
  /** Relay origins (normalized wss origins). */
  readonly relays: ReadonlyArray<string>;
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
  if (options.relays.length === 0)
    return Promise.reject(new PenError("no-relays", "no relays to dial"));
  return raceFor(options.kind, options.payload) === "ping"
    ? pingRace(options, options.relays)
    : handshakeRace(options);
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

function dialAll(
  options: SessionOptions,
  relays: ReadonlyArray<string>,
): Array<{ relay: string; dial: PendingDial }> {
  return relays.map((relay) => {
    try {
      return {
        relay,
        dial: dialRelay({
          relay,
          nodeId: options.nodeId,
          factory: options.factory,
          clock: options.clock,
          entitlementToken: options.entitlementToken,
        }),
      };
    } catch (error) {
      // A relay whose socket cannot be made has failed like a dial that did not connect; the others still race.
      return { relay, dial: { opened: Promise.reject(error), abandon: () => undefined } };
    }
  });
}

function handshakeRace(options: SessionOptions): Promise<OpenedSession> {
  return new Promise((resolve, reject) => {
    let decided = false;
    let remaining = options.relays.length;
    const errors: Array<{ error: unknown; handshake: boolean }> = [];
    const live = new Set<RelayLink>();
    const dials = dialAll(options, options.relays);
    dialDeadline(options, dials);
    const decide = (keep: RelayLink | undefined) => {
      decided = true;
      for (const link of live) if (link !== keep) link.close(1000);
    };
    const settle = (error: unknown, handshakeError: boolean) => {
      errors.push({ error, handshake: handshakeError });
      remaining -= 1;
      if (remaining === 0 && !decided) {
        decide(undefined);
        reject(pickError(errors));
      }
    };
    for (const { relay, dial } of dials) {
      dial.opened.then(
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
            settle(error, true);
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
          resolve({
            session: new SecureSession(link, result.keys),
            relay,
            handshakeHash: result.keys.handshakeHash,
          });
        },
        (error: unknown) => {
          if (!decided) settle(error, false);
        },
      );
    }
  });
}

/** The ping race: first pong wins, losers close 1000 before any other byte; message 1 only on the winner. */
async function pingRace(
  options: SessionOptions,
  relays: ReadonlyArray<string>,
): Promise<OpenedSession> {
  const winner = await new Promise<{ relay: string; link: RelayLink }>((resolve, reject) => {
    let decided = false;
    let remaining = relays.length;
    const errors: Array<{ error: unknown; handshake: boolean }> = [];
    const live = new Set<RelayLink>();
    const dials = dialAll(options, relays);
    dialDeadline(options, dials);
    // The race's own 15 s: it runs until a pong, every relay failing, or expiry, open sockets or not.
    const deadline = options.clock.setTimer(RACE_LIMITS.dialMs, () => {
      if (decided) return;
      decided = true;
      for (const link of live) link.close(1000);
      reject(new PenError("dial-timeout", "no relay answered within 15 s"));
    });
    const fail = (error: unknown) => {
      errors.push({ error, handshake: false });
      remaining -= 1;
      if (remaining === 0 && !decided) {
        decided = true;
        deadline.cancel();
        reject(pickError(errors));
      }
    };
    for (const { relay, dial } of dials) {
      dial.opened.then(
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
            fail(error);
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
              deadline.cancel();
              for (const other of live) if (other !== link) other.close(1000);
              resolve({ relay, link });
            },
            (error: unknown) => {
              live.delete(link);
              if (!decided) fail(error);
            },
          );
        },
        (error: unknown) => {
          if (!decided) fail(error);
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
    const rest = relays.filter((relay) => relay !== winner.relay);
    if (
      nodeRefused(error) ||
      badAnswer ||
      rest.length === 0 ||
      (error instanceof PenError && error.code === "random-unavailable")
    ) {
      throw error;
    }
    return pingRace(options, rest);
  }
  try {
    winner.link.send(result.keys.send.seal(new Uint8Array(0)));
  } catch (error) {
    winner.link.close(1000);
    throw error;
  }
  return {
    session: new SecureSession(winner.link, result.keys),
    relay: winner.relay,
    handshakeHash: result.keys.handshakeHash,
  };
}
