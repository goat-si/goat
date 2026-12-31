// The encrypted line to the host: pairing by code, the Noise handshake, and frames in records. The host's end is
// crates/goat2-host-screen/src/chrome_bridge/ws_bridge/session.rs.
import { concatBytes } from "@goat2/pen-protocol/client/bytes";
import type { KeyPair } from "@goat2/pen-protocol/client/crypto";
import { Kind, MAX_PLAINTEXT, startInitiator, type SessionKeys } from "@goat2/pen-protocol/client/noise";
import type { Random } from "@goat2/pen-protocol/client/runtime";
import { randomScalar, startCpace } from "./cpace.ts";
import { MAX_CLIENT_FRAME_BYTES, MAX_HOST_FRAME_BYTES } from "./protocol.ts";

/** The WebSocket subprotocol, and the CPace channel identifier. */
export const LINE_PROTOCOL = "goat2-chrome.1";
const PAIR = 0x10;
/** A record that holds the host's Pen address as JSON, or null. Frames have 0 and 1. */
const ROUTE = 2;
const MAX_PART = MAX_PLAINTEXT - 1;
const UTF8 = new TextEncoder();

/** One message each way. `next` rejects once the connection ended. */
export interface Messages {
  send(message: Uint8Array): void;
  next(): Promise<Uint8Array>;
}

export interface LineOptions {
  readonly extensionId: string;
  /** The Noise protocol prefix of the host's channel. */
  readonly proto: string;
  /** This profile's key. It stays the same over every pairing, so the host replaces its entry. */
  readonly browserKey: KeyPair;
  readonly random: Random;
}

/** Frames as records. A record's nonce is its place on the line, so a repeated, lost or moved record ends it. */
export class Line {
  readonly #keys: SessionKeys;
  #parts: Uint8Array[] = [];
  #size = 0;
  /** Takes what the host says of its Pen address. */
  onRoute: (route: unknown) => void = () => {};

  constructor(keys: SessionKeys) {
    this.#keys = keys;
  }

  seal(frame: Uint8Array): Uint8Array[] {
    if (frame.length === 0 || frame.length > MAX_CLIENT_FRAME_BYTES) {
      throw new Error("The frame size is not valid.");
    }
    const records: Uint8Array[] = [];
    for (let at = 0; at < frame.length; at += MAX_PART) {
      const last = at + MAX_PART >= frame.length ? 1 : 0;
      const part = frame.subarray(at, at + MAX_PART);
      records.push(this.#keys.send.seal(concatBytes(Uint8Array.of(last), part)));
    }
    return records;
  }

  /** The frame this record completes, or null while more records follow. Skips the kinds a newer host may send. */
  open(record: Uint8Array): Uint8Array | null {
    const plain = this.#keys.recv.open(record);
    if (plain[0] === ROUTE) this.onRoute(JSON.parse(new TextDecoder().decode(plain.subarray(1))));
    if (plain[0] !== undefined && plain[0] > 1) return null;
    const part = plain.subarray(1);
    this.#size += part.length;
    if (part.length === 0 || this.#size > MAX_HOST_FRAME_BYTES) {
      throw new Error("The host sent a frame that is not valid.");
    }
    this.#parts.push(part);
    if (plain[0] === 0) return null;
    const frame = concatBytes(...this.#parts);
    this.#parts = [];
    this.#size = 0;
    return frame;
  }
}

async function handshake(messages: Messages, options: LineOptions, hostKey: Uint8Array, psk?: Uint8Array): Promise<Line> {
  const initiator = startInitiator({
    kind: psk === undefined ? Kind.Session : Kind.Join,
    nodeId: `chrome-ws:${options.extensionId}`,
    remoteStatic: hostKey,
    localStatic: options.browserKey,
    payload: { v: 1, stream: "chrome" },
    proto: options.proto,
    random: options.random,
    ...(psk === undefined ? {} : { psk }),
  });
  messages.send(initiator.message1);
  const keys = initiator.readMessage2(await messages.next());
  messages.send(keys.send.seal(new Uint8Array(0)));
  return new Line(keys);
}

/** A line to the host this browser is paired with. Only the holder of `hostKey` can answer. */
export function openLine(messages: Messages, options: LineOptions, hostKey: Uint8Array): Promise<Line> {
  return handshake(messages, options, hostKey);
}

/**
 * Pairs with the host that shows `code`. The code is spent once this sends its share, also when the pairing fails, so
 * a caller never tries one twice. `hostKey` is proved only by the host's first frame on the line.
 */
export async function pairLine(messages: Messages, options: LineOptions, code: string): Promise<{ line: Line; hostKey: Uint8Array }> {
  const sid = options.random(16);
  const input = {
    code: UTF8.encode(code),
    channel: UTF8.encode(LINE_PROTOCOL),
    sid,
    ada: UTF8.encode(options.extensionId),
  };
  const cpace = await startCpace(input, randomScalar(options.random(64)));
  messages.send(concatBytes(Uint8Array.of(PAIR), sid, cpace.share));
  const answer = await messages.next();
  if (answer.length !== 65 || answer[0] !== PAIR) throw new Error("The pairing answer is not valid.");
  const hostKey = answer.slice(33);
  const key = await cpace.key(answer.slice(1, 33), hostKey);
  return { line: await handshake(messages, options, hostKey, key.slice(0, 32)), hostKey };
}
