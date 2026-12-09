import { requireNativeModule } from "expo";
import type { AccountRoomPresenceEvent, SubscribeAccountRoomOptions } from "./index";

export type PenNativeChannel = "dev" | "release";

export interface SubscribeChannelAccountRoomOptions extends SubscribeAccountRoomOptions {
  readonly epoch: number;
}

export interface RequestPhoneAccountAdmissionOptions {
  readonly noiseKey: string;
  readonly nodeId: string;
  readonly noisePub: string;
  readonly relays: readonly string[];
  readonly direct?: readonly string[];
  readonly assertionJson: string;
  readonly phoneName: string;
  readonly platform: "ios" | "android";
  readonly appVersion?: string;
  readonly timeoutMs?: number;
}

export interface PhoneAdmissionQueuedEvent {
  readonly admissionId: string;
  readonly queuedJson: string;
}

export interface PhoneAdmissionAdmittedEvent {
  readonly admissionId: string;
  readonly admittedJson: string;
}

export interface PhoneAdmissionDeniedEvent {
  readonly admissionId: string;
  readonly reason: string;
}

export interface PhoneAdmissionErrorEvent {
  readonly admissionId: string;
  readonly code: string;
}

export interface VerifiedMobileTokenMember {
  readonly nodeId: string;
  readonly noisePub: string;
  readonly name: string;
}

export interface VerifiedMobileTokenSummary {
  readonly accountId: string;
  readonly sub: string;
  readonly email?: string;
  readonly displayName?: string;
  readonly provider: string;
  readonly meshId?: string;
  readonly members: readonly VerifiedMobileTokenMember[];
  /** True when members come from unsigned /v1/device/token mesh metadata (bootstrap hints only). */
  readonly rosterUnverified?: boolean;
  readonly expiresAtSec: number;
}

type Subscription = { remove(): void };

interface NativePenAccountAuth {
  penChannel?(): Promise<string>;
  normalizePenDeviceName?(raw: string): Promise<string>;
  signDeviceStartProof?(noiseKey: string, name: string): Promise<string>;
  signDevicePollProof?(noiseKey: string, deviceCode: string): Promise<string>;
  verifyLoginToken?(
    noiseKey: string,
    loginUrl: string,
    provider: string,
    keysJson: string,
    tokenJson: string,
    nowUnixSec: number,
  ): Promise<string>;
  subscribeChannelAccountRoom?(options: {
    noiseKey: string;
    accountId: string;
    roomKey: string;
    epoch: number;
    relayUrl: string;
    entitlement?: string;
  }): Promise<string>;
  requestPhoneAccountAdmission?(options: {
    noiseKey: string;
    nodeId: string;
    noisePub: string;
    relays: string[];
    direct?: string[];
    assertionJson: string;
    phoneName: string;
    platform: string;
    appVersion?: string;
    timeoutMs?: number;
  }): Promise<string>;
  cancelPhoneAccountAdmission?(admissionId: string): Promise<void>;
  addListener(
    event: "onPhoneAdmissionQueued",
    listener: (value: PhoneAdmissionQueuedEvent) => void,
  ): Subscription;
  addListener(
    event: "onPhoneAdmissionAdmitted",
    listener: (value: PhoneAdmissionAdmittedEvent) => void,
  ): Subscription;
  addListener(
    event: "onPhoneAdmissionDenied",
    listener: (value: PhoneAdmissionDeniedEvent) => void,
  ): Subscription;
  addListener(
    event: "onPhoneAdmissionError",
    listener: (value: PhoneAdmissionErrorEvent) => void,
  ): Subscription;
}

function nativeAccountAuth(): NativePenAccountAuth {
  return requireNativeModule<NativePenAccountAuth>("GoatPen");
}

const VALID_B64URL = /^[A-Za-z0-9_-]+$/;
const VALID_ACCOUNT_ID = /^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/;

function assertKey32(value: string, label: string): void {
  if (typeof value !== "string" || !VALID_B64URL.test(value) || value.length !== 43) {
    throw new TypeError(`invalid 32-byte base64url ${label}`);
  }
}

