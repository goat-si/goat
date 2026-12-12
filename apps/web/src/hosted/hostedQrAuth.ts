// Scenario 2: Ephemeral Temporary Web QR Login external store (C4 T1/T3/T6/T7).
// Strictly memory-only: ZERO localStorage, sessionStorage, IndexedDB, or persistent cookie writes.
// Generates ephemeral Ed25519 + X25519 keypairs in memory, validates canonical HTTPS origin via
// `@goat2/shared/qrApproval`, displays a 60s QR URI (`goat2-approve:web/v1?...`, NEVER containing
// the 2-digit numberMatch), polls `/v1/web/qr/poll` with an Ed25519 PoP signature, and wipes
// private key material best-effort on pagehide / beforeunload / bfcache restore / expiry / cancel.
import { type SnapshotSource, useSelectedSnapshot } from "../lib/selectedSnapshot.ts";
import { toBase64Url } from "@goat2/pen-protocol/client/bytes";
import { generateEd25519, generateX25519, KEY_LENGTH, type KeyPair } from "@goat2/pen-protocol/client/crypto";
import type { Random } from "@goat2/pen-protocol/client/runtime";
import {
  buildTempWebQrUri,
  computeDevicePubKeyHashBase64Url,
  lp,
  TEMP_WEB_QR_DEFAULT_TTL_SEC,
  TEMP_WEB_SESSION_SCOPE,
  validateTempWebOrigin,
} from "@goat2/shared/qrApproval";
import {
  DEFAULT_HOSTED_AUTH_ORIGIN,
  DEFAULT_HOSTED_RELAY_ORIGIN,
  enterHostedTemporaryWebSession,
  signOutHostedAuth,
  wipeHostedSessionKeys,
  type HostedAuthHost,
  type TempWebGrantWire,
} from "./hostedAuth.ts";

export type HostedQrLoginPhase =
  | "idle"
  | "starting"
  | "pending"
  | "approved"
  | "expired"
  | "denied"
  | "burned"
  | "error";

export interface HostedQrLoginSnapshot {
  readonly phase: HostedQrLoginPhase;
  readonly qrSessionId: string | null;
  readonly nonce: string | null;
  readonly qrUri: string | null;
  readonly numberMatch: string | null;
  readonly origin: string | null;
  readonly expiresAtMs: number | null;
  readonly nowMs: number;
  readonly error: string | null;
  readonly fakeMode: "hosted-qr" | null;
}

type FetchLike = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
type Ed25519SignFn = (privateKey32: Uint8Array, message: Uint8Array) => Promise<Uint8Array>;

const WEB_QR_POLL_PREFIX = "goat2-web-qr-poll/v1\x00";
const POLL_INTERVAL_MS = 2_000;
const TWO_DIGIT_RE = /^\d{2}$/;
const ED25519_PKCS8_PREFIX = new Uint8Array([
  0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
]);
const utf8Encoder = new TextEncoder();

function defaultBrowserRandom(length: number): Uint8Array {
  const bytes = new Uint8Array(length);
  globalThis.crypto.getRandomValues(bytes);
  return bytes;
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asNonEmptyString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
}

