import type * as PenModule from "./penNativeTypes";

import { loadExpo } from "../native/lazyNativeModules";

/**
 * The Rust side of the `httpMedia` Pen service group (L2-B-wire): `GoatPenRs.HttpMedia`
 * (apps/mobile/modules/goat-pen-rs, ios/GoatPenRs+HttpMedia.swift, android/.../GoatPenRsHttpMedia.kt) over
 * crates/goat2-client-ffi/src/pen_http_media_ffi.rs. Requests carry the options the former Go module took, as JSON;
 * results come back as JSON. penHttpTunnel.ts runs every request here (Rust only since L3-A) on a penServicesSwitch.ts ticket.
 */
export interface PenHttpMediaNative {
  version(): number;
  /** Whether this process already has the Rust HTTP service (cleanup never starts one). */
  started(): boolean;
  /** The channel's checked-in relay list, read from Rust (no Go call). */
  compiledRelays(): string[];
  /** The owner's generation: a map read, synchronous. */
  ownerGeneration(owner: string): number;
  fetchToSink(requestJson: string): Promise<string>;
  upload(requestJson: string): Promise<string>;
  /** Streams throttled upload progress events on `onPenHttpUploadProgress` keyed by `requestId`. */
  uploadWithProgress?(requestJson: string, requestId: string): Promise<string>;
  /** Uploads raw binary bytes directly across FFI without base64 JSON; emits progress when `requestId` is non-empty. */
  uploadBytes?(requestJson: string, body: Uint8Array, requestId: string): Promise<string>;
  /** Test hook or native event subscription for upload progress events. */
  onUploadProgress?(listener: (event: PenModule.UploadProgressEvent) => void): { remove(): void };
  registerMediaProxyRoute(requestJson: string): Promise<string>;
  unregisterMediaProxyRoute(routeUrl: string): void;
  cancel(requestId: string): boolean;
  evict(): number;
  /** The new generation; 0 when not committed; -1 when this process has no Rust service. */
  commitOwnerRetirement(owner: string): number;
  sweepOwner(owner: string, belowGen: number): number;
  /**
   * Closes the idle sessions a phone key holds at a node in the running service (request JSON {noiseKey, nodeId});
   * never starts one. Absent before L2-E.
   */
  closeIdleForNode?(requestJson: string): Promise<string>;
}

/** The calls penHttpTunnel.ts makes on the backend of one request, with the former Go module's names and shapes. */
export interface PenHttpBackend {
  readonly kind: "rust";
  fetchToSink(options: PenModule.FetchToSinkOptions): Promise<PenModule.FetchToSinkResult>;
  upload(
    options: PenModule.UploadOptions,
    onProgress?: (event: PenModule.UploadProgressEvent) => void,
  ): Promise<PenModule.UploadResult>;
  uploadBytes?(
    options: PenModule.UploadOptions,
    body: Uint8Array,
    onProgress?: (event: PenModule.UploadProgressEvent) => void,
  ): Promise<PenModule.UploadResult>;
  registerMediaProxyRoute?(options: PenModule.MediaProxyRouteOptions): Promise<string>;
  isMediaProxyAvailable?(): boolean;
  cancelOpen(requestId: string): Promise<void>;
}

/** The rejection code of a Rust fault (a caught panic, a runtime that did not start): the group's fatal outcome. */
export const PEN_HTTP_RUST_INTERNAL_CODE = "ERR_PEN_HTTP_INTERNAL";

/** A launch on Rust whose GoatPenRs.HttpMedia did not load: a Rust fault for the group. */
export class PenHttpRustUnavailableError extends Error {
  constructor() {
    super("GoatPenRs.HttpMedia is unavailable");
    this.name = "PenHttpRustUnavailableError";
  }
}

const METHODS = [
  "version", "started", "compiledRelays", "ownerGeneration", "fetchToSink", "upload", "registerMediaProxyRoute",
  "unregisterMediaProxyRoute", "cancel", "evict", "commitOwnerRetirement", "sweepOwner",
] as const;

