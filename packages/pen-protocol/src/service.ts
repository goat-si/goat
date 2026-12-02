// @effect-diagnostics nodeBuiltinImport:off - HMAC-SHA256 for the Pen local delivery (CONTRACT "Services").
import * as NodeCrypto from "node:crypto";

// The program side of a Pen local delivery: line 1 in, line 2 out, line 3 in (CONTRACT "Local delivery").

export const PEN_SERVICE_LINE1_CAP = 128;
export const PEN_SERVICE_LINE3_CAP = 2200;

export interface PenServiceCaller {
  readonly nodeId: string;
  readonly signPub: string;
  readonly noisePub: string;
  readonly name: string;
}

export interface PenServiceIdentity {
  readonly mesh: string;
  readonly self: string;
  readonly caller: PenServiceCaller;
  readonly stream: string;
}

export interface PenServiceClient {
  readonly id: string;
  readonly noisePub: string;
}

export interface PenServicePairing {
  readonly invite: string;
  readonly noisePub: string;
  readonly sas: string;
}

export interface PenServiceMemberDeliveryIdentity extends PenServiceIdentity {
  readonly kind: "member";
}

export interface PenServiceClientDeliveryIdentity {
  readonly kind: "client";
  readonly mesh: string;
  readonly self: string;
  readonly client: PenServiceClient;
  readonly stream: string;
}

export interface PenServicePairingDeliveryIdentity {
  readonly kind: "pairing";
  readonly mesh: string;
  readonly self: string;
  readonly pairing: PenServicePairing;
  readonly stream: string;
}

export type PenServiceDeliveryIdentity =
  | PenServiceMemberDeliveryIdentity
  | PenServiceClientDeliveryIdentity
  | PenServicePairingDeliveryIdentity;

const KEY_TEXT = /^[A-Za-z0-9_-]{43}$/;
const INVITE_ID_TEXT = /^[A-Za-z0-9_-]{16}$/;
const ID = /^[a-z2-7]{26}$/;
const NODE_NAME = /^[a-z0-9][a-z0-9_.-]{0,31}$/;
const SERVICE_NAME = /^[a-z][a-z0-9-]{0,31}$/;

/** 43 canonical base64url characters that decode to 32 bytes, or null. */
export function decodeKey32(text: string): Uint8Array | null {
  if (!KEY_TEXT.test(text)) return null;
  const bytes = Buffer.from(text, "base64url");
  if (bytes.byteLength !== 32 || bytes.toString("base64url") !== text) return null;
  return new Uint8Array(bytes);
}

/** 16 canonical base64url characters that decode to 12 bytes (service invite id), or null. */
export function decodeInviteId12(text: string): Uint8Array | null {
  if (!INVITE_ID_TEXT.test(text)) return null;
  const bytes = Buffer.from(text, "base64url");
  if (bytes.byteLength !== 12 || bytes.toString("base64url") !== text) return null;
  return new Uint8Array(bytes);
}

export function encodeKey32(bytes: Uint8Array): string {
  return Buffer.from(bytes).toString("base64url");
}

export function validServiceName(name: string): boolean {
  return SERVICE_NAME.test(name) && name !== "pen";
}

function mac(key: Uint8Array, label: string, ...parts: Uint8Array[]): Buffer {
  const h = NodeCrypto.createHmac("sha256", key);
  h.update(label, "ascii");
  for (const part of parts) h.update(part);
  return h.digest();
}

function ascii(line: Uint8Array, cap: number): string {
  if (line.byteLength > cap) throw new Error("line over its cap");
  if (line.byteLength === 0 || line[line.byteLength - 1] !== 10)
    throw new Error("line does not end in LF");
  for (let i = 0; i < line.byteLength - 1; i++) {
    const c = line[i] ?? 0;
    if (c === 10 || c === 13 || c > 126 || c < 32)
      throw new Error("line holds a byte outside printable ASCII");
  }
  return Buffer.from(line.subarray(0, line.byteLength - 1)).toString("latin1");
}

/** Line 1, PENSVC/1 Nd LF: returns Nd. */
export function parseServiceHello(line: Uint8Array): Uint8Array {
  const text = ascii(line, PEN_SERVICE_LINE1_CAP);
  const nd = text.startsWith("PENSVC/1 ") ? decodeKey32(text.slice(9)) : null;
  if (nd === null) throw new Error("line 1 is not PENSVC/1 <Nd>");
  return nd;
}

/** Line 2, Ng SP A LF, for a fresh Ng. */
export function serviceAnswer(
  key: Uint8Array,
  name: string,
  nd: Uint8Array,
  ng: Uint8Array,
): Uint8Array {
  const a = mac(key, "pen-svc/1 " + name, nd, ng);
  return Buffer.from(encodeKey32(ng) + " " + encodeKey32(a) + "\n", "latin1");
}