function asFiniteNumber(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function concatBytes(parts: ReadonlyArray<Uint8Array>): Uint8Array {
  let total = 0;
  for (const part of parts) total += part.length;
  const out = new Uint8Array(total);
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

/** Canonical length-prefixed Ed25519 PoP transcript for `POST /v1/web/qr/poll` (matches Go `login.WebQRPollMessage`). */
export function buildWebQrPollTranscript(qrSessionId: string, nonce: string): Uint8Array {
  return concatBytes([utf8Encoder.encode(WEB_QR_POLL_PREFIX), lp(qrSessionId), lp(nonce)]);
}

async function defaultSignEd25519(privateKey32: Uint8Array, message: Uint8Array): Promise<Uint8Array> {
  if (privateKey32.length !== KEY_LENGTH) {
    throw new Error("invalid_ed25519_private_key");
  }
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) {
    throw new Error("webcrypto_ed25519_unavailable");
  }
  const pkcs8 = new Uint8Array(ED25519_PKCS8_PREFIX.length + KEY_LENGTH);
  pkcs8.set(ED25519_PKCS8_PREFIX, 0);
  pkcs8.set(privateKey32, ED25519_PKCS8_PREFIX.length);
  try {
    const key = await subtle.importKey("pkcs8", pkcs8, "Ed25519", false, ["sign"]);
    const copy = new Uint8Array(message.byteLength);
    copy.set(message);
    const sig = await subtle.sign("Ed25519", key, copy);
    return new Uint8Array(sig);
  } finally {
    pkcs8.fill(0);
  }
}

function detectBrowserLabel(): string {
  if (typeof navigator === "undefined" || typeof navigator.userAgent !== "string") {
    return "Web Browser";
  }
  const ua = navigator.userAgent;
  const browser = /Edg\//.test(ua)
    ? "Edge"
    : /Chrome\//.test(ua)
      ? "Chrome"
      : /Firefox\//.test(ua)
        ? "Firefox"
        : /Safari\//.test(ua)
          ? "Safari"
          : "Web Browser";
  const os = /Mac OS X|Macintosh/.test(ua)
    ? "macOS"
    : /Windows/.test(ua)
      ? "Windows"
      : /Linux/.test(ua)
        ? "Linux"
        : "";
  return os ? `${browser} on ${os}` : browser;
}

function parseTempWebGrant(raw: unknown): TempWebGrantWire | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  if (rec.v !== 1 || rec.scope !== TEMP_WEB_SESSION_SCOPE) return null;
  const grantId = asNonEmptyString(rec.grantId);
  const accountId = asNonEmptyString(rec.accountId);
  const meshId = asNonEmptyString(rec.meshId);
  const targetNodeId = asNonEmptyString(rec.targetNodeId);
  const sessionId = asNonEmptyString(rec.sessionId);
  const nonce = asNonEmptyString(rec.nonce);
  const origin = asNonEmptyString(rec.origin);
  const webSignPub = asNonEmptyString(rec.webSignPub);
  const webNoisePub = asNonEmptyString(rec.webNoisePub);
  const approverPhoneId = asNonEmptyString(rec.approverPhoneId);
  const approverSignPub = asNonEmptyString(rec.approverSignPub);
  const sig = asNonEmptyString(rec.sig);
  const issuedAtMs = asFiniteNumber(rec.issuedAtMs);
  const expiresAtMs = asFiniteNumber(rec.expiresAtMs);
  const idleTimeoutMs = asFiniteNumber(rec.idleTimeoutMs);
  if (
    !grantId ||
    !accountId ||
    !meshId ||
    !targetNodeId ||
    !sessionId ||
    !nonce ||
    !origin ||
    !webSignPub ||
    !webNoisePub ||
    !approverPhoneId ||
    !approverSignPub ||
    !sig ||
    issuedAtMs === null ||
    expiresAtMs === null ||
    idleTimeoutMs === null
  ) {
    return null;
  }
  const browserLabel = asNonEmptyString(rec.browserLabel);
  const ipRegion = asNonEmptyString(rec.ipRegion);
  return {
    v: 1,
    grantId,
    accountId,
    meshId,
    targetNodeId,
    sessionId,
    nonce,
    origin,
    webSignPub,
    webNoisePub,
    scope: TEMP_WEB_SESSION_SCOPE,
    issuedAtMs,
    expiresAtMs,
    idleTimeoutMs,
    approverPhoneId,
    approverSignPub,
    ...(browserLabel ? { browserLabel } : {}),
    ...(ipRegion ? { ipRegion } : {}),
    sig,
  };
}

function parsePollHosts(rec: Record<string, unknown>, targetNodeId: string): ReadonlyArray<HostedAuthHost> {
  const candidates: unknown[] = [];
  if (Array.isArray(rec.hosts)) candidates.push(...rec.hosts);
  if (rec.host !== undefined) candidates.push(rec.host);
  const hosts: HostedAuthHost[] = [];
  for (const entry of candidates) {
    const h = asRecord(entry);
    if (!h) continue;
    const nodeId = asNonEmptyString(h.nodeId) ?? targetNodeId;
    const name = asNonEmptyString(h.name) ?? "GOAT 2 Host";
    const noisePub = asNonEmptyString(h.noisePub);
    const signPub = asNonEmptyString(h.signPub) ?? "";
    const deviceKind = asNonEmptyString(h.deviceKind) ?? "host";
    if (!noisePub) continue;
    hosts.push({ nodeId, name, noisePub, signPub, deviceKind });
  }
  return hosts;
}

// ---------- External Store State (Memory-Only, Zero React useEffect) ----------

