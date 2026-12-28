/**
 * Standby mode: the relay routes answer 503 before any Durable Object call unless a fresh state in KV
 * says that the primary relay is down and the month's outage budget is not used up. A cron run once a
 * minute probes the primary and writes that state.
 */
import type { Env } from "./limits.ts";

export const STATE_KEY = "standby-state";
/** Two missed cron runs on top of the caches below still leave a state fresh. */
export const MAX_STATE_AGE_MS = 180_000;
/** The shortest edge cache KV allows, also how long one isolate reuses a read. */
const READ_CACHE_S = 30;
const MAX_CLOCK_SKEW_MS = 60_000;
const PROBE_TIMEOUT_MS = 5_000;
const FAILURES_TO_OPEN = 2;
/** Nodes leave a standby relay a minute after a primary works again; sockets still here later are closed. */
const DRAIN_AFTER_RECOVERY_MS = 300_000;
/** The longest a closed state may have hidden an open gate from a cron run. */
const HIDDEN_MINUTES_MAX = MAX_STATE_AGE_MS / 60_000;

const MINUTE_MS = 60_000;
/** A Durable Object's duration counts at its full 128 MB, 0.128 GB. */
const ROOM_GB = 0.128;
const DEFAULT_ESTIMATED_ROOMS = 500;
const DEFAULT_MONTHLY_GB_S_CAP = 300_000;

export interface StandbyState {
  readonly checkedAtMs: number;
  readonly primaryHealthy: boolean;
  readonly consecutiveFailures: number;
  readonly gateOpen: boolean;
  /** Since when the gate is closed, null while it is open. */
  readonly gateClosedAtMs: number | null;
  /** Minutes with an open gate in monthKey, and the duration estimated for them. */
  readonly outageActiveMinutes: number;
  /** The UTC month (YYYY-MM) the counts belong to. */
  readonly monthKey: string;
  readonly estimatedGbSecondsUsed: number;
  readonly budgetTripped: boolean;
}

export type ClosedReason =
  | "state_unavailable"
  | "state_missing"
  | "state_malformed"
  | "state_stale"
  | "outage_budget_reached"
  | "primary_healthy"
  | "primary_failure_unconfirmed";

type StateRead = StandbyState | "state_unavailable" | "state_missing" | "state_malformed";

/**
 * Only an explicit false, or no standby setting at all, makes a normal relay: a typo or a forgotten
 * binding refuses connections and cannot open the relay.
 */
export function standbyEnabled(env: Env): boolean {
  const flag = String(env.STANDBY_GATE_ENABLED ?? "")
    .trim()
    .toLowerCase();
  if (flag === "") return Boolean(env.PRIMARY_HEALTHZ_URL) || env.STANDBY_STATE !== undefined;
  return flag !== "false";
}

function numberVar(raw: string | number | undefined, fallback: number, min: number): number {
  const value = String(raw ?? "").trim() === "" ? Number.NaN : Number(raw);
  return Number.isFinite(value) && value >= min ? value : fallback;
}

function budgetOf(env: Env): { readonly perMinute: number; readonly cap: number } {
  const rooms = numberVar(env.STANDBY_ESTIMATED_ROOMS, DEFAULT_ESTIMATED_ROOMS, 1);
  return {
    perMinute: rooms * ROOM_GB * 60,
    cap: numberVar(env.STANDBY_MONTHLY_GB_S_CAP, DEFAULT_MONTHLY_GB_S_CAP, 0),
  };
}

function parseState(raw: string): StandbyState | null {
  let value: Partial<Record<keyof StandbyState, unknown>> | null;
  try {
    value = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof value !== "object" || value === null) return null;
  const isCount = (n: unknown) => typeof n === "number" && Number.isFinite(n) && n >= 0;
  const valid =
    isCount(value.checkedAtMs) &&
    typeof value.primaryHealthy === "boolean" &&
    isCount(value.consecutiveFailures) &&
    typeof value.gateOpen === "boolean" &&
    (value.gateClosedAtMs === null || isCount(value.gateClosedAtMs)) &&
    isCount(value.outageActiveMinutes) &&
    typeof value.monthKey === "string" &&
    /^\d{4}-\d{2}$/.test(value.monthKey) &&
    isCount(value.estimatedGbSecondsUsed) &&
    typeof value.budgetTripped === "boolean";
  return valid ? (value as StandbyState) : null;
}

async function readState(env: Env): Promise<StateRead> {
  let raw: string | null;
  try {
    if (!env.STANDBY_STATE) return "state_unavailable";
    raw = await env.STANDBY_STATE.get(STATE_KEY, { type: "text", cacheTtl: READ_CACHE_S });
  } catch {
    return "state_unavailable";
  }
  return raw === null ? "state_missing" : (parseState(raw) ?? "state_malformed");
}

function isFresh(state: StandbyState, now: number): boolean {
  const age = now - state.checkedAtMs;
  return age <= MAX_STATE_AGE_MS && age >= -MAX_CLOCK_SKEW_MS;
}

function closedReason(state: StateRead, cap: number, now: number): ClosedReason | null {
  if (typeof state === "string") return state;
  if (!isFresh(state, now)) return "state_stale";
  if (state.budgetTripped || state.estimatedGbSecondsUsed >= cap) return "outage_budget_reached";
  if (state.primaryHealthy) return "primary_healthy";
  if (!state.gateOpen || state.consecutiveFailures < FAILURES_TO_OPEN) {
    return "primary_failure_unconfirmed";
  }
  return null;
}

