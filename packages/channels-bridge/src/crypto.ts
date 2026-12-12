import { BridgeError, type Ed25519PublicJwk } from "./types.ts";

const TEXT_ENCODER = new TextEncoder();
const TEXT_DECODER = new TextDecoder();

const BASE64URL_RE = /^[A-Za-z0-9_-]+$/;
const HEX_RE = /^[0-9a-fA-F]+$/;

function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return copy.buffer;
}

export function utf8Encode(text: string): Uint8Array {
  return TEXT_ENCODER.encode(text);
}

export function utf8Decode(bytes: Uint8Array): string {
  return TEXT_DECODER.decode(bytes);
}

export function base64UrlEncode(bytes: Uint8Array): string {
  const parts: string[] = [];
  for (let i = 0; i < bytes.length; i += 0x8000) {
    parts.push(String.fromCharCode.apply(null, Array.from(bytes.subarray(i, i + 0x8000))));
  }
  return btoa(parts.join("")).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

export function base64UrlDecode(input: string): Uint8Array | null {
  if (input.length === 0 || !BASE64URL_RE.test(input)) {
    return null;
  }
  const rem = input.length % 4;
  if (rem === 1) {
    return null;
  }
  const padded =
    input.replace(/-/g, "+").replace(/_/g, "/") +
    (rem === 0 ? "" : "=".repeat(4 - rem));
  try {
    const binary = atob(padded);
    const out = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      out[i] = binary.charCodeAt(i);
    }
    return out;
  } catch {
    return null;
  }
}

export function hexEncode(bytes: Uint8Array): string {
  const out: string[] = [];
  for (let i = 0; i < bytes.length; i += 1) {
    const b = bytes[i] ?? 0;
    out.push(b.toString(16).padStart(2, "0"));
  }
  return out.join("");
}

export function hexDecode(hex: string): Uint8Array | null {
  if (hex.length === 0 || hex.length % 2 !== 0 || !HEX_RE.test(hex)) {
    return null;
  }
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i += 1) {
    const parsed = Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16);
    if (Number.isNaN(parsed)) {
      return null;
    }
    out[i] = parsed;
  }
  return out;
}

export function constantTimeEqual(a: Uint8Array, b: Uint8Array): boolean {
  const maxLen = Math.max(a.length, b.length);
  let diff = a.length ^ b.length;
  for (let i = 0; i < maxLen; i += 1) {
    diff |= (a[i] ?? 0) ^ (b[i] ?? 0);
  }
  return diff === 0;
}

export function constantTimeEqualText(a: string, b: string): boolean {
  return constantTimeEqual(utf8Encode(a), utf8Encode(b));
}

export async function hmacSha256(secret: string, message: string): Promise<Uint8Array> {
  const key = await crypto.subtle.importKey(
    "raw",
    toArrayBuffer(utf8Encode(secret)),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const sig = await crypto.subtle.sign("HMAC", key, toArrayBuffer(utf8Encode(message)));
  return new Uint8Array(sig);
}

export async function sha256Base64Url(message: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", toArrayBuffer(utf8Encode(message)));
  return base64UrlEncode(new Uint8Array(digest));
}

export function randomBase64Url(byteLen: number): string {
  const bytes = new Uint8Array(byteLen);
  crypto.getRandomValues(bytes);
  return base64UrlEncode(bytes);
}

export async function verifyEd25519JwkSignature(
  jwk: Ed25519PublicJwk,
  signingInput: string,
  signature: Uint8Array,
): Promise<boolean> {
  if (signature.byteLength !== 64) {
    return false;
  }
  try {
    const key = await crypto.subtle.importKey(
      "jwk",
      { kty: "OKP", crv: "Ed25519", x: jwk.x },
      "Ed25519",
      false,
      ["verify"],
    );
    return await crypto.subtle.verify(
      "Ed25519",
      key,
      toArrayBuffer(signature),
      toArrayBuffer(utf8Encode(signingInput)),
    );
  } catch {
    return false;
  }
}

export async function verifyEd25519RawHexSignature(
  publicKeyHex: string,
  message: string,
  signatureHex: string,
): Promise<boolean> {
  const rawKey = hexDecode(publicKeyHex);
  const rawSig = hexDecode(signatureHex);
  if (rawKey === null || rawSig === null || rawKey.byteLength !== 32 || rawSig.byteLength !== 64) {
    return false;
  }
  try {
    const key = await crypto.subtle.importKey(
      "raw",
      toArrayBuffer(rawKey),
      "Ed25519",
      false,
      ["verify"],
    );
    return await crypto.subtle.verify(
      "Ed25519",
      key,
      toArrayBuffer(rawSig),
      toArrayBuffer(utf8Encode(message)),
    );
  } catch {
    return false;
  }
}

export function jsonResponse(
  data: unknown,
  status = 200,
  extraHeaders?: Record<string, string>,
): Response {
  const headers = new Headers({
    "content-type": "application/json; charset=utf-8",
    "cache-control": "no-store",
  });
  if (extraHeaders !== undefined) {
    for (const [k, v] of Object.entries(extraHeaders)) {
      headers.set(k, v);
    }
  }
  return new Response(JSON.stringify(data), { status, headers });
}

export function errorResponse(err: unknown): Response {
  if (err instanceof BridgeError) {
    return jsonResponse({ error: err.code, message: err.message }, err.status);
  }
  return jsonResponse({ error: "internal_error", message: "Unexpected bridge error" }, 500);
}

export function findDuplicateQueryParam(
  url: URL,
  names?: readonly string[],
): string | null {
  const seen = new Set<string>();
  const watch = names !== undefined ? new Set(names) : null;
  let duplicate: string | null = null;
  url.searchParams.forEach((_value, key) => {
    if (duplicate !== null) {
      return;
    }
    if (watch !== null && !watch.has(key)) {
      return;
    }
    if (seen.has(key)) {
      duplicate = key;
      return;
    }
    seen.add(key);
  });
  return duplicate;
}

export async function readBodyWithLimit(
  request: Request,
  maxBytes: number,
): Promise<string> {
  const contentLengthHeader = request.headers.get("content-length");
  if (contentLengthHeader !== null) {
    const declared = Number.parseInt(contentLengthHeader, 10);
    if (Number.isFinite(declared) && declared > maxBytes) {
      throw new BridgeError(413, "payload_too_large", `Body exceeds ${maxBytes} bytes`);
    }
  }
  if (request.body === null) {
    return "";
  }
  const reader = request.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) {
        break;
      }
      if (value !== undefined) {
        total += value.byteLength;
        if (total > maxBytes) {
          await reader.cancel("payload_too_large").catch(() => undefined);
          throw new BridgeError(413, "payload_too_large", `Body exceeds ${maxBytes} bytes`);
        }
        chunks.push(value);
      }
    }
  } finally {
    reader.releaseLock();
  }
  const merged = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return utf8Decode(merged);
}

export async function parseJsonBody<T>(
  request: Request,
  maxBytes: number,
): Promise<T> {
  const raw = await readBodyWithLimit(request, maxBytes);
  try {
    return JSON.parse(raw) as T;
  } catch {
    throw new BridgeError(400, "invalid_json", "Request body must be valid JSON");
  }
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function readStringField(
  obj: Record<string, unknown>,
  key: string,
): string | undefined {
  const v = obj[key];
  return typeof v === "string" ? v : undefined;
}