function makeInitialState(): HostedQrLoginSnapshot {
  return {
    phase: "idle",
    qrSessionId: null,
    nonce: null,
    qrUri: null,
    numberMatch: null,
    origin: null,
    expiresAtMs: null,
    nowMs: Date.now(),
    error: null,
    fakeMode: null,
  };
}

let qrState: HostedQrLoginSnapshot = makeInitialState();
const qrListeners = new Set<() => void>();
let qrGeneration = 0;
let pendingLocalSign: KeyPair | null = null;
let pendingLocalNoise: KeyPair | null = null;
let pollTimer: ReturnType<typeof setInterval> | null = null;
let tickTimer: ReturnType<typeof setInterval> | null = null;
let activeAbort: AbortController | null = null;
let pollInFlight = false;
let removeLifecycleListeners: (() => void) | null = null;

let testEnabledOverride: boolean | undefined;
let testAuthOriginOverride: string | undefined;
let testFetchOverride: FetchLike | undefined;
let testRandomOverride: Random | undefined;
let testSignOverride: Ed25519SignFn | undefined;
let testAllowLoopbackOverride: boolean | undefined;
let testOriginOverride: string | undefined;

function emitQr(next: HostedQrLoginSnapshot): void {
  qrState = next;
  for (const listener of qrListeners) listener();
}

function clearTimersAndAbort(): void {
  if (pollTimer !== null) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
  if (tickTimer !== null) {
    clearInterval(tickTimer);
    tickTimer = null;
  }
  if (activeAbort !== null) {
    activeAbort.abort();
    activeAbort = null;
  }
  pollInFlight = false;
}

function detachLifecycleListeners(): void {
  if (removeLifecycleListeners !== null) {
    removeLifecycleListeners();
    removeLifecycleListeners = null;
  }
}

function attachLifecycleListeners(): void {
  if (removeLifecycleListeners !== null || typeof window === "undefined") return;
  const onUnload = (): void => {
    wipeEphemeralKeys();
    wipeHostedSessionKeys();
  };
  const onPageShow = (event: PageTransitionEvent): void => {
    if (event.persisted) {
      wipeEphemeralKeys();
      signOutHostedAuth();
    }
  };
  window.addEventListener("pagehide", onUnload);
  window.addEventListener("beforeunload", onUnload);
  window.addEventListener("pageshow", onPageShow);
  removeLifecycleListeners = () => {
    window.removeEventListener("pagehide", onUnload);
    window.removeEventListener("beforeunload", onUnload);
    window.removeEventListener("pageshow", onPageShow);
  };
}

/**
 * Capability gate: disabled by default on production hosted web until the matching external
 * `goat-cloud` worker endpoints deploy, enabled when `VITE_GOAT2_HOSTED_QR_LOGIN=1` or in test/fake scenes.
 */
export function isHostedQrLoginEnabled(): boolean {
  if (testEnabledOverride !== undefined) return testEnabledOverride;
  if (qrState.fakeMode !== null) return true;
  return import.meta.env.VITE_GOAT2_HOSTED_QR_LOGIN === "1";
}

/**
 * Best-effort zeroing of ephemeral private keys in JS memory, invalidates any in-flight poll
 * via generation fence, clears timers, and resets pending QR state.
 */
export function wipeEphemeralKeys(nextPhase: HostedQrLoginPhase = "idle", error: string | null = null): void {
  qrGeneration += 1;
  clearTimersAndAbort();
  detachLifecycleListeners();
  if (pendingLocalSign !== null) {
    try {
      pendingLocalSign.privateKey.fill(0);
    } catch {
      // Ignore detached buffers.
    }
    pendingLocalSign = null;
  }
  if (pendingLocalNoise !== null) {
    try {
      pendingLocalNoise.privateKey.fill(0);
    } catch {
      // Ignore detached buffers.
    }
    pendingLocalNoise = null;
  }
  if (nextPhase === "idle") {
    emitQr(makeInitialState());
  } else {
    emitQr({
      ...qrState,
      phase: nextPhase,
      qrUri: null,
      error,
      nowMs: Date.now(),
    });
  }
}

export function cancelHostedQrLogin(): void {
  wipeEphemeralKeys("idle", null);
}

export interface StartHostedQrLoginOptions {
  readonly authOrigin?: string;
  readonly origin?: string;
  readonly allowLoopbackForTests?: boolean;
  readonly fetchImpl?: FetchLike;
  readonly random?: Random;
  readonly signImpl?: Ed25519SignFn;
  readonly browserLabel?: string;
}

