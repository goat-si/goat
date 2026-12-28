import { useEffect, useState, useSyncExternalStore } from "react";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import type { V1ComposerRunStopBannerInput as ComposerRunStopBannerInput } from "../surfaces.ts";
import "../i18n/groups/threadView.ts";
import { webT } from "../i18n/index.ts";

// GOAT 1 refs:
// - apps/web/src/components/chat/useComposerStopState.ts:3-31 (10s timeout -> timedOut/unresponsive)
// - apps/web/src/components/chat/ComposerPrimaryActions.tsx:134-188 ("Stopping…" disabled guard against double-click)
// - packages/client-runtime/src/state/threadExecution.ts:703-752 (presentRunStop)
const STOP_UNRESPONSIVE_MS = 10_000;

export type RunStopProviderDriver =
  | string
  | { readonly acpRegistry: { readonly agentId: string } };

function normalizeRunStopDriver(driver: RunStopProviderDriver | null | undefined): string | null {
  if (typeof driver === "string") return driver;
  if (driver && typeof driver === "object" && "acpRegistry" in driver) {
    return "acpRegistry";
  }
  return null;
}

export interface RunStopCapabilityInput {
  readonly driver?: RunStopProviderDriver | null | undefined;
  readonly isCloudTask?: boolean | undefined;
  readonly sessionOwnsProcess?: boolean | null | undefined;
  readonly providerEntry?: Pick<ServerProviderEntry, "driver" | "capabilities"> | null | undefined;
}

/**
 * Capability-driven Force stop availability matching Mobile's
 * `crates/goat2-client-core/src/thread_control/turn_state.rs::force_stop_supported`
 * and `@goat2/client`'s `presentRunStop`.
 * Cloud tasks are stopped only by their vendor; OpenCode may run on an external
 * server GOAT did not start, so it requires `ownsProcess === true`.
 */
export function resolveRunStopCapabilities(input: RunStopCapabilityInput): {
  readonly cloud: boolean;
  readonly forceStopSupported: boolean;
} {
  const driver = normalizeRunStopDriver(input.driver ?? input.providerEntry?.driver ?? null);
  const cloud =
    input.isCloudTask === true ||
    input.providerEntry?.capabilities?.sessions?.executionLocation === "cloud" ||
    driver === "devinCloud" ||
    driver === "claudeCloud";
  const ownsProcess =
    input.sessionOwnsProcess ?? input.providerEntry?.capabilities?.sessions?.ownsProcess ?? null;
  const isOpenCode = driver === "opencode" || driver === "opencode2";
  return {
    cloud,
    forceStopSupported: !cloud && (!isOpenCode || ownsProcess === true),
  };
}

export function deriveHostRunStop(input: {
  readonly card: Pick<ThreadCard, "runStop" | "engineRef"> | null | undefined;
  readonly activeRunId: string | null;
  readonly running: boolean;
  readonly fenced: boolean;
  readonly providerDriver?: RunStopProviderDriver | null | undefined;
  readonly providerEntry?: Pick<ServerProviderEntry, "driver" | "capabilities"> | null | undefined;
  readonly isCloudTask?: boolean | undefined;
  readonly sessionOwnsProcess?: boolean | null | undefined;
}): ComposerRunStopBannerInput | null {
  const stop = input.card?.runStop;
  if (input.fenced || !stop) return null;
  const activeMatch = input.running && input.activeRunId !== null && stop.runId === input.activeRunId;
  const backgroundUnresponsive = stop.background && stop.unresponsiveAt !== undefined;
  if (!activeMatch && !backgroundUnresponsive) return null;
  const caps = resolveRunStopCapabilities({
    driver: input.providerDriver ?? input.card?.engineRef?.driver ?? null,
    providerEntry: input.providerEntry,
    isCloudTask: input.isCloudTask,
    sessionOwnsProcess: input.sessionOwnsProcess,
  });
  return {
    state: stop.unresponsiveAt !== undefined ? "unresponsive" : "stopping",
    runId: stop.runId,
    requestedAt: stop.requestedAt,
    background: stop.background,
    cloud: caps.cloud,
    forceStopSupported: caps.forceStopSupported,
  };
}