function isHttpMediaNative(value: unknown): value is PenHttpMediaNative {
  if (typeof value !== "object" && typeof value !== "function") return false;
  if (value === null) return false;
  const record = value as Record<string, unknown>;
  return METHODS.every((name) => typeof record[name] === "function");
}

type NativeEventModule = {
  addListener?(
    eventName: string,
    listener: (event: PenModule.UploadProgressEvent) => void,
  ): { remove(): void };
};

let resolved: PenHttpMediaNative | null | undefined;
let resolvedEventModule: NativeEventModule | null = null;
let override: { readonly native: PenHttpMediaNative | null } | null = null;

/**
 * GoatPenRs.HttpMedia of this binary, or null when it is unlinked or older than this JS (cached). A load that fails is
 * not an answer: it rejects and is tried again next time, so sign-out cleanup never mistakes it for "no Rust service".
 */
export async function resolvePenHttpMediaNative(): Promise<PenHttpMediaNative | null> {
  if (override) return override.native;
  if (resolved !== undefined) return resolved;
  const { requireOptionalNativeModule } = await loadExpo();
  const mod = requireOptionalNativeModule<Record<string, unknown>>("GoatPenRs");
  const group = mod?.HttpMedia;
  resolvedEventModule = mod as NativeEventModule | null;
  resolved = isHttpMediaNative(group) ? group : null;
  return resolved;
}

export function setPenHttpMediaNativeForTests(native: PenHttpMediaNative | null | undefined): void {
  override = native === undefined ? null : { native };
  resolved = undefined;
  resolvedEventModule = null;
}

/** What sign-out cleanup and eviction call on Rust. */
export type PenHttpMediaCleanupNative = Pick<
  PenHttpMediaNative,
  "started" | "evict" | "commitOwnerRetirement" | "sweepOwner"
>;

const CLEANUP_METHODS = ["started", "evict", "commitOwnerRetirement", "sweepOwner"] as const;

/** This binary's Rust HTTP cleanup surface could not be determined: cleanup must not assume there is none. */
export class PenHttpMediaPresenceUnknownError extends Error {
  constructor() {
    super("Whether this binary runs Rust HTTP could not be determined");
    this.name = "PenHttpMediaPresenceUnknownError";
  }
}

/**
 * GoatPenRs.HttpMedia for cleanup, or null only when this binary certainly has no Rust HTTP service: the Expo module
 * table's registered names (enumerated on their own) do not include GoatPenRs, the module has no HttpMedia group (a
 * build from before the service groups), or HttpMedia.version() is exactly 0. Expo's optional lookup returns null for a
 * registry error, and the iOS module getter returns undefined for a registered module that failed to build, so a null
 * lookup of a registered name, a missing table, a missing or invalid version, and a version 1 group without the cleanup
 * calls all throw: a sign-out then fails instead of skipping a service a JS reload left running.
 */
export async function resolvePenHttpMediaCleanup(): Promise<PenHttpMediaCleanupNative | null> {
  if (override) return override.native;
  const { requireOptionalNativeModule } = await loadExpo();
  const mod = requireOptionalNativeModule<Record<string, unknown>>("GoatPenRs");
  if (mod === null || mod === undefined) {
    const modules = (globalThis as { expo?: { modules?: Record<string, unknown> | null } }).expo?.modules;
    if (modules === undefined || modules === null) throw new PenHttpMediaPresenceUnknownError();
    // The names, not the getter: a registered module whose build failed reads as undefined.
    if (Object.keys(modules).includes("GoatPenRs")) throw new PenHttpMediaPresenceUnknownError();
    return null;
  }
  const group = mod.HttpMedia as Record<string, unknown> | null | undefined;
  if (group === null || group === undefined) return null;
  if (typeof group.version !== "function") throw new PenHttpMediaPresenceUnknownError();
  const version = (group.version as () => unknown)();
  if (version === 0) return null;
  if (typeof version !== "number" || !Number.isSafeInteger(version) || version < 1) {
    throw new PenHttpMediaPresenceUnknownError();
  }
  if (!CLEANUP_METHODS.every((name) => typeof group[name] === "function")) throw new PenHttpMediaPresenceUnknownError();
  return group as unknown as PenHttpMediaCleanupNative;
}