export async function startHostedQrLogin(opts?: StartHostedQrLoginOptions): Promise<HostedQrLoginSnapshot> {
  if (qrState.fakeMode === "hosted-qr") {
    const now = Date.now();
    const fakeSnap = buildFakeHostedQrSnapshot(now);
    emitQr(fakeSnap);
    return fakeSnap;
  }

  wipeEphemeralKeys("idle", null);
  const gen = qrGeneration;
  const allowLoopback = opts?.allowLoopbackForTests ?? testAllowLoopbackOverride ?? false;
  const rawOrigin =
    opts?.origin ??
    testOriginOverride ??
    (typeof window !== "undefined" && window.location?.origin ? window.location.origin : "");
  const originCheck = validateTempWebOrigin(rawOrigin, { allowLoopbackForTests: allowLoopback });
  if (!originCheck.ok) {
    const failed: HostedQrLoginSnapshot = {
      ...makeInitialState(),
      phase: "error",
      origin: rawOrigin || null,
      error: originCheck.reason,
      nowMs: Date.now(),
    };
    emitQr(failed);
    return failed;
  }

  const random = opts?.random ?? testRandomOverride ?? defaultBrowserRandom;
  const fetchFn = opts?.fetchImpl ?? testFetchOverride ?? globalThis.fetch;
  const signFn = opts?.signImpl ?? testSignOverride ?? defaultSignEd25519;
  const authBase = (opts?.authOrigin ?? testAuthOriginOverride ?? DEFAULT_HOSTED_AUTH_ORIGIN).replace(/\/+$/, "");

  const localSign = generateEd25519(random);
  const localNoise = generateX25519(random);
  const nonceBytes = random(16);
  const nonce = toBase64Url(nonceBytes);
  const webSignPub = toBase64Url(localSign.publicKey);
  const webNoisePub = toBase64Url(localNoise.publicKey);
  const expectedPubHash = computeDevicePubKeyHashBase64Url(localSign.publicKey, localNoise.publicKey);

  pendingLocalSign = localSign;
  pendingLocalNoise = localNoise;
  attachLifecycleListeners();

  const controller = new AbortController();
  activeAbort = controller;
  emitQr({
    ...makeInitialState(),
    phase: "starting",
    origin: originCheck.origin,
    nowMs: Date.now(),
  });

  try {
    const res = await fetchFn(`${authBase}/v1/web/qr/start`, {
      method: "POST",
      cache: "no-store",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        nonce,
        origin: originCheck.origin,
        webSignPub,
        webNoisePub,
        browserLabel: opts?.browserLabel ?? detectBrowserLabel(),
      }),
      signal: controller.signal,
    });
    if (gen !== qrGeneration || controller.signal.aborted) {
      return qrState;
    }
    if (!res.ok) {
      let detail = `QR sign-in could not start (${res.status})`;
      try {
        const body = asRecord(await res.json());
        const msg = asNonEmptyString(body?.message) ?? asNonEmptyString(body?.error);
        if (msg) detail = msg;
      } catch {
        // Ignore non-JSON bodies.
      }
      wipeEphemeralKeys("error", detail);
      return qrState;
    }
    const raw = asRecord(await res.json());
    if (gen !== qrGeneration || controller.signal.aborted) {
      return qrState;
    }
    const qrSessionId = asNonEmptyString(raw?.qrSessionId) ?? asNonEmptyString(raw?.sessionId);
    const respNonce = asNonEmptyString(raw?.nonce);
    const numberMatch = asNonEmptyString(raw?.numberMatch);
    const expiresAtMs = asFiniteNumber(raw?.expiresAtMs);
    const respOrigin = asNonEmptyString(raw?.origin) ?? originCheck.origin;
    const respPubHash = asNonEmptyString(raw?.webPubKeyHash) ?? expectedPubHash;

    if (
      !qrSessionId ||
      respNonce !== nonce ||
      !numberMatch ||
      !TWO_DIGIT_RE.test(numberMatch) ||
      expiresAtMs === null ||
      respOrigin !== originCheck.origin ||
      respPubHash !== expectedPubHash
    ) {
      wipeEphemeralKeys("error", "Malformed QR sign-in challenge from server.");
      return qrState;
    }

    const now = Date.now();
    const expSec = Math.floor(expiresAtMs / 1000);
    const qrUri = buildTempWebQrUri({
      qrSessionId,
      nonce,
      webPubKeyHash: expectedPubHash,
      origin: originCheck.origin,
      expSec,
      nowMs: Math.min(now, Math.max(0, (expSec - 1) * 1000)),
      allowLoopbackForTests: allowLoopback,
    });

    const pendingSnap: HostedQrLoginSnapshot = {
      phase: "pending",
      qrSessionId,
      nonce,
      qrUri,
      numberMatch,
      origin: originCheck.origin,
      expiresAtMs,
      nowMs: now,
      error: null,
      fakeMode: null,
    };
    emitQr(pendingSnap);

    tickTimer = setInterval(() => {
      if (gen !== qrGeneration) return;
      const tickNow = Date.now();
      if (tickNow >= expiresAtMs) {
        wipeEphemeralKeys("expired", null);
        return;
      }
      emitQr({ ...qrState, nowMs: tickNow });
    }, 1000);

    const pollOnce = async (): Promise<void> => {
      if (gen !== qrGeneration || pollInFlight || pendingLocalSign === null || pendingLocalNoise === null) return;
      if (Date.now() >= expiresAtMs) {
        wipeEphemeralKeys("expired", null);
        return;
      }
      pollInFlight = true;
      try {
        const transcript = buildWebQrPollTranscript(qrSessionId, nonce);
        const proofBytes = await signFn(pendingLocalSign.privateKey, transcript);
        if (gen !== qrGeneration || pendingLocalSign === null || pendingLocalNoise === null) return;
        const pollRes = await fetchFn(`${authBase}/v1/web/qr/poll`, {
          method: "POST",
          cache: "no-store",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            qrSessionId,
            nonce,
            webSignPub,
            proof: toBase64Url(proofBytes),
          }),
          signal: controller.signal,
        });
        if (gen !== qrGeneration || controller.signal.aborted) return;
        if (pollRes.status === 410) {
          wipeEphemeralKeys("expired", null);
          return;
        }
        if (pollRes.status === 409) {
          wipeEphemeralKeys("burned", null);
          return;
        }
        if (pollRes.status === 428) {
          return;
        }
        if (!pollRes.ok) {
          return;
        }
        const pollBody = asRecord(await pollRes.json());
        if (gen !== qrGeneration || controller.signal.aborted) return;
        const status = asNonEmptyString(pollBody?.status);
        if (status === "pending") return;
        if (status === "denied") {
          wipeEphemeralKeys("denied", null);
          return;
        }
        if (status === "burned") {
          wipeEphemeralKeys("burned", null);
          return;
        }
        if (status === "expired") {
          wipeEphemeralKeys("expired", null);
          return;
        }
        if (status === "approved" && pollBody) {
          const grant = parseTempWebGrant(pollBody.grant);
          if (
            !grant ||
            grant.nonce !== nonce ||
            grant.origin !== originCheck.origin ||
            grant.webSignPub !== webSignPub ||
            grant.webNoisePub !== webNoisePub ||
            Date.now() >= grant.expiresAtMs
          ) {
            wipeEphemeralKeys("error", "Received an invalid or mismatched temporary session grant.");
            return;
          }
          const entitlement = asNonEmptyString(pollBody.entitlement) ?? "temporary-web-grant";
          const entitlementExpiresAt = asFiniteNumber(pollBody.entitlementExpiresAt) ?? grant.expiresAtMs;
          const relayUrl = asNonEmptyString(pollBody.relayUrl) ?? DEFAULT_HOSTED_RELAY_ORIGIN;
          const hosts = parsePollHosts(pollBody, grant.targetNodeId);
          const acctRec = asRecord(pollBody.account);
          // Transfer ownership of the ephemeral keypairs into hostedAuth without zeroing them.
          const handoffSign = pendingLocalSign;
          const handoffNoise = pendingLocalNoise;
          pendingLocalSign = null;
          pendingLocalNoise = null;
          qrGeneration += 1;
          clearTimersAndAbort();
          detachLifecycleListeners();
          enterHostedTemporaryWebSession({
            grant,
            entitlement,
            entitlementExpiresAt,
            relayUrl,
            hosts,
            localSign: handoffSign,
            localNoise: handoffNoise,
            account: {
              accountId: asNonEmptyString(acctRec?.accountId) ?? grant.accountId,
              email: asNonEmptyString(acctRec?.email) ?? "",
              name: asNonEmptyString(acctRec?.name) ?? "Temporary session",
            },
            hostedOrigin: !allowLoopback,
          });
          emitQr({
            ...qrState,
            phase: "approved",
            qrUri: null,
            error: null,
            nowMs: Date.now(),
          });
        }
      } catch {
        // Ignore transient network poll errors until 60s expiry.
      } finally {
        pollInFlight = false;
      }
    };

    pollTimer = setInterval(() => {
      void pollOnce();
    }, POLL_INTERVAL_MS);
    void pollOnce();

    return pendingSnap;
  } catch (err) {
    if (gen !== qrGeneration || controller.signal.aborted) {
      return qrState;
    }
    const detail = err instanceof Error ? err.message : "Could not start QR sign-in.";
    wipeEphemeralKeys("error", detail);
    return qrState;
  }
}

