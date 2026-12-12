// Hosted Browser Workspace build stamp & live `/version.json` update detector.
// Memory-only reactive external store (zero React useEffect hooks): surfaces the running commit/channel
// on `nightly.app.trygoat.ai` / `app.trygoat.ai` and checks `/version.json` with `cache: "no-store"` so
// a stale Cloudflare Pages deploy or long-lived browser tab never goes unnoticed.
import { type SnapshotSource, useSelectedSnapshot } from "../lib/selectedSnapshot.ts";
import { isHostedBrowserOrigin } from "./hostedRuntime.ts";

export type HostedChannel = "nightly" | "production";

export interface HostedVersionInfo {
  readonly commit: string;
  readonly shortCommit: string;
  readonly channel: HostedChannel;
  readonly builtAt: string | null;
  readonly releaseTag?: string;
}

export interface HostedBuildStamp {
  readonly commit: string;
  readonly branch: string;
  readonly builtAt: string;
}

export interface HostedVersionSnapshot {
  readonly running: HostedVersionInfo | null;
  readonly latest: HostedVersionInfo | null;
  readonly updateAvailable: boolean;
  readonly checking: boolean;
  readonly lastCheckedAt: number | null;
  readonly error: string | null;
}

type FetchLike = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;

const HEX_COMMIT_RE = /^[0-9a-f]{7,40}$/i;
const RELEASE_TAG_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;
const POLL_INTERVAL_MS = 5 * 60_000;
const VISIBILITY_MIN_INTERVAL_MS = 60_000;

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function detectHostedChannel(
  envChannel: string | undefined = import.meta.env.VITE_GOAT2_CHANNEL,
  loc: Partial<Pick<Location, "hostname">> | undefined = typeof window !== "undefined" ? window.location : undefined,
): HostedChannel {
  const normalized = envChannel?.trim().toLowerCase();
  if (normalized === "production" || normalized === "nightly") return normalized;
  const host = loc?.hostname?.toLowerCase() ?? "";
  return host === "app.trygoat.ai" ? "production" : "nightly";
}

/** Reads the running hosted build metadata compiled into this bundle (null outside hosted builds/origins). */
export function readRunningHostedVersion(
  opts?: {
    readonly env?: Partial<Record<"VITE_GOAT2_COMMIT" | "VITE_GOAT2_CHANNEL" | "VITE_GOAT2_BUILT_AT" | "VITE_GOAT2_RELEASE_TAG" | "VITE_GOAT2_HOSTED", string>>;
    readonly loc?: Partial<Pick<Location, "hostname">>;
  },
): HostedVersionInfo | null {
  const env = opts?.env;
  const hosted = env ? env.VITE_GOAT2_HOSTED === "1" || isHostedBrowserOrigin(opts?.loc) : isHostedBrowserOrigin(opts?.loc);
  if (!hosted) return null;
  const rawCommit = (env ? env.VITE_GOAT2_COMMIT : import.meta.env.VITE_GOAT2_COMMIT)?.trim() ?? "";
  const commit = HEX_COMMIT_RE.test(rawCommit) ? rawCommit.toLowerCase() : "";
  if (!commit) return null;
  const channel = detectHostedChannel(env ? env.VITE_GOAT2_CHANNEL : import.meta.env.VITE_GOAT2_CHANNEL, opts?.loc);
  const rawBuiltAt = (env ? env.VITE_GOAT2_BUILT_AT : import.meta.env.VITE_GOAT2_BUILT_AT)?.trim() ?? "";
  const builtAt = rawBuiltAt && !Number.isNaN(Date.parse(rawBuiltAt)) ? rawBuiltAt : null;
  const rawTag = (env ? env.VITE_GOAT2_RELEASE_TAG : import.meta.env.VITE_GOAT2_RELEASE_TAG)?.trim() ?? "";
  const releaseTag = rawTag && RELEASE_TAG_RE.test(rawTag) ? rawTag : undefined;
  return {
    commit,
    shortCommit: commit.slice(0, 7),
    channel,
    builtAt,
    ...(releaseTag ? { releaseTag } : {}),
  };
}