export async function penChannel(): Promise<PenNativeChannel | null> {
  const mod = nativeAccountAuth();
  if (typeof mod.penChannel !== "function") return null;
  const raw = await mod.penChannel();
  return raw === "dev" ? "dev" : raw === "release" ? "release" : null;
}

export async function normalizePenDeviceName(raw: string): Promise<string> {
  const mod = nativeAccountAuth();
  if (typeof mod.normalizePenDeviceName === "function") {
    return mod.normalizePenDeviceName(raw);
  }
  const normalized = raw
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^[^a-z0-9]+|[-_.]+$/g, "")
    .slice(0, 32);
  return normalized.length > 0 ? normalized : "phone";
}

export function signDeviceStartProof(noiseKey: string, name: string): Promise<string> {
  assertKey32(noiseKey, "noiseKey");
  const mod = nativeAccountAuth();
  if (typeof mod.signDeviceStartProof !== "function") {
    return Promise.reject(new Error("Native Pen device start proof is unavailable in this build."));
  }
  return mod.signDeviceStartProof(noiseKey, name);
}

export function signDevicePollProof(noiseKey: string, deviceCode: string): Promise<string> {
  assertKey32(noiseKey, "noiseKey");
  if (!deviceCode.trim()) throw new TypeError("deviceCode is required");
  const mod = nativeAccountAuth();
  if (typeof mod.signDevicePollProof !== "function") {
    return Promise.reject(new Error("Native Pen device poll proof is unavailable in this build."));
  }
  return mod.signDevicePollProof(noiseKey, deviceCode);
}

export async function verifyLoginToken(options: {
  readonly noiseKey: string;
  readonly loginUrl: string;
  readonly provider: string;
  readonly keysJson: string;
  readonly tokenJson: string;
  readonly nowUnixSec?: number;
}): Promise<VerifiedMobileTokenSummary> {
  assertKey32(options.noiseKey, "noiseKey");
  const mod = nativeAccountAuth();
  if (typeof mod.verifyLoginToken !== "function") {
    throw new Error("Native Pen token verification is unavailable in this build.");
  }
  const raw = await mod.verifyLoginToken(
    options.noiseKey,
    options.loginUrl,
    options.provider,
    options.keysJson,
    options.tokenJson,
    options.nowUnixSec ?? Math.floor(Date.now() / 1000),
  );
  return JSON.parse(raw) as VerifiedMobileTokenSummary;
}

export function subscribeChannelAccountRoom(
  options: SubscribeChannelAccountRoomOptions,
): Promise<string> {
  assertKey32(options.noiseKey, "noiseKey");
  assertKey32(options.roomKey, "roomKey");
  if (!VALID_ACCOUNT_ID.test(options.accountId) || options.accountId.includes("..")) {
    throw new TypeError("invalid accountId");
  }
  if (!Number.isInteger(options.epoch) || options.epoch < 1) {
    throw new RangeError("epoch must be a positive integer");
  }
  const mod = nativeAccountAuth();
  if (typeof mod.subscribeChannelAccountRoom !== "function") {
    return Promise.reject(new Error("Channel-isolated account room is unavailable in this build."));
  }
  return mod.subscribeChannelAccountRoom({
    noiseKey: options.noiseKey,
    accountId: options.accountId,
    roomKey: options.roomKey,
    epoch: options.epoch,
    relayUrl: options.relayUrl,
    ...(options.entitlement ? { entitlement: options.entitlement } : {}),
  });
}

type BufferedAdmissionEvent =
  | { readonly kind: "queued"; readonly event: PhoneAdmissionQueuedEvent }
  | { readonly kind: "admitted"; readonly event: PhoneAdmissionAdmittedEvent }
  | { readonly kind: "denied"; readonly event: PhoneAdmissionDeniedEvent }
  | { readonly kind: "error"; readonly event: PhoneAdmissionErrorEvent };

type AdmissionHandlerSet = {
  readonly onQueued?: (event: PhoneAdmissionQueuedEvent) => void;
  readonly onAdmitted?: (event: PhoneAdmissionAdmittedEvent) => void;
  readonly onDenied?: (event: PhoneAdmissionDeniedEvent) => void;
  readonly onError?: (event: PhoneAdmissionErrorEvent) => void;
};