let cached: { readonly state: StateRead; readonly at: number } | undefined;

/**
 * The refusal for a relay route, or null while the gate is open. An isolate reads KV once in 30 s. Only
 * the requests that arrive during its very first read add theirs: Workers cannot share a pending read
 * between requests.
 */
export async function standbyRefusal(env: Env): Promise<Response | null> {
  if (!standbyEnabled(env)) return null;
  const asked = Date.now();
  if (!cached || asked - cached.at >= READ_CACHE_S * 1000 || asked < cached.at) {
    // Requests that arrive during this read go by the old state, whose age is still checked below.
    if (cached) cached = { state: cached.state, at: asked };
    cached = { state: await readState(env), at: asked };
  }
  const reason = closedReason(cached.state, budgetOf(env).cap, Date.now());
  if (reason === null) return null;
  return Response.json(
    { error: "standby_inactive", reason },
    { status: 503, headers: { "cache-control": "no-store", "retry-after": "30" } },
  );
}

/**
 * What a Room does with the sockets it still holds: drain when the budget is used up or the primary has
 * been back for a while, unknown when the state is missing, malformed, stale or unreadable.
 */
export async function standbyVerdict(env: Env): Promise<"off" | "keep" | "drain" | "unknown"> {
  if (!standbyEnabled(env)) return "off";
  const state = await readState(env);
  const now = Date.now();
  const reason = closedReason(state, budgetOf(env).cap, now);
  if (typeof state === "string" || reason === "state_stale") return "unknown";
  if (reason === "outage_budget_reached") return "drain";
  const recovered =
    reason === "primary_healthy" &&
    state.gateClosedAtMs !== null &&
    now - state.gateClosedAtMs >= DRAIN_AFTER_RECOVERY_MS;
  return recovered ? "drain" : "keep";
}

async function probePrimary(url: string): Promise<boolean> {
  try {
    const response = await fetch(url, {
      redirect: "manual",
      cache: "no-store",
      signal: AbortSignal.timeout(PROBE_TIMEOUT_MS),
    });
    await response.body?.cancel();
    return response.status === 200;
  } catch {
    return false;
  }
}

function nextState(previous: StateRead, healthy: boolean, env: Env, now: number): StandbyState {
  const { perMinute, cap } = budgetOf(env);
  const monthKey = new Date(now).toISOString().slice(0, 7);
  const state = typeof previous === "string" ? null : previous;
  const month = state?.monthKey === monthKey ? state : null;

  // Charged by the clock: a run may have been skipped, or KV may have returned an older state than the last.
  let minutes = 0;
  if (state) {
    const since = Math.max(state.checkedAtMs, Date.parse(`${monthKey}-01T00:00:00Z`));
    const elapsed = Math.round((now - since) / MINUTE_MS);
    // From a closed state, the runs that can have opened the gate since then count as well.
    const toOpen = Math.max(0, FAILURES_TO_OPEN - state.consecutiveFailures);
    if (state.gateOpen) minutes = Math.max(1, elapsed);
    else if (!state.budgetTripped && !(state.primaryHealthy && healthy)) {
      minutes = Math.min(HIDDEN_MINUTES_MAX, Math.max(0, elapsed - toOpen));
    }
  }
  // What a malformed state had counted is unknown, so the month counts as used up.
  const before = previous === "state_malformed" ? cap : (month?.estimatedGbSecondsUsed ?? 0);
  const estimatedGbSecondsUsed = before + minutes * perMinute;
  const budgetTripped = month?.budgetTripped === true || estimatedGbSecondsUsed >= cap;

  const failuresBefore = state && isFresh(state, now) ? state.consecutiveFailures : 0;
  const consecutiveFailures = healthy ? 0 : failuresBefore + 1;
  const gateOpen = consecutiveFailures >= FAILURES_TO_OPEN && !budgetTripped;
  return {
    checkedAtMs: now,
    primaryHealthy: healthy,
    consecutiveFailures,
    gateOpen,
    gateClosedAtMs: gateOpen ? null : (state?.gateClosedAtMs ?? now),
    outageActiveMinutes: (month?.outageActiveMinutes ?? 0) + minutes,
    monthKey,
    estimatedGbSecondsUsed,
    budgetTripped,
  };
}

/** One cron run. It throws instead of guessing: the state then goes stale, which closes the gate. */
export async function runStandbyCheck(env: Env): Promise<void> {
  if (!standbyEnabled(env)) return;
  const url = env.PRIMARY_HEALTHZ_URL ?? "";
  if (!URL.canParse(url) || !/^https?:$/.test(new URL(url).protocol)) {
    throw new Error("PRIMARY_HEALTHZ_URL is not an http(s) URL");
  }
  const previous = await readState(env);
  if (previous === "state_unavailable" || !env.STANDBY_STATE) {
    throw new Error("STANDBY_STATE cannot be read");
  }
  const healthy = await probePrimary(url);
  const next = nextState(previous, healthy, env, Date.now());
  await env.STANDBY_STATE.put(STATE_KEY, JSON.stringify(next));
}