export function buildFakeHostedQrSnapshot(nowMs: number = Date.now()): HostedQrLoginSnapshot {
  const expSec = Math.floor(nowMs / 1000) + TEMP_WEB_QR_DEFAULT_TTL_SEC;
  const qrSessionId = "demoWebQrSession000001";
  const nonce = "demoWebQrNonce00000001";
  const webPubKeyHash = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
  const origin = "https://app.trygoat.ai";
  const qrUri = buildTempWebQrUri({
    qrSessionId,
    nonce,
    webPubKeyHash,
    origin,
    expSec,
    nowMs,
  });
  return {
    phase: "pending",
    qrSessionId,
    nonce,
    qrUri,
    numberMatch: "47",
    origin,
    expiresAtMs: expSec * 1000,
    nowMs,
    error: null,
    fakeMode: "hosted-qr",
  };
}

export function configureHostedQrFakeScene(scene: "hosted-qr" | null): void {
  if (scene === null) {
    if (qrState.fakeMode !== null) {
      wipeEphemeralKeys("idle", null);
    }
    return;
  }
  if (qrState.fakeMode === scene) return;
  wipeEphemeralKeys("idle", null);
  emitQr(buildFakeHostedQrSnapshot());
}

export function getHostedQrLoginSnapshot(): HostedQrLoginSnapshot {
  return qrState;
}