const MAX_BUFFERED_ADMISSION_EVENTS = 32;
const admissionHandlers = new Set<AdmissionHandlerSet>();
const bufferedAdmissionEvents: BufferedAdmissionEvent[] = [];
let admissionBridgeAttached = false;

function dispatchOrBufferAdmissionEvent(item: BufferedAdmissionEvent): void {
  if (admissionHandlers.size === 0) {
    if (bufferedAdmissionEvents.length >= MAX_BUFFERED_ADMISSION_EVENTS) {
      bufferedAdmissionEvents.shift();
    }
    bufferedAdmissionEvents.push(item);
    return;
  }
  for (const h of admissionHandlers) {
    if (item.kind === "queued") h.onQueued?.(item.event);
    else if (item.kind === "admitted") h.onAdmitted?.(item.event);
    else if (item.kind === "denied") h.onDenied?.(item.event);
    else h.onError?.(item.event);
  }
}

function ensureAdmissionBridgeAttached(mod: NativePenAccountAuth): void {
  if (admissionBridgeAttached) return;
  admissionBridgeAttached = true;
  mod.addListener("onPhoneAdmissionQueued", (event) =>
    dispatchOrBufferAdmissionEvent({ kind: "queued", event }),
  );
  mod.addListener("onPhoneAdmissionAdmitted", (event) =>
    dispatchOrBufferAdmissionEvent({ kind: "admitted", event }),
  );
  mod.addListener("onPhoneAdmissionDenied", (event) =>
    dispatchOrBufferAdmissionEvent({ kind: "denied", event }),
  );
  mod.addListener("onPhoneAdmissionError", (event) =>
    dispatchOrBufferAdmissionEvent({ kind: "error", event }),
  );
}

export function requestPhoneAccountAdmission(
  options: RequestPhoneAccountAdmissionOptions,
): Promise<string> {
  assertKey32(options.noiseKey, "noiseKey");
  assertKey32(options.noisePub, "noisePub");
  if (!options.nodeId.trim()) throw new TypeError("nodeId is required");
  if (!options.assertionJson.trim()) throw new TypeError("assertionJson is required");
  if (options.relays.length === 0 && (options.direct?.length ?? 0) === 0) {
    throw new TypeError("at least one relay or direct address is required");
  }
  const mod = nativeAccountAuth();
  if (typeof mod.requestPhoneAccountAdmission !== "function") {
    return Promise.reject(new Error("Phone account admission is unavailable in this build."));
  }
  ensureAdmissionBridgeAttached(mod);
  return mod.requestPhoneAccountAdmission({
    noiseKey: options.noiseKey,
    nodeId: options.nodeId,
    noisePub: options.noisePub,
    relays: [...options.relays],
    ...(options.direct && options.direct.length > 0 ? { direct: [...options.direct] } : {}),
    assertionJson: options.assertionJson,
    phoneName: options.phoneName,
    platform: options.platform,
    ...(options.appVersion ? { appVersion: options.appVersion } : {}),
    ...(options.timeoutMs !== undefined ? { timeoutMs: options.timeoutMs } : {}),
  });
}

export function cancelPhoneAccountAdmission(admissionId: string): Promise<void> {
  if (!admissionId) return Promise.resolve();
  const mod = nativeAccountAuth();
  if (typeof mod.cancelPhoneAccountAdmission !== "function") return Promise.resolve();
  return mod.cancelPhoneAccountAdmission(admissionId);
}

export function addPhoneAdmissionListener(handlers: AdmissionHandlerSet): Subscription {
  const mod = nativeAccountAuth();
  ensureAdmissionBridgeAttached(mod);
  admissionHandlers.add(handlers);
  if (bufferedAdmissionEvents.length > 0) {
    const queued = bufferedAdmissionEvents.splice(0, bufferedAdmissionEvents.length);
    for (const item of queued) {
      if (item.kind === "queued") handlers.onQueued?.(item.event);
      else if (item.kind === "admitted") handlers.onAdmitted?.(item.event);
      else if (item.kind === "denied") handlers.onDenied?.(item.event);
      else handlers.onError?.(item.event);
    }
  }
  return {
    remove() {
      admissionHandlers.delete(handlers);
    },
  };
}

export type { AccountRoomPresenceEvent };