export interface PenServicePin {
  readonly key: Uint8Array;
  readonly name: string;
  readonly nd: Uint8Array;
  readonly ng: Uint8Array;
  /** The mesh id and node id this program pinned for its machine. */
  readonly mesh: string;
  readonly self: string;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function canonicalDelivery(identity: PenServiceDeliveryIdentity): string {
  switch (identity.kind) {
    case "member": {
      const c = identity.caller;
      return JSON.stringify({
        v: 1,
        mesh: identity.mesh,
        self: identity.self,
        caller: { nodeId: c.nodeId, signPub: c.signPub, noisePub: c.noisePub, name: c.name },
        stream: identity.stream,
      });
    }
    case "client": {
      const c = identity.client;
      return JSON.stringify({
        v: 1,
        mesh: identity.mesh,
        self: identity.self,
        client: { id: c.id, noisePub: c.noisePub },
        stream: identity.stream,
      });
    }
    case "pairing": {
      const p = identity.pairing;
      return JSON.stringify({
        v: 1,
        mesh: identity.mesh,
        self: identity.self,
        pairing: { invite: p.invite, noisePub: p.noisePub, sas: p.sas },
        stream: identity.stream,
      });
    }
  }
}

function str(value: unknown): string {
  if (typeof value !== "string") throw new Error("identity member is not a string");
  return value;
}

/**
 * Line 3, J SP B LF (v1.3, CONTRACT "Identity line forms"): verifies B over J's exact bytes,
 * decodes any of the three canonical forms (`caller`, `client`, `pairing`), verifies that J is
 * byte-for-byte the canonical rendering of valid values (exact member order, no whitespace, no
 * unknown, missing or duplicate members), and checks the pinned mesh, node and service.
 */
export function verifyServiceDeliveryIdentity(
  line: Uint8Array,
  pin: PenServicePin,
): PenServiceDeliveryIdentity {
  const text = ascii(line, PEN_SERVICE_LINE3_CAP);
  const sp = text.lastIndexOf(" ");
  const b = sp > 0 ? decodeKey32(text.slice(sp + 1)) : null;
  if (b === null) throw new Error("line 3 is not <J> <B>");
  const j = text.slice(0, sp);
  const want = mac(pin.key, "pen-svc/1 pen", pin.nd, pin.ng, Buffer.from(j, "latin1"));
  if (!NodeCrypto.timingSafeEqual(want, b))
    throw new Error("line 3 does not prove the registered key");
  const parsed: unknown = JSON.parse(j);
  if (!isPlainObject(parsed)) throw new Error("J is not an object");
  const hasCaller = Object.hasOwn(parsed, "caller");
  const hasClient = Object.hasOwn(parsed, "client");
  const hasPairing = Object.hasOwn(parsed, "pairing");
  if (Number(hasCaller) + Number(hasClient) + Number(hasPairing) !== 1) {
    throw new Error("J must contain exactly one of caller, client or pairing");
  }
  const mesh = str(parsed["mesh"]);
  const self = str(parsed["self"]);
  const stream = str(parsed["stream"]);
  let identity: PenServiceDeliveryIdentity;
  let validFields: boolean;
  if (hasCaller) {
    const caller = parsed["caller"];
    if (!isPlainObject(caller)) throw new Error("J has invalid caller");
    const c: PenServiceCaller = {
      nodeId: str(caller["nodeId"]),
      signPub: str(caller["signPub"]),
      noisePub: str(caller["noisePub"]),
      name: str(caller["name"]),
    };
    identity = { kind: "member", mesh, self, caller: c, stream };
    validFields =
      ID.test(mesh) &&
      ID.test(self) &&
      ID.test(c.nodeId) &&
      decodeKey32(c.signPub) !== null &&
      decodeKey32(c.noisePub) !== null &&
      NODE_NAME.test(c.name) &&
      validServiceName(stream);
  } else if (hasClient) {
    const client = parsed["client"];
    if (!isPlainObject(client)) throw new Error("J has invalid client");
    const c: PenServiceClient = {
      id: str(client["id"]),
      noisePub: str(client["noisePub"]),
    };
    identity = { kind: "client", mesh, self, client: c, stream };
    validFields =
      ID.test(mesh) &&
      ID.test(self) &&
      ID.test(c.id) &&
      decodeKey32(c.noisePub) !== null &&
      validServiceName(stream);
  } else {
    const pairing = parsed["pairing"];
    if (!isPlainObject(pairing)) throw new Error("J has invalid pairing");
    const p: PenServicePairing = {
      invite: str(pairing["invite"]),
      noisePub: str(pairing["noisePub"]),
      sas: str(pairing["sas"]),
    };
    identity = { kind: "pairing", mesh, self, pairing: p, stream };
    validFields =
      ID.test(mesh) &&
      ID.test(self) &&
      decodeInviteId12(p.invite) !== null &&
      decodeKey32(p.noisePub) !== null &&
      decodeKey32(p.sas) !== null &&
      validServiceName(stream);
  }
  if (!validFields || canonicalDelivery(identity) !== j)
    throw new Error("J is not the exact identity line");
  if (identity.mesh !== pin.mesh || identity.self !== pin.self)
    throw new Error("J names another mesh or node");
  if (identity.stream !== pin.name) throw new Error("J names another service");
  return identity;
}

/**
 * Line 3, J SP B LF (v1.2 member-only): verifies B over J's exact bytes, accepts only the member
 * (`caller`) form, checks canonical rendering and valid values, and checks the pinned mesh, node
 * and service. Refuses client and pairing forms.
 */
export function verifyServiceIdentity(line: Uint8Array, pin: PenServicePin): PenServiceIdentity {
  const identity = verifyServiceDeliveryIdentity(line, pin);
  if (identity.kind !== "member") throw new Error("J has no caller");
  return {
    mesh: identity.mesh,
    self: identity.self,
    caller: identity.caller,
    stream: identity.stream,
  };
}
