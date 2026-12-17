import {
  defaultHotShellKvStore,
  isDurableHotShellStorageAvailable,
  registerHotShellStoreResetHook,
  type HotShellKvStore,
} from "../persistence/hot-shell-store";

/**
 * Switch for the phone's Pen service groups during the Go to Rust move (Phase 2): goat.mobile.pen_services.v1.
 *
 * Each group decides its backend once per JS runtime and only moves toward its fallback afterwards. A group's Rust
 * path starts only in the foreground, behind a durable pending marker, so two launches that die before the marker
 * clears latch the group back to its fallback. Every Rust operation carries the activation it started under; when
 * an activation retires (background, intentional reload, fatal fault) its late results are stale and never processed.
 * The switch assumes it is the only writer of its key: one JS runtime, as with goat.mobile.pen_transport.v1.
 */
export const PEN_SERVICES_STORAGE_KEY = "goat.mobile.pen_services.v1";
export const PEN_SERVICE_GROUPS = ["pairing", "httpMedia", "sleep", "outbox"] as const;
export type PenServiceGroup = (typeof PEN_SERVICE_GROUPS)[number];
export type PenServiceBackend = "go" | "rust" | "disabled";

/** Where each group runs while Rust is off. Outbox has no Go implementation. */
export const PEN_SERVICE_FALLBACK: Readonly<Record<PenServiceGroup, "go" | "disabled">> = {
  pairing: "go", httpMedia: "go", sleep: "go", outbox: "disabled",
};
/** The GoatPenRs class of each group (apps/mobile/modules/goat-pen-rs, GoatPenRs+<Group>.swift / GoatPenRs<Group>.kt). */
export const PEN_SERVICE_NATIVE_CLASS: Readonly<Record<PenServiceGroup, string>> = {
  pairing: "Pairing", httpMedia: "HttpMedia", sleep: "Sleep", outbox: "Outbox",
};
/** The lowest native group version this JS speaks. A JS update can run on an older binary that lacks the group. */
export const PEN_SERVICE_RUST_VERSION = 1;
export const PEN_SERVICES_CRASH_LIMIT = 2;
export const PEN_SERVICES_HEALTH_WINDOW_MS = 10_000;
const HEALTH_RETRY_MS = 1_000;

export type PenServiceLaunchReason =
  | "configured" | "default" | "damaged" | "latched" | "native-missing" | "non-durable" | "storage";
/** Why a group configured for Rust served an operation on its fallback. */
export type PenServiceFallbackReason =
  | "latched" | "native-missing" | "storage" | "background" | "reloading" | "exhausted";
export type PenServiceTicketReason = "active" | "unknown-group" | PenServiceLaunchReason | PenServiceFallbackReason;
export type PenServiceOutcome = "ok" | "error" | "fatal";
export type PenServiceSettlement = "processed" | "stale" | "duplicate";

export interface PenServiceLaunchGroup {
  readonly backend: PenServiceBackend;
  readonly reason: PenServiceLaunchReason;
  /** The launch record asked for Rust, whatever the backend became. */
  readonly configured: boolean;
  readonly latchedAtMs: number | null;
}
export type PenServicesLaunchState = Readonly<Record<PenServiceGroup, PenServiceLaunchGroup>>;

export interface PenServiceTicket {
  readonly id: number;
  readonly group: string;
  readonly backend: PenServiceBackend;
  readonly activationId: number | null;
  readonly reason: PenServiceTicketReason;
}

/** Why an activation ended: the app went to the background, an intentional reload, or a fatal Rust fault. */
export type PenServiceRetirementReason = "background" | "reload" | "fatal";
/**
 * Lifecycle notifications for wire lanes that hold Rust handles (a pairing stream, an account room): an activation
 * retired (release every handle opened under it), a reload began, or a reload did not happen and activations resume.
 */
export type PenServiceLifecycleEvent =
  | { readonly kind: "retired"; readonly group: PenServiceGroup; readonly activationId: number; readonly reason: PenServiceRetirementReason }
  | { readonly kind: "reloading" }
  | { readonly kind: "restored" }
  /** The app is active again (React Native AppState "active"). */
  | { readonly kind: "active" };

export interface PenServiceCounters {
  readonly eligible: number;
  readonly actual: number;
  readonly fallback: number;
  readonly fallbackBy: Readonly<Record<PenServiceFallbackReason, number>>;
  readonly success: number;
  readonly failure: number;
  readonly fatal: number;
  readonly stale: number;
  readonly storageFailures: number;
}