export interface PendingComposerStop {
  readonly token: number;
  readonly threadId: string;
  readonly runId: string;
  readonly requestedAt: string;
}

interface InFlightComposerStop {
  readonly token: number;
  readonly runId: string | null;
}

let nextStopToken = 1;
function takeStopToken(): number {
  const token = nextStopToken;
  nextStopToken = token + 1;
  return token;
}
const pendingStopsByThreadKey = new Map<string, PendingComposerStop>();
const inFlightStopsByThreadKey = new Map<string, InFlightComposerStop>();
const listeners = new Set<() => void>();

function notifyListeners() {
  for (const cb of listeners) cb();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function isInFlightMatch(
  entry: InFlightComposerStop | null | undefined,
  running: boolean,
  fenced: boolean,
  activeRunId: string | null,
): boolean {
  if (!entry || !running || fenced) return false;
  return entry.runId === activeRunId;
}

export function clearPendingComposerStop(threadKey: string): void {
  const removedStop = pendingStopsByThreadKey.delete(threadKey);
  const removedInFlight = inFlightStopsByThreadKey.delete(threadKey);
  if (removedStop || removedInFlight) notifyListeners();
}

export function clearComposerStopStateForTests(): void {
  pendingStopsByThreadKey.clear();
  inFlightStopsByThreadKey.clear();
  notifyListeners();
}

export function usePersistentComposerStop(input: {
  readonly threadKey: string | null;
  readonly rawThreadId: string | null;
  readonly activeRunId: string | null;
  readonly running: boolean;
  readonly fenced: boolean;
  readonly providerDriver?: RunStopProviderDriver | null | undefined;
  readonly providerEntry?: Pick<ServerProviderEntry, "driver" | "capabilities"> | null | undefined;
  readonly isCloudTask?: boolean | undefined;
  readonly sessionOwnsProcess?: boolean | null | undefined;
  readonly onStop: () => Promise<{ readonly ok: boolean }>;
}): {
  readonly runStop: ComposerRunStopBannerInput | null;
  readonly isStopping: boolean;
  readonly requestStop: () => void;
} {
  const key = input.threadKey;
  const record = useSyncExternalStore(
    subscribe,
    () => (key ? (pendingStopsByThreadKey.get(key) ?? null) : null),
    () => null,
  );
  const inFlightEntry = useSyncExternalStore(
    subscribe,
    () => (key ? (inFlightStopsByThreadKey.get(key) ?? null) : null),
    () => null,
  );
  const [, setClockTick] = useState(0);

  const isValidRecord =
    record !== null &&
    input.running &&
    !input.fenced &&
    input.activeRunId !== null &&
    record.runId === input.activeRunId;
  const activeRecord = isValidRecord ? record : null;
  const inFlight = isInFlightMatch(inFlightEntry, input.running, input.fenced, input.activeRunId);

  const requestedMs = activeRecord ? Date.parse(activeRecord.requestedAt) : Number.NaN;
  const elapsedMs = Number.isFinite(requestedMs) ? Date.now() - requestedMs : 0;
  const timedOut = activeRecord !== null && Number.isFinite(requestedMs) && elapsedMs >= STOP_UNRESPONSIVE_MS;
  const stopCapabilities = resolveRunStopCapabilities({
    driver: input.providerDriver,
    providerEntry: input.providerEntry,
    isCloudTask: input.isCloudTask,
    sessionOwnsProcess: input.sessionOwnsProcess,
  });
  const runStop: ComposerRunStopBannerInput | null = activeRecord
    ? {
        state: timedOut ? "unresponsive" : "stopping",
        runId: activeRecord.runId,
        requestedAt: activeRecord.requestedAt,
        background: false,
        cloud: stopCapabilities.cloud,
        forceStopSupported: stopCapabilities.forceStopSupported,
      }
    : null;

  const isStopping =
    input.running &&
    !input.fenced &&
    !timedOut &&
    (inFlight || activeRecord !== null);

  // ratchet-allow react-effect-hooks -- synchronizes module-level persisted stop map and 10s unresponsive timer with cleanup on unmount/change.
  useEffect(() => {
    if (!key) return;
    let changed = false;
    const current = pendingStopsByThreadKey.get(key);
    if (
      current &&
      (!input.running || input.fenced || input.activeRunId === null || current.runId !== input.activeRunId)
    ) {
      pendingStopsByThreadKey.delete(key);
      changed = true;
    }
    const currentInFlight = inFlightStopsByThreadKey.get(key);
    if (currentInFlight && !isInFlightMatch(currentInFlight, input.running, input.fenced, input.activeRunId)) {
      inFlightStopsByThreadKey.delete(key);
      changed = true;
    }
    if (changed) notifyListeners();
    const active = pendingStopsByThreadKey.get(key);
    if (!active) return;
    const startMs = Date.parse(active.requestedAt);
    const remaining = Number.isFinite(startMs)
      ? Math.max(0, STOP_UNRESPONSIVE_MS - (Date.now() - startMs))
      : STOP_UNRESPONSIVE_MS;
    if (remaining <= 0) return;
    const timer = window.setTimeout(() => {
      setClockTick((n) => n + 1);
    }, remaining);
    return () => window.clearTimeout(timer);
  }, [key, input.running, input.fenced, input.activeRunId, record?.token, inFlightEntry?.token]);

  const requestStop = () => {
    if (!key || !input.rawThreadId || !input.running || input.fenced) return;
    const existing = pendingStopsByThreadKey.get(key);
    const existingMatchesRun = existing !== undefined && input.activeRunId !== null && existing.runId === input.activeRunId;
    const existingElapsed = existingMatchesRun ? Date.now() - Date.parse(existing.requestedAt) : Number.NaN;
    const existingTimedOut = existingMatchesRun && Number.isFinite(existingElapsed) && existingElapsed >= STOP_UNRESPONSIVE_MS;
    if (existingMatchesRun && !existingTimedOut) return;
    if (
      !existingTimedOut &&
      isInFlightMatch(inFlightStopsByThreadKey.get(key), input.running, input.fenced, input.activeRunId)
    ) {
      return;
    }
    const token = takeStopToken();
    inFlightStopsByThreadKey.set(key, { token, runId: input.activeRunId });
    if (input.activeRunId !== null) {
      pendingStopsByThreadKey.set(key, {
        token,
        threadId: input.rawThreadId,
        runId: input.activeRunId,
        requestedAt: new Date().toISOString(),
      });
    }
    notifyListeners();
    const settle = (ok: boolean) => {
      let changed = false;
      if (inFlightStopsByThreadKey.get(key)?.token === token) {
        inFlightStopsByThreadKey.delete(key);
        changed = true;
      }
      if (!ok && pendingStopsByThreadKey.get(key)?.token === token) {
        pendingStopsByThreadKey.delete(key);
        changed = true;
      }
      if (changed) notifyListeners();
    };
    void input.onStop().then(
      (res) => settle(res.ok),
      () => settle(false),
    );
  };

  return { runStop, isStopping, requestStop };
}

export function composerStopButtonProps(
  stop: { readonly isStopping: boolean; readonly requestStop: () => void },
  extra: Record<string, string | number | boolean | undefined> = {},
) {
  const disabled = stop.isStopping;
  const invoke = () => {
    if (!disabled) stop.requestStop();
  };
  return {
    role: "button" as const,
    tabIndex: disabled ? -1 : 0,
    "aria-label": disabled ? webT("threadView.stopping") : webT("threadView.stop"),
    "aria-disabled": disabled ? true : undefined,
    "data-disabled": disabled ? "true" : undefined,
    className: disabled ? "opacity-50 cursor-not-allowed pointer-events-none" : "cursor-pointer",
    onClick: invoke,
    onKeyDown: (e: {
      readonly key: string;
      readonly keyCode?: number;
      readonly nativeEvent?: { readonly isComposing?: boolean };
      preventDefault: () => void;
    }) => {
      if (disabled || e.nativeEvent?.isComposing || e.keyCode === 229) return;
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        invoke();
      }
    },
    ...extra,
  };
}
