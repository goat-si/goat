import { QUIET_RESUME_MS, type Wakeups } from "@goat2/client-runtime/connection";
import { MAX_ACTIVE_MOBILE_SOCKETS } from "./mobile-socket-governor";

export { QUIET_RESUME_MS };
export const MOBILE_LONG_BACKGROUND_AFTER_MS = 10_000;
export const FOREGROUND_WAKE_WATCH_INTERVAL_MS = 5_000;
export const FOREGROUND_CLOCK_JUMP_THRESHOLD_MS = 10_000;
/**
 * Deferrable housekeeping on a return to the foreground (retrying held-back cache writes) waits this long, so the
 * first frames after a resume go to the visible screen, its cached reads and the reconnect dials.
 */
export const RESUME_DEFERRED_WORK_MS = 1_500;

export interface ResumeDeferredRunner {
  /** Feed every AppState change: "active" schedules one run, anything else cancels a pending one. */
  readonly onAppStateChange: (state: string) => void;
  readonly dispose: () => void;
}

/**
 * Runs `run` once, RESUME_DEFERRED_WORK_MS after the app settles in "active". Rapid `active -> inactive -> active`
 * bounces (Control Center, Face ID, the app switcher) fold into one run; leaving the foreground before it fires
 * cancels it (the background flush hook covers that path).
 */
export function createResumeDeferredRunner(
  run: () => void,
  options: {
    readonly delayMs?: number;
    readonly setTimer?: (callback: () => void, delayMs: number) => unknown;
    readonly clearTimer?: (handle: unknown) => void;
  } = {},
): ResumeDeferredRunner {
  const delayMs = options.delayMs ?? RESUME_DEFERRED_WORK_MS;
  const setTimer = options.setTimer ?? ((callback, ms) => setTimeout(callback, ms));
  const clearTimer =
    options.clearTimer ?? ((handle) => clearTimeout(handle as ReturnType<typeof setTimeout> | undefined));
  let pending: unknown = null;
  const cancel = () => {
    if (pending === null) return;
    clearTimer(pending);
    pending = null;
  };
  return {
    onAppStateChange: (state) => {
      cancel();
      if (state !== "active") return;
      pending = setTimer(() => {
        pending = null;
        run();
      }, delayMs);
    },
    dispose: cancel,
  };
}

export type MobileApplicationActiveWakeup = Extract<
  Wakeups.ConnectionWakeup,
  "application-active-probe" | "application-active-long"
>;

/**
 * Detects an OS sleep / Doze / lock-screen wall-clock jump while the app stayed foregrounded
 * (or returned from `inactive` without passing through `background`).
 */
export function detectForegroundClockJump(
  lastTickMs: number,
  nowMs: number,
  thresholdMs: number = FOREGROUND_CLOCK_JUMP_THRESHOLD_MS,
): boolean {
  return Number.isFinite(lastTickMs) && Number.isFinite(nowMs) && nowMs - lastTickMs >= thresholdMs;
}

export interface NetworkPathSample<T extends string = string> {
  readonly isConnected?: boolean | undefined;
  readonly type?: T | undefined;
}

/**
 * Tracks network path changes including same-type reconnects across an offline drop
 * (`WIFI -> offline -> WIFI`, `CELLULAR -> offline -> CELLULAR`) as well as cross-interface moves.
 */
export function createNetworkPathChangeTracker<T extends string = string>() {
  let previous: T | undefined;
  let sawOffline = false;
  let hasRecorded = false;
  return {
    seed(state: NetworkPathSample<T>): void {
      // A delayed initial network read must never override or corrupt state after a live event arrived.
      if (hasRecorded || previous !== undefined || sawOffline) return;
      if (state.isConnected === false) {
        sawOffline = true;
        return;
      }
      if (state.isConnected === true && state.type !== undefined) {
        previous = state.type;
      }
    },
    record(state: NetworkPathSample<T>): boolean {
      hasRecorded = true;
      if (state.isConnected === false) {
        sawOffline = true;
        return false;
      }
      if (state.isConnected !== true) {
        return false;
      }
      const type = state.type;
      const changed = sawOffline || (previous !== undefined && type !== undefined && type !== previous);
      sawOffline = false;
      if (type !== undefined) {
        previous = type;
      }
      return changed;
    },
  };
}

const IOS_PATH_STATUSES = new Set(["satisfied", "unsatisfied", "requires-connection", "unknown"]);
const OVERLAY_PATH_KINDS = new Set(["other", "vpn"]);

/**
 * Normalizes native path monitor summaries so standby interfaces (`awdl0`, `llw0`, standby `pdp_ip0`,
 * lingering `wifi:en0`) and Android unvalidated non-VPN probes / interface-name churn do not look like
 * path changes, while preserving active transport switches and VPN/Tailscale overlays (including Android
 * split-tunnel `vpn:unvalidated:*` networks).
 */