/** Formats the running hosted build as a `Goat2BuildStamp` for HostProvider, TopBar, About, and Problem Reports. */
export function readHostedBuildStamp(
  opts?: Parameters<typeof readRunningHostedVersion>[0],
): HostedBuildStamp | null {
  const info = readRunningHostedVersion(opts);
  if (!info) return null;
  return {
    // Match DesktopAppIdentity COMMIT_HASH_DISPLAY_LENGTH (12 chars) in branding.ts.
    commit: info.commit.slice(0, 12),
    branch: info.channel,
    builtAt: info.builtAt ?? "",
  };
}

/** Parses and validates a `/version.json` response body; returns null on malformed or non-commit payloads. */
export function parseHostedVersionPayload(raw: unknown): HostedVersionInfo | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const rawCommit = typeof rec.commit === "string" ? rec.commit.trim() : "";
  if (!HEX_COMMIT_RE.test(rawCommit)) return null;
  const commit = rawCommit.toLowerCase();
  const rawChannel = typeof rec.channel === "string" ? rec.channel.trim().toLowerCase() : "";
  if (rawChannel !== "nightly" && rawChannel !== "production") return null;
  const rawBuiltAt = typeof rec.builtAt === "string" ? rec.builtAt.trim() : "";
  const builtAt = rawBuiltAt && !Number.isNaN(Date.parse(rawBuiltAt)) ? rawBuiltAt : null;
  const rawTag = typeof rec.releaseTag === "string" ? rec.releaseTag.trim() : "";
  const releaseTag = rawTag && RELEASE_TAG_RE.test(rawTag) ? rawTag : undefined;
  return {
    commit,
    shortCommit: commit.slice(0, 7),
    channel: rawChannel,
    builtAt,
    ...(releaseTag ? { releaseTag } : {}),
  };
}

export type HostedVersionFetchResult =
  | { readonly kind: "ok"; readonly info: HostedVersionInfo }
  | { readonly kind: "ignored" }
  | { readonly kind: "error" };

/** Fetches `/version.json` with `cache: "no-store"` and validates JSON content-type so SPA/Access HTML is ignored. */
export async function fetchLiveHostedVersion(
  fetchImpl: FetchLike = globalThis.fetch,
): Promise<HostedVersionFetchResult> {
  if (typeof fetchImpl !== "function") return { kind: "ignored" };
  let res: Response;
  try {
    res = await fetchImpl("/version.json", {
      method: "GET",
      cache: "no-store",
      credentials: "same-origin",
      headers: { Accept: "application/json" },
    });
  } catch {
    return { kind: "error" };
  }
  if (!res.ok) return { kind: "error" };
  const contentType = res.headers.get("content-type") ?? "";
  if (!/\bapplication\/json\b/i.test(contentType)) return { kind: "ignored" };
  const parsed = parseHostedVersionPayload(await res.json().catch(() => null));
  return parsed ? { kind: "ok", info: parsed } : { kind: "ignored" };
}

// ---------- External Store (zero React useEffect hooks) ----------

let state: HostedVersionSnapshot = {
  running: null,
  latest: null,
  updateAvailable: false,
  checking: false,
  lastCheckedAt: null,
  error: null,
};
const listeners = new Set<() => void>();
let pollTimer: ReturnType<typeof setInterval> | null = null;
let visibilityCleanup: (() => void) | null = null;
let inFlightCheck: Promise<HostedVersionSnapshot> | null = null;
let versionEpoch = 0;
let fetchOverride: FetchLike | undefined;
let reloadOverride: (() => void) | undefined;
let runningOverride: HostedVersionInfo | null | undefined;

function currentRunning(): HostedVersionInfo | null {
  return runningOverride !== undefined ? runningOverride : readRunningHostedVersion();
}

function emit(next: HostedVersionSnapshot): void {
  state = next;
  for (const listener of listeners) listener();
}