function parseJson<T>(text: string): T {
  return JSON.parse(text) as T;
}

const uploadProgressListeners = new Map<string, (event: PenModule.UploadProgressEvent) => void>();
let nativeProgressSubscription: { remove(): void } | null = null;

function dispatchUploadProgress(event: PenModule.UploadProgressEvent): void {
  if (!event || typeof event.requestId !== "string") return;
  const listener = uploadProgressListeners.get(event.requestId);
  if (listener === undefined) return;
  try {
    listener(event);
  } catch (error) {
    console.warn("[pen-http] upload progress listener threw", error);
  }
}

function subscribeUploadProgress(
  native: PenHttpMediaNative,
  requestId: string,
  onProgress: (event: PenModule.UploadProgressEvent) => void,
): () => void {
  uploadProgressListeners.set(requestId, onProgress);
  if (nativeProgressSubscription === null) {
    try {
      if (typeof native.onUploadProgress === "function") {
        nativeProgressSubscription = native.onUploadProgress(dispatchUploadProgress);
      } else if (typeof resolvedEventModule?.addListener === "function") {
        nativeProgressSubscription = resolvedEventModule.addListener(
          "onPenHttpUploadProgress",
          dispatchUploadProgress,
        );
      }
    } catch (error) {
      // A failed registration must not leave this request's listener behind.
      uploadProgressListeners.delete(requestId);
      throw error;
    }
  }
  return () => {
    uploadProgressListeners.delete(requestId);
    if (uploadProgressListeners.size === 0 && nativeProgressSubscription !== null) {
      nativeProgressSubscription.remove();
      nativeProgressSubscription = null;
    }
  };
}

/** Rust results in the shape the callers already read. */
export function rustPenHttpBackend(native: PenHttpMediaNative): PenHttpBackend {
  return {
    kind: "rust",
    fetchToSink: async (options) => parseJson<PenModule.FetchToSinkResult>(await native.fetchToSink(JSON.stringify(options))),
    upload: async (options, onProgress) => {
      if (onProgress && typeof native.uploadWithProgress === "function") {
        const unsubscribe = subscribeUploadProgress(native, options.requestId, onProgress);
        try {
          return parseJson<PenModule.UploadResult>(
            await native.uploadWithProgress(JSON.stringify(options), options.requestId),
          );
        } finally {
          unsubscribe();
        }
      }
      return parseJson<PenModule.UploadResult>(await native.upload(JSON.stringify(options)));
    },
    ...(typeof native.uploadBytes === "function"
      ? {
          uploadBytes: async (
            options: PenModule.UploadOptions,
            body: Uint8Array,
            onProgress?: (event: PenModule.UploadProgressEvent) => void,
          ) => {
            const unsubscribe = onProgress
              ? subscribeUploadProgress(native, options.requestId, onProgress)
              : null;
            try {
              return parseJson<PenModule.UploadResult>(
                await native.uploadBytes!(
                  JSON.stringify(options),
                  body,
                  onProgress ? options.requestId : "",
                ),
              );
            } finally {
              unsubscribe?.();
            }
          },
        }
      : {}),
    registerMediaProxyRoute: async (options) =>
      parseJson<{ readonly url: string }>(await native.registerMediaProxyRoute(JSON.stringify(options))).url,
    isMediaProxyAvailable: () => true,
    cancelOpen: async (requestId) => {
      native.cancel(requestId);
    },
  };
}

/** A Rust fault: settled as "fatal", which retires the group's activation. */
export function isRustPenHttpFault(error: unknown): boolean {
  if (error instanceof PenHttpRustUnavailableError) return true;
  return typeof error === "object" && error !== null && (error as { code?: unknown }).code === PEN_HTTP_RUST_INTERNAL_CODE;
}