export function canonicalizeNetworkPathSummary(summary: string | null): string | null {
  if (summary === null || summary === "") return summary;
  const parts = summary.split("|");
  const status = parts[0] ?? "";
  const body = parts[1] ?? "";
  // iOS PenNetworkPath.swift format: `status|used|available`
  if (parts.length === 3 && IOS_PATH_STATUSES.has(status)) {
    const used = Array.from(
      new Set(
        body
          .split(",")
          .map((token) => token.trim())
          .filter((token) => token.length > 0),
      ),
    ).sort();
    return `${status}|${used.join(",")}`;
  }
  // Android PenNetworkPath.kt format: `status|kind1+kind2:validated|unvalidated:iface,...`
  if (parts.length === 2 && (status === "satisfied" || status === "unsatisfied")) {
    const rawEntries = body
      .split(",")
      .map((entry) => entry.trim())
      .filter((entry) => entry.length > 0);
    if (rawEntries.length === 0) return `${status}|`;
    const parsed: Array<{ readonly kinds: ReadonlyArray<string>; readonly validated: boolean }> = [];
    for (const entry of rawEntries) {
      const segments = entry.split(":");
      const rawKinds = segments[0];
      const validity = segments[1];
      if (rawKinds === undefined || (validity !== "validated" && validity !== "unvalidated")) {
        return summary;
      }
      const kinds = rawKinds
        .split("+")
        .map((kind) => kind.trim())
        .filter((kind) => kind.length > 0);
      parsed.push({ kinds, validated: validity === "validated" });
    }
    // Keep all validated transports PLUS any VPN network even when unvalidated (split-tunnel Tailscale/WireGuard).
    const kept = parsed.filter((entry) => entry.validated || entry.kinds.includes("vpn"));
    const source = kept.length > 0 ? kept : parsed;
    const kinds = Array.from(new Set(source.flatMap((entry) => entry.kinds))).sort();
    return `${status}|${kinds.join(",")}`;
  }
  return summary;
}

/**
 * Extracts the underlying physical transport portion of a canonicalized native path summary
 * (stripping overlay markers like `other`/`vpn`) so callers can distinguish additive Tailscale
 * overlays from transport-breaking path moves.
 */
export function extractPhysicalTransportSummary(canonicalSummary: string | null): string {
  if (canonicalSummary === null || canonicalSummary === "") return "";
  const parts = canonicalSummary.split("|");
  if (parts.length !== 2) return canonicalSummary;
  const status = parts[0] ?? "";
  const body = parts[1] ?? "";
  const physical = body
    .split(",")
    .map((token) => token.trim())
    .filter((token) => token.length > 0 && !OVERLAY_PATH_KINDS.has(token))
    .sort();
  return `${status}|${physical.join(",")}`;
}

/** Whether a canonicalized native path summary reports an overlay (`other` on iOS or `vpn` on Android). */
export function hasOverlayInterfaceInSummary(canonicalSummary: string | null): boolean {
  if (canonicalSummary === null || canonicalSummary === "") return false;
  const parts = canonicalSummary.split("|");
  if (parts.length !== 2) return false;
  return (parts[1] ?? "")
    .split(",")
    .some((token) => OVERLAY_PATH_KINDS.has(token.trim()));
}

export type MobileAccountRoomNetworkState = "wifi" | "cellular" | "offline" | "background" | "foreground";

export function mapNetworkStateToAccountRoomState(
  state: NetworkPathSample,
): MobileAccountRoomNetworkState | null {
  if (state.isConnected === false) return "offline";
  if (state.isConnected !== true) return null;
  const normalized = typeof state.type === "string" ? state.type.toUpperCase() : "";
  if (normalized === "WIFI") return "wifi";
  if (normalized === "CELLULAR") return "cellular";
  return "foreground";
}

/**
 * Foreground resume wakeup for mobile.
 *
 * Resumes after `>= 10s` (outside a foreground handoff) emit `"application-active-long"`
 * so active sockets (<= 2: Socket #1 Home/Hub + focused Direct) use fast 3s dead-socket
 * detection, while short resumes emit `"application-active-probe"`. Inactive/undesired
 * environments (3..30) never probe or dial on either wakeup.
 */
export function mobileApplicationActiveWakeup(
  backgroundedAtMs: number | null,
  activeAtMs: number,
  foregroundHandoffActive = false,
): MobileApplicationActiveWakeup | null {
  // iOS goes inactive without suspending for Control Center, alerts, and the app switcher.
  if (backgroundedAtMs === null) return null;
  return !foregroundHandoffActive &&
    activeAtMs - backgroundedAtMs >= MOBILE_LONG_BACKGROUND_AFTER_MS
    ? "application-active-long"
    : "application-active-probe";
}

/**
 * Caps foreground-resume probes strictly to currently active sockets (<= 2: Home/Hub + focused Direct).
 */
export function selectActiveSocketsToProbe(
  activeSocketIds: ReadonlyArray<string>,
  maxActiveSockets: number = MAX_ACTIVE_MOBILE_SOCKETS,
): ReadonlyArray<string> {
  const cap = Math.max(0, Math.min(MAX_ACTIVE_MOBILE_SOCKETS, Math.floor(maxActiveSockets)));
  const unique: Array<string> = [];
  const seen = new Set<string>();
  for (const id of activeSocketIds) {
    if (seen.has(id)) continue;
    seen.add(id);
    unique.push(id);
    if (unique.length >= cap) break;
  }
  return unique;
}