/** The slice of the GoatPenRs module the switch reads: `GoatPenRs.<Class>.version()`. */
export type PenServicesNative = Readonly<Record<string, { readonly version?: () => unknown } | undefined>>;

export interface PenServicesDependencies {
  readonly kv: HotShellKvStore;
  readonly isDurable: () => boolean;
  readonly now: () => number;
  readonly setTimer: (cb: () => void, ms: number) => ReturnType<typeof setTimeout>;
  readonly clearTimer: (handle: ReturnType<typeof setTimeout>) => void;
  readonly isForeground: () => boolean;
  readonly subscribeAppState: (listener: (state: string) => void) => { remove(): void } | null;
  readonly native: () => PenServicesNative | null;
  readonly reportError: (error: unknown) => void;
}

interface Entry {
  readonly configured: "rust" | "fallback";
  readonly pending: boolean;
  readonly crashes: number;
  readonly latchedAtMs: number | null;
  readonly activation: number;
}

const DEFAULT_ENTRY: Entry = { configured: "fallback", pending: false, crashes: 0, latchedAtMs: null, activation: 0 };

type Retry = { readonly kind: "latch"; readonly atMs: number }
  | { readonly kind: "clear"; readonly activation: number; readonly healthy: boolean };

interface Counters {
  eligible: number;
  actual: number;
  fallback: number;
  fallbackBy: Record<PenServiceFallbackReason, number>;
  success: number;
  failure: number;
  fatal: number;
  stale: number;
  storageFailures: number;
}

interface GroupRuntime {
  activationId: number | null;
  lastIssued: number;
  latched: boolean;
  timer: ReturnType<typeof setTimeout> | null;
  retry: Retry | null;
  readonly counters: Counters;
}

interface Runtime {
  readonly deps: PenServicesDependencies;
  readonly launch: PenServicesLaunchState;
  readonly groups: Record<PenServiceGroup, GroupRuntime>;
  readonly listeners: Set<(group: PenServiceGroup, counters: PenServiceCounters) => void>;
  readonly lifecycleListeners: Set<(event: PenServiceLifecycleEvent) => void>;
  readonly lifecycle: PenServiceLifecycleEvent[];
  readonly dirty: Set<PenServiceGroup>;
  emitting: boolean;
  subscription: { remove(): void } | null;
  reloading: boolean;
  nextTicketId: number;
}

interface TicketState {
  readonly rt: Runtime | null;
  settled: boolean;
}

// One switch per JS runtime even when modules are re-evaluated (Fast Refresh, test module resets).
const slot = globalThis as typeof globalThis & {
  __GOAT_PEN_SERVICES_LAUNCH__?: Runtime;
  __GOAT_PEN_SERVICES_TICKETS__?: WeakMap<object, TicketState>;
};
const tickets = (slot.__GOAT_PEN_SERVICES_TICKETS__ ??= new WeakMap<object, TicketState>());