export function subscribeHostedQrLogin(listener: () => void): () => void {
  qrListeners.add(listener);
  return () => {
    qrListeners.delete(listener);
  };
}

const HOSTED_QR_LOGIN_STORE: SnapshotSource<HostedQrLoginSnapshot> = { subscribe: subscribeHostedQrLogin, getSnapshot: getHostedQrLoginSnapshot };

/** The part of the hosted QR login snapshot a component reads (lib/selectedSnapshot.ts). */
export function useHostedQrLoginStore<T>(selector: (snapshot: HostedQrLoginSnapshot) => T): T {
  return useSelectedSnapshot(HOSTED_QR_LOGIN_STORE, selector);
}

export const hostedQrAuthStore = {
  getSnapshot: getHostedQrLoginSnapshot,
  subscribe: subscribeHostedQrLogin,
  isEnabled: isHostedQrLoginEnabled,
  start: startHostedQrLogin,
  cancel: cancelHostedQrLogin,
  wipeEphemeralKeys,
  configureFakeScene: configureHostedQrFakeScene,
  /** Test-only store reset & dependency injection hook. */
  __resetForTests(opts?: {
    readonly enabled?: boolean;
    readonly authOrigin?: string;
    readonly origin?: string;
    readonly allowLoopbackForTests?: boolean;
    readonly fetchImpl?: FetchLike;
    readonly random?: Random;
    readonly signImpl?: Ed25519SignFn;
    readonly snapshot?: HostedQrLoginSnapshot;
  }): void {
    wipeEphemeralKeys("idle", null);
    testEnabledOverride = opts?.enabled;
    testAuthOriginOverride = opts?.authOrigin;
    testOriginOverride = opts?.origin;
    testAllowLoopbackOverride = opts?.allowLoopbackForTests;
    testFetchOverride = opts?.fetchImpl;
    testRandomOverride = opts?.random;
    testSignOverride = opts?.signImpl;
    if (opts?.snapshot) {
      emitQr(opts.snapshot);
    }
  },
  /** Test-only inspector returning active in-memory private keys (for zeroing verification). */
  __getPendingKeyPairsForTests(): {
    readonly localSign: KeyPair | null;
    readonly localNoise: KeyPair | null;
  } {
    return { localSign: pendingLocalSign, localNoise: pendingLocalNoise };
  },
};
