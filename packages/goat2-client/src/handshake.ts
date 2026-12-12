// The inbound side of a host socket, shared by the Web transport (apps/web/src/host/transport.ts) and the phone wire
// (packages/client-runtime/src/goat2/wire.ts, phoneHello.ts): one text frame -> one frame object, and the phone
// router's phone_hello handshake with its protocol version gate. Pure: callers own the socket and the error text.
import {
  HOST_TYPES,
  PHONE_WIRE_PROTOCOL_VERSION,
  PHONE_WIRE_MIN_PROTOCOL_VERSION,
  decodePhoneHello,
  exceedsHostFrameLimit,
  type DecodedPhoneHello,
} from "./wire.ts";

/** Why one inbound socket message is not a host frame. */
export type InboundFrameRejection = "not_text" | "too_large" | "invalid_json" | "not_object";

/** A JSON object with a string type: the shape every host frame has. Its fields are not checked further. */
export type RawHostFrame = { readonly type: string } & Readonly<Record<string, unknown>>;

export type InboundFrameParse =
  | { readonly ok: true; readonly frame: RawHostFrame }
  | { readonly ok: false; readonly reason: InboundFrameRejection };

/**
 * One socket message as a host frame: a text message within HOST_FRAME_MAX_BYTES (the host never sends more:
 * goat2-host-ws ws/mod.rs) holding a JSON object with a string type.
 */
export function parseInboundFrame(data: unknown): InboundFrameParse {
  if (typeof data !== "string") return { ok: false, reason: "not_text" };
  if (exceedsHostFrameLimit(data)) return { ok: false, reason: "too_large" };
  let raw: unknown;
  try {
    raw = JSON.parse(data);
  } catch {
    return { ok: false, reason: "invalid_json" };
  }
  if (!raw || typeof raw !== "object" || Array.isArray(raw) || typeof (raw as { type?: unknown }).type !== "string") {
    return { ok: false, reason: "not_object" };
  }
  return { ok: true, frame: raw as RawHostFrame };
}

/**
 * Parses either a text frame or a binary `client_ws.zstd/1` frame (`ArrayBuffer` / `Uint8Array`)
 * through an optional synchronous binary decoder. Fails closed as `"not_text"` when no binary
 * decoder is provided or decoding fails.
 */
export function parseInboundWireMessage(
  data: unknown,
  decodeBinary?: (bytes: Uint8Array) => string | null,
): InboundFrameParse {
  if (typeof data === "string") return parseInboundFrame(data);
  if (!decodeBinary) return { ok: false, reason: "not_text" };
  let bytes: Uint8Array | null = null;
  if (data instanceof Uint8Array) {
    bytes = data;
  } else if (data instanceof ArrayBuffer) {
    bytes = new Uint8Array(data);
  } else if (ArrayBuffer.isView(data)) {
    bytes = new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }
  if (bytes === null) return { ok: false, reason: "not_text" };
  const text = decodeBinary(bytes);
  if (text === null) return { ok: false, reason: "not_text" };
  return parseInboundFrame(text);
}

export type PhoneHelloRefusal = "not_phone_hello" | "server_too_old" | "server_too_new";

export type PhoneHelloAcceptance =
  | { readonly ok: true; readonly hello: DecodedPhoneHello }
  | { readonly ok: false; readonly reason: PhoneHelloRefusal };

/**
 * Accept the phone router's first frame only when its protocol range overlaps the client's range.
 */
export function acceptPhoneHello(
  raw: unknown,
  clientProtocolVersion: number = PHONE_WIRE_PROTOCOL_VERSION,
): PhoneHelloAcceptance {
  const hello = decodePhoneHello(raw);
  if (!hello) return { ok: false, reason: "not_phone_hello" };
  if (hello.hello.protocolVersion < PHONE_WIRE_MIN_PROTOCOL_VERSION) return { ok: false, reason: "server_too_old" };
  if (hello.hello.minProtocolVersion > clientProtocolVersion) return { ok: false, reason: "server_too_new" };
  return { ok: true, hello };
}

export type PhoneHandshakeStep =
  /** The first frame was an accepted phone_hello. */
  | { readonly kind: "hello"; readonly hello: DecodedPhoneHello }
  /** A host frame after the hello, of a type this client knows: dispatch it. */
  | { readonly kind: "frame" }
  /** A frame of a type this client does not know (a newer host): drop it, the connection stays up. */
  | { readonly kind: "unknown" }
  /** The connection is broken by protocol: close it. */
  | { readonly kind: "refused"; readonly reason: PhoneHelloRefusal | "duplicate_hello" };

export interface PhoneHandshake {
  /** Steps one parsed frame through the handshake. */
  readonly receive: (frame: RawHostFrame) => PhoneHandshakeStep;
  /** The accepted hello, once there is one. */
  readonly hello: () => DecodedPhoneHello | undefined;
}

/** Handshake state of one phone socket: the first frame must be phone_hello, and only the first. */
export function createPhoneHandshake(clientProtocolVersion: number = PHONE_WIRE_PROTOCOL_VERSION): PhoneHandshake {
  let greeting: DecodedPhoneHello | undefined;
  return {
    receive: (frame) => {
      if (!greeting) {
        const accepted = acceptPhoneHello(frame, clientProtocolVersion);
        if (!accepted.ok) return { kind: "refused", reason: accepted.reason };
        greeting = accepted.hello;
        return { kind: "hello", hello: accepted.hello };
      }
      if (frame.type === "phone_hello") return { kind: "refused", reason: "duplicate_hello" };
      return HOST_TYPES.has(frame.type) ? { kind: "frame" } : { kind: "unknown" };
    },
    hello: () => greeting,
  };
}