function isGroup(group: string): group is PenServiceGroup {
  return (PEN_SERVICE_GROUPS as readonly string[]).includes(group);
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isCount(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function parseEntry(value: unknown): Entry | null {
  if (!isPlainObject(value)) return null;
  const { configured, pending, crashes, latchedAtMs, activation } = value;
  if ((configured !== "rust" && configured !== "fallback") || typeof pending !== "boolean" || !isCount(crashes) ||
    !isCount(activation) || (latchedAtMs !== null && (typeof latchedAtMs !== "number" || !Number.isFinite(latchedAtMs)))) {
    return null;
  }
  return { configured, pending, crashes, latchedAtMs, activation };
}

/**
 * ok: a v1 record (or none). io: the store could not be read, so nothing is known. unreadable: not a JSON object.
 * foreign: an object another version wrote (v is not 1). damaged: a v1 record without a groups object.
 */
type Stored =
  | { readonly kind: "ok"; readonly top: Record<string, unknown>; readonly groups: Record<string, unknown> }
  | { readonly kind: "io" | "unreadable" | "foreign" | "damaged" };

const EMPTY_RECORD: Extract<Stored, { kind: "ok" }> = { kind: "ok", top: { v: 1 }, groups: {} };

function readStored(kv: HotShellKvStore): Stored {
  let raw: string | null;
  try {
    raw = kv.getStringSync(PEN_SERVICES_STORAGE_KEY);
  } catch {
    return { kind: "io" };
  }
  if (raw === null) return EMPTY_RECORD;
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return { kind: "unreadable" };
  }
  if (!isPlainObject(value)) return { kind: "unreadable" };
  if (value.v !== 1) return { kind: "foreign" };
  if (!isPlainObject(value.groups)) return { kind: "damaged" };
  return { kind: "ok", top: value, groups: value.groups };
}

/** An own entry, the defaults when absent, or null when malformed. */
function entryOf(groups: Record<string, unknown>, group: PenServiceGroup): Entry | null {
  return Object.hasOwn(groups, group) ? parseEntry(groups[group]) : DEFAULT_ENTRY;
}

/** The entry after a write this runtime owes, or null when the stored entry no longer needs it. */
function applyOwed(entry: Entry, retry: Retry): Entry | null {
  if (retry.kind === "latch") {
    return entry.latchedAtMs !== null && !entry.pending
      ? null
      : { ...entry, pending: false, latchedAtMs: entry.latchedAtMs ?? retry.atMs };
  }
  return entry.pending && entry.activation === retry.activation
    ? { ...entry, pending: false, crashes: retry.healthy ? 0 : entry.crashes }
    : null;
}

/**
 * Write one group's entry. Every other group's owed write (a latch above all) rides along, so no successful write can
 * leave a latch only in memory; the ones that land are settled.
 */
function writeEntry(
  rt: Runtime | undefined,
  kv: HotShellKvStore,
  stored: Extract<Stored, { kind: "ok" }>,
  group: PenServiceGroup,
  entry: Entry,
): boolean {
  const groups: Record<string, unknown> = { ...stored.groups };
  // Data properties even for names that would otherwise hit Object.prototype setters.
  const put = (name: PenServiceGroup, value: Entry) =>
    Object.defineProperty(groups, name, { value, enumerable: true, writable: true, configurable: true });
  put(group, entry);
  const carried: PenServiceGroup[] = [];
  for (const other of PEN_SERVICE_GROUPS) {
    const retry = other === group ? null : rt?.groups[other].retry;
    if (!retry) continue;
    const current = entryOf(stored.groups, other);
    // A malformed entry cannot carry the write; it stays owed.
    if (!current) continue;
    const next = applyOwed(current, retry);
    if (next) put(other, next);
    carried.push(other);
  }
  try {
    kv.setStringSync(PEN_SERVICES_STORAGE_KEY, JSON.stringify({ ...stored.top, v: 1, groups }));
  } catch {
    return false;
  }
  for (const other of carried) rt!.groups[other].retry = null;
  return true;
}

type MutateResult = "written" | "unchanged" | "refused";

/** Read the latest record, change only this group's valid entry, write it back. Damaged state is never written. */
function mutate(rt: Runtime, group: PenServiceGroup, change: (entry: Entry) => Entry | null): MutateResult {
  const stored = readStored(rt.deps.kv);
  if (stored.kind !== "ok") return "refused";
  const entry = entryOf(stored.groups, group);
  if (!entry) return "refused";
  const next = change(entry);
  if (next === null) return "unchanged";
  if (writeEntry(rt, rt.deps.kv, stored, group, next)) return "written";
  rt.groups[group].counters.storageFailures += 1;
  notify(rt, group);
  return "refused";
}

function emptyCounters(): Counters {
  return {
    eligible: 0, actual: 0, fallback: 0, success: 0, failure: 0, fatal: 0, stale: 0, storageFailures: 0,
    fallbackBy: {
      latched: 0, "native-missing": 0, storage: 0, background: 0, reloading: 0, exhausted: 0,
    },
  };
}

function snapshot(counters: Counters): PenServiceCounters {
  return { ...counters, fallbackBy: { ...counters.fallbackBy } };
}

/** Mark a group's counters changed. Subscribers hear about it from emit(), once the state change is complete. */
function notify(rt: Runtime, group: PenServiceGroup): void {
  rt.dirty.add(group);
}

/** Tell subscribers about changed counters. A subscriber may call back in; its changes are sent by this same loop. */
function emit(rt: Runtime): void {
  if (rt.emitting) return;
  rt.emitting = true;
  try {
    while (rt.dirty.size > 0 || rt.lifecycle.length > 0) {
      for (const group of rt.dirty) {
        rt.dirty.delete(group);
        const counters = snapshot(rt.groups[group].counters);
        for (const listener of [...rt.listeners]) {
          try {
            listener(group, counters);
          } catch (error) {
            rt.deps.reportError(error);
          }
        }
      }
      const event = rt.lifecycle.shift();
      if (event === undefined) continue;
      for (const listener of [...rt.lifecycleListeners]) {
        try {
          listener(event);
        } catch (error) {
          rt.deps.reportError(error);
        }
      }
    }
  } finally {
    rt.emitting = false;
  }
}

function nativeVersion(deps: PenServicesDependencies, group: PenServiceGroup): number {
  try {
    const version = deps.native()?.[PEN_SERVICE_NATIVE_CLASS[group]]?.version?.();
    return typeof version === "number" && Number.isSafeInteger(version) ? version : 0;
  } catch {
    // A binary without the class, or one whose call throws, has no usable Rust path: the group stays on its fallback.
    return 0;
  }
}

function decide(rt: Runtime, group: PenServiceGroup, stored: Stored): PenServiceLaunchGroup {
  const fallback = (reason: PenServiceLaunchReason, configured = false, latchedAtMs: number | null = null) =>
    ({ backend: PEN_SERVICE_FALLBACK[group], reason, configured, latchedAtMs });
  const { deps } = rt;
  let durable: boolean;
  try {
    durable = deps.isDurable();
  } catch {
    durable = false;
  }
  if (!durable) return fallback("non-durable");
  if (stored.kind === "io") return fallback("storage");
  if (stored.kind !== "ok") return fallback("damaged");
  const entry = entryOf(stored.groups, group);
  if (!entry) return fallback("damaged");
  const configured = entry.configured === "rust";
  if (entry.latchedAtMs !== null) return fallback("latched", configured, entry.latchedAtMs);
  if (entry.pending) {
    const crashes = Math.min(entry.crashes + 1, Number.MAX_SAFE_INTEGER);
    if (crashes >= PEN_SERVICES_CRASH_LIMIT) {
      const latchedAtMs = deps.now();
      // A failed write still latches this launch and is retried on the next lifecycle event or begin.
      if (mutate(rt, group, (latest) => ({ ...latest, pending: false, crashes, latchedAtMs })) !== "written") {
        rt.groups[group].retry = { kind: "latch", atMs: latchedAtMs };
      }
      return fallback("latched", configured, latchedAtMs);
    }
    if (mutate(rt, group, (latest) => ({ ...latest, pending: false, crashes })) !== "written") {
      return fallback("storage", configured);
    }
  }
  if (!configured) return fallback("default");
  if (nativeVersion(deps, group) < PEN_SERVICE_RUST_VERSION) return fallback("native-missing", true);
  return { backend: "rust", reason: "configured", configured: true, latchedAtMs: null };
}

const defaults: PenServicesDependencies = {
  kv: defaultHotShellKvStore,
  isDurable: isDurableHotShellStorageAvailable,
  now: Date.now,
  setTimer: (cb, ms) => setTimeout(cb, ms),
  clearTimer: (timer) => clearTimeout(timer),
  isForeground: () => false,
  subscribeAppState: () => null,
  native: () => null,
  reportError: (error) => {
    setTimeout(() => {
      throw error;
    }, 0);
  },
};

/** Decide every group's backend for this JS runtime. Later calls return the first decision. */
export function penServicesLaunch(overrides?: Partial<PenServicesDependencies>): PenServicesLaunchState {
  const existing = slot.__GOAT_PEN_SERVICES_LAUNCH__;
  if (existing) return existing.launch;
  const deps: PenServicesDependencies = { ...defaults, ...overrides };
  const groups = {} as Record<PenServiceGroup, GroupRuntime>;
  for (const group of PEN_SERVICE_GROUPS) {
    groups[group] = { activationId: null, lastIssued: 0, latched: false, timer: null, retry: null, counters: emptyCounters() };
  }
  const launch = {} as Record<PenServiceGroup, PenServiceLaunchGroup>;
  const rt: Runtime = {
    deps, launch, groups, listeners: new Set(), lifecycleListeners: new Set(), lifecycle: [], dirty: new Set(), emitting: false, subscription: null, reloading: false,
    nextTicketId: 1,
  };
  const stored = readStored(deps.kv);
  for (const group of PEN_SERVICE_GROUPS) {
    launch[group] = Object.freeze(decide(rt, group, stored));
    groups[group].latched = launch[group].reason === "latched";
  }
  Object.freeze(launch);
  slot.__GOAT_PEN_SERVICES_LAUNCH__ = rt;
  rt.dirty.clear();
  rt.subscription = deps.subscribeAppState((state) => onAppState(rt, state));
  return launch;
}

function current(): Runtime {
  penServicesLaunch();
  return slot.__GOAT_PEN_SERVICES_LAUNCH__!;
}

function issue(rt: Runtime | null, ticket: Omit<PenServiceTicket, "id">): PenServiceTicket {
  const id = rt ? rt.nextTicketId++ : 0;
  const frozen = Object.freeze({ id, ...ticket });
  tickets.set(frozen, { rt, settled: false });
  return frozen;
}

function clearTimer(rt: Runtime, state: GroupRuntime): void {
  if (state.timer !== null) rt.deps.clearTimer(state.timer);
  state.timer = null;
}

/** Retry a write this group still owes, the latch first. True when nothing is owed. */
function flushRetry(rt: Runtime, group: PenServiceGroup): boolean {
  const state = rt.groups[group];
  const retry = state.retry;
  if (!retry) return true;
  if (mutate(rt, group, (latest) => applyOwed(latest, retry)) === "refused") return false;
  state.retry = null;
  return true;
}

function clearMarker(rt: Runtime, group: PenServiceGroup, activation: number, healthy: boolean): boolean {
  const state = rt.groups[group];
  const owed = state.retry;
  if (owed?.kind === "latch") return flushRetry(rt, group);
  // An activation that passed its health window stays healthy when a later retirement repeats the clear.
  const wasHealthy = owed?.kind === "clear" && owed.activation === activation && owed.healthy;
  state.retry = { kind: "clear", activation, healthy: healthy || wasHealthy };
  return flushRetry(rt, group);
}

/** End the current activation: its tickets become stale. The marker clears; only the health window resets crashes. */
function retire(rt: Runtime, group: PenServiceGroup, reason: PenServiceRetirementReason): void {
  const state = rt.groups[group];
  clearTimer(rt, state);
  const activation = state.activationId;
  state.activationId = null;
  if (activation !== null) {
    clearMarker(rt, group, activation, false);
    rt.lifecycle.push({ kind: "retired", group, activationId: activation, reason });
  }
}

function armHealth(rt: Runtime, group: PenServiceGroup, activation: number, delay: number, retries: number): void {
  const state = rt.groups[group];
  state.timer = rt.deps.setTimer(() => {
    if (slot.__GOAT_PEN_SERVICES_LAUNCH__ !== rt || state.activationId !== activation) return;
    state.timer = null;
    if (!clearMarker(rt, group, activation, true) && retries > 0) armHealth(rt, group, activation, HEALTH_RETRY_MS, retries - 1);
    emit(rt);
  }, delay);
}

function onAppState(rt: Runtime, appState: string): void {
  if (slot.__GOAT_PEN_SERVICES_LAUNCH__ !== rt) return;
  for (const group of PEN_SERVICE_GROUPS) {
    if (appState === "background") retire(rt, group, "background");
    if (appState === "background" || appState === "active") flushRetry(rt, group);
  }
  if (appState === "active") rt.lifecycle.push({ kind: "active" });
  emit(rt);
}

function activate(rt: Runtime, group: PenServiceGroup): number | "storage" | "exhausted" | "latched" {
  const state = rt.groups[group];
  // Assigned inside the mutate callback, which control-flow narrowing cannot see.
  let refusal = "exhausted" as "exhausted" | "latched";
  let id = 0;
  const result = mutate(rt, group, (latest) => {
    if (latest.latchedAtMs !== null) {
      refusal = "latched";
      return null;
    }
    id = Math.max(latest.activation, state.lastIssued) + 1;
    return Number.isSafeInteger(id) ? { ...latest, pending: true, activation: id } : null;
  });
  if (result === "refused") return "storage";
  if (result === "unchanged") {
    if (refusal === "latched") state.latched = true;
    return refusal;
  }
  // The new marker supersedes an owed clear of an older activation.
  state.retry = null;
  state.activationId = id;
  state.lastIssued = id;
  armHealth(rt, group, id, PEN_SERVICES_HEALTH_WINDOW_MS, 1);
  return id;
}

/** Configured demand served by the fallback since launch; null when the group was not configured for Rust. */
function launchFallbackReason(launch: PenServiceLaunchGroup): PenServiceFallbackReason | null {
  if (!launch.configured) return null;
  return launch.reason === "latched" || launch.reason === "native-missing" ? launch.reason : "storage";
}

/** Take a ticket immediately before dispatching one operation of a group to its backend. */
export function beginPenServiceOperation(group: PenServiceGroup): PenServiceTicket {
  if (!isGroup(group)) {
    return issue(null, { group, backend: "disabled", activationId: null, reason: "unknown-group" });
  }
  const rt = current();
  const ticket = admit(rt, group);
  emit(rt);
  return ticket;
}

function admit(rt: Runtime, group: PenServiceGroup): PenServiceTicket {
  const launch = rt.launch[group];
  const state = rt.groups[group];
  const counters = state.counters;
  const fallback = (reason: PenServiceTicketReason, counted: PenServiceFallbackReason | null): PenServiceTicket => {
    if (counted !== null) {
      counters.eligible += 1;
      counters.fallback += 1;
      counters.fallbackBy[counted] += 1;
      notify(rt, group);
    }
    return issue(rt, { group, backend: PEN_SERVICE_FALLBACK[group], activationId: null, reason });
  };
  flushRetry(rt, group);
  if (launch.backend !== "rust") return fallback(launch.reason, launchFallbackReason(launch));
  const served = (reason: PenServiceFallbackReason) => fallback(reason, reason);
  if (state.latched) return served("latched");
  if (state.activationId === null) {
    if (rt.reloading) return served("reloading");
    let foreground: boolean;
    try {
      foreground = rt.deps.isForeground();
    } catch {
      foreground = false;
    }
    if (!foreground) return served("background");
    const activated = activate(rt, group);
    if (typeof activated !== "number") return served(activated);
  }
  counters.eligible += 1;
  counters.actual += 1;
  notify(rt, group);
  return issue(rt, { group, backend: "rust", activationId: state.activationId, reason: "active" });
}

/**
 * Consume a ticket's result once. "stale": its activation retired, drop the result. "duplicate": already settled or
 * not issued here, drop it. "fatal" on a current Rust ticket latches the group to its fallback.
 */
export function settlePenServiceOperation(ticket: PenServiceTicket, outcome: PenServiceOutcome): PenServiceSettlement {
  const ticketState = tickets.get(ticket);
  if (!ticketState || ticketState.settled) return "duplicate";
  ticketState.settled = true;
  const rt = ticketState.rt;
  if (ticket.backend !== "rust" || !rt || !isGroup(ticket.group)) return "processed";
  const group = ticket.group;
  const state = rt.groups[group];
  if (slot.__GOAT_PEN_SERVICES_LAUNCH__ !== rt || state.activationId === null || state.activationId !== ticket.activationId) {
    state.counters.stale += 1;
    notify(rt, group);
    emit(rt);
    return "stale";
  }
  if (outcome === "ok") state.counters.success += 1;
  else if (outcome === "error") state.counters.failure += 1;
  else {
    state.counters.fatal += 1;
    state.latched = true;
    clearTimer(rt, state);
    state.activationId = null;
    rt.lifecycle.push({ kind: "retired", group, activationId: ticket.activationId!, reason: "fatal" });
    state.retry = { kind: "latch", atMs: rt.deps.now() };
    flushRetry(rt, group);
  }
  notify(rt, group);
  emit(rt);
  return "processed";
}

export interface PenServicesReloadRetirement {
  /** Every marker clear and latch reached storage, so reloading cannot cost crash budget or lose a latch. */
  readonly durable: boolean;
  /** The reload did not happen: admit activations again. */
  readonly restore: () => void;
}

/** Call right before an intentional JS reload: retires every activation and refuses new ones until restore(). */
export function retirePenServicesForReload(): PenServicesReloadRetirement {
  const rt = current();
  rt.reloading = true;
  rt.lifecycle.push({ kind: "reloading" });
  for (const group of PEN_SERVICE_GROUPS) {
    retire(rt, group, "reload");
    flushRetry(rt, group);
  }
  // A later group's write carries an earlier group's failed one, so only what is still owed at the end counts.
  const durable = PEN_SERVICE_GROUPS.every((group) => rt.groups[group].retry === null);
  emit(rt);
  return {
    durable,
    restore: () => {
      if (slot.__GOAT_PEN_SERVICES_LAUNCH__ !== rt || !rt.reloading) return;
      rt.reloading = false;
      rt.lifecycle.push({ kind: "restored" });
      emit(rt);
    },
  };
}

/**
 * Store the group's preference for the next launch. False for an unknown group, a store that cannot be read, a record
 * another version wrote, or a failed write. Writes this runtime still owes the group (a latch first) go in the same write.
 */
export function setPenServiceConfigured(group: PenServiceGroup, configured: "rust" | "fallback"): boolean {
  if (!isGroup(group)) return false;
  const rt = slot.__GOAT_PEN_SERVICES_LAUNCH__;
  const kv = rt?.deps.kv ?? defaults.kv;
  if (rt) for (const other of PEN_SERVICE_GROUPS) flushRetry(rt, other);
  const read = readStored(kv);
  if (read.kind === "io" || read.kind === "foreign") return false;
  // An explicit choice may replace state that is not a usable v1 record of this format.
  const stored = read.kind === "ok" ? read : EMPTY_RECORD;
  let entry = entryOf(stored.groups, group) ?? DEFAULT_ENTRY;
  const owed = rt?.groups[group].retry ?? null;
  if (owed) entry = applyOwed(entry, owed) ?? entry;
  const written = writeEntry(rt, kv, stored, group, { ...entry, configured });
  if (rt) {
    if (written) rt.groups[group].retry = null;
    else {
      rt.groups[group].counters.storageFailures += 1;
      notify(rt, group);
    }
    emit(rt);
  }
  return written;
}

/** Whether `activationId` is still the group's current activation: a Rust handle opened under it may be used. */
export function isPenServiceActivationCurrent(group: PenServiceGroup, activationId: number | null): boolean {
  const rt = slot.__GOAT_PEN_SERVICES_LAUNCH__;
  if (!rt || !isGroup(group) || activationId === null) return false;
  const state = rt.groups[group];
  return !state.latched && state.activationId === activationId;
}

/** Whether an intentional reload has retired every activation and refuses new ones (until its restore). */
export function isPenServicesReloading(): boolean {
  return slot.__GOAT_PEN_SERVICES_LAUNCH__?.reloading === true;
}

/** Whether the app is in the foreground now (the AppState the switch was launched with). */
export function isPenServicesForeground(): boolean {
  const rt = slot.__GOAT_PEN_SERVICES_LAUNCH__;
  if (!rt) return false;
  try {
    return rt.deps.isForeground();
  } catch {
    return false;
  }
}

/** Hear every retirement, reload and active edge, after the switch's state changed (like the counters). */
export function subscribePenServiceLifecycle(listener: (event: PenServiceLifecycleEvent) => void): () => void {
  const rt = current();
  rt.lifecycleListeners.add(listener);
  return () => {
    rt.lifecycleListeners.delete(listener);
  };
}

export function penServicesCounters(): Readonly<Record<PenServiceGroup, PenServiceCounters>> {
  const rt = current();
  const out = {} as Record<PenServiceGroup, PenServiceCounters>;
  for (const group of PEN_SERVICE_GROUPS) out[group] = snapshot(rt.groups[group].counters);
  return out;
}

/**
 * The group's current Rust activation, or null when none runs (not launched, fallback, idle, retired, latched). Read only.
 * A caller that awaited after taking a Rust ticket compares it with the ticket's activationId right before dispatching:
 * begin can hand out a ticket whose activation a re-entrant subscriber already retired.
 */
export function penServiceActivation(group: PenServiceGroup): number | null {
  if (!isGroup(group)) return null;
  return slot.__GOAT_PEN_SERVICES_LAUNCH__?.groups[group].activationId ?? null;
}

export function subscribePenServicesCounters(
  listener: (group: PenServiceGroup, counters: PenServiceCounters) => void,
): () => void {
  const rt = current();
  rt.listeners.add(listener);
  return () => {
    rt.listeners.delete(listener);
  };
}

export function resetPenServicesSwitchForTests(): void {
  const rt = slot.__GOAT_PEN_SERVICES_LAUNCH__;
  if (!rt) return;
  for (const group of PEN_SERVICE_GROUPS) clearTimer(rt, rt.groups[group]);
  rt.subscription?.remove();
  delete slot.__GOAT_PEN_SERVICES_LAUNCH__;
}

registerHotShellStoreResetHook(resetPenServicesSwitchForTests);
