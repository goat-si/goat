import type * as PenModule from "@goat/mobile-pen-native";

import { loadExpo } from "../native/lazyNativeModules";

/**
 * The Rust side of the `httpMedia` Pen service group (L2-B-wire): `GoatPenRs.HttpMedia`
 * (apps/mobile/modules/goat-pen-rs, ios/GoatPenRs+HttpMedia.swift, android/.../GoatPenRsHttpMedia.kt) over
 * crates/goat2-client-ffi/src/pen_http_media_ffi.rs. Requests carry the same options the Go module takes, as JSON; results
 * come back as JSON. penHttpTunnel.ts picks Go or this per request through penServicesSwitch.ts.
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

/** The calls penHttpTunnel.ts makes on the backend of one request, with the Go module's names and shapes. */
export interface PenHttpBackend {
  readonly kind: "go" | "rust";
  fetchToSink(options: PenModule.FetchToSinkOptions): Promise<PenModule.FetchToSinkResult>;
  upload(options: PenModule.UploadOptions): Promise<PenModule.UploadResult>;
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

let resolved: PenHttpMediaNative | null | undefined;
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
  resolved = isHttpMediaNative(group) ? group : null;
  return resolved;
}

export function setPenHttpMediaNativeForTests(native: PenHttpMediaNative | null | undefined): void {
  override = native === undefined ? null : { native };
  resolved = undefined;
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

/** A Rust result in the shape of the Go module's, so callers need no second path. */
let rustHttpUsed = false;

/**
 * Whether this JS runtime sent a request to the Rust HTTP service: only then can its pool hold idle sessions a socket's
 * dial should free first (a Go-only launch makes no native lookup for it).
 */
export function rustPenHttpUsed(): boolean {
  return rustHttpUsed;
}

export function resetRustPenHttpUsedForTests(): void {
  rustHttpUsed = false;
}

export function rustPenHttpBackend(native: PenHttpMediaNative): PenHttpBackend {
  rustHttpUsed = true;
  return {
    kind: "rust",
    fetchToSink: async (options) => parseJson<PenModule.FetchToSinkResult>(await native.fetchToSink(JSON.stringify(options))),
    upload: async (options) => parseJson<PenModule.UploadResult>(await native.upload(JSON.stringify(options))),
    registerMediaProxyRoute: async (options) =>
      parseJson<{ readonly url: string }>(await native.registerMediaProxyRoute(JSON.stringify(options))).url,
    isMediaProxyAvailable: () => true,
    cancelOpen: async (requestId) => {
      native.cancel(requestId);
    },
  };
}

/** The Go module as a backend (it already has these calls). */
export function goPenHttpBackend(Pen: typeof PenModule): PenHttpBackend {
  return {
    kind: "go",
    fetchToSink: (options) => Pen.fetchToSink(options),
    upload: (options) => Pen.upload(options),
    ...(typeof Pen.registerMediaProxyRoute === "function"
      ? { registerMediaProxyRoute: (options: PenModule.MediaProxyRouteOptions) => Pen.registerMediaProxyRoute(options) }
      : {}),
    ...(typeof Pen.isMediaProxyAvailable === "function" ? { isMediaProxyAvailable: () => Pen.isMediaProxyAvailable() } : {}),
    cancelOpen: (requestId) => Pen.cancelOpen(requestId),
  };
}

/** A Rust fault: the service group must leave Rust (settled as "fatal"). */
export function isRustPenHttpFault(error: unknown): boolean {
  if (error instanceof PenHttpRustUnavailableError) return true;
  return typeof error === "object" && error !== null && (error as { code?: unknown }).code === PEN_HTTP_RUST_INTERNAL_CODE;
}