function startPollingIfActive(): void {
  const running = currentRunning();
  if (!running) return;
  if (state.running?.commit !== running.commit || state.running?.channel !== running.channel) {
    emit({ ...state, running });
  }
  if (state.lastCheckedAt === null && !state.checking) {
    void checkHostedWebUpdate();
  }
  if (pollTimer === null && typeof setInterval === "function") {
    pollTimer = setInterval(() => {
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      void checkHostedWebUpdate();
    }, POLL_INTERVAL_MS);
  }
  if (visibilityCleanup === null && typeof document !== "undefined") {
    const onVisibility = () => {
      if (document.visibilityState !== "visible") return;
      if (state.lastCheckedAt !== null && Date.now() - state.lastCheckedAt < VISIBILITY_MIN_INTERVAL_MS) return;
      void checkHostedWebUpdate();
    };
    document.addEventListener("visibilitychange", onVisibility);
    visibilityCleanup = () => document.removeEventListener("visibilitychange", onVisibility);
  }
}

function stopPollingIfIdle(): void {
  if (listeners.size > 0) return;
  if (pollTimer !== null) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
  if (visibilityCleanup !== null) {
    visibilityCleanup();
    visibilityCleanup = null;
  }
}

export function checkHostedWebUpdate(): Promise<HostedVersionSnapshot> {
  const running = currentRunning();
  if (!running) {
    emit({ running: null, latest: null, updateAvailable: false, checking: false, lastCheckedAt: Date.now(), error: null });
    return Promise.resolve(state);
  }
  if (inFlightCheck !== null) return inFlightCheck;
  const epoch = versionEpoch;
  emit({ ...state, running, checking: true, error: null });
  const fetcher = fetchOverride ?? globalThis.fetch;
  inFlightCheck = fetchLiveHostedVersion(fetcher)
    .then((result) => {
      if (epoch !== versionEpoch) return state;
      const now = Date.now();
      if (result.kind === "ok") {
        emit({
          running,
          latest: result.info,
          updateAvailable: result.info.commit !== running.commit,
          checking: false,
          lastCheckedAt: now,
          error: null,
        });
        return state;
      }
      if (result.kind === "error") {
        emit({
          ...state,
          running,
          checking: false,
          lastCheckedAt: now,
          error: "check_failed",
        });
        return state;
      }
      // Ignored non-JSON response (e.g. Cloudflare Access interstitial or SPA fallback):
      // keep any previously detected update state intact rather than flipping updateAvailable back to false.
      emit({
        ...state,
        running,
        checking: false,
        lastCheckedAt: now,
        error: null,
      });
      return state;
    })
    .finally(() => {
      if (epoch === versionEpoch) {
        inFlightCheck = null;
      }
    });
  return inFlightCheck;
}

export function reloadHostedWeb(): void {
  if (reloadOverride) {
    reloadOverride();
    return;
  }
  if (typeof window !== "undefined") {
    window.location.reload();
  }
}

function subscribeHostedVersion(listener: () => void): () => void {
  listeners.add(listener);
  startPollingIfActive();
  return () => {
    listeners.delete(listener);
    stopPollingIfIdle();
  };
}

export function getHostedVersionSnapshot(): HostedVersionSnapshot {
  return state;
}

const HOSTED_VERSION_STORE: SnapshotSource<HostedVersionSnapshot> = { subscribe: subscribeHostedVersion, getSnapshot: getHostedVersionSnapshot };

/** The part of the hosted version snapshot a component reads (lib/selectedSnapshot.ts). */
export function useHostedVersionStore<T>(selector: (snapshot: HostedVersionSnapshot) => T): T {
  return useSelectedSnapshot(HOSTED_VERSION_STORE, selector);
}

/** Resets the hosted version store to a clean baseline (also used on module initialization and tests). */
export function resetHostedVersionStore(opts?: {
  readonly running?: HostedVersionInfo | null;
  readonly snapshot?: Partial<HostedVersionSnapshot>;
  readonly fetchImpl?: FetchLike;
  readonly reload?: () => void;
}): void {
  if (pollTimer !== null) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
  if (visibilityCleanup !== null) {
    visibilityCleanup();
    visibilityCleanup = null;
  }
  versionEpoch += 1;
  inFlightCheck = null;
  fetchOverride = opts?.fetchImpl;
  reloadOverride = opts?.reload;
  runningOverride = opts && "running" in opts ? opts.running : undefined;
  const base: HostedVersionSnapshot = {
    running: currentRunning(),
    latest: null,
    updateAvailable: false,
    checking: false,
    lastCheckedAt: null,
    error: null,
  };
  emit({ ...base, ...opts?.snapshot });
}

resetHostedVersionStore();
