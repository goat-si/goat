// The replacement of another computer by this one (GET/POST /api/account/replace-device/*) as an external store: one read
// when a screen subscribes, then polling while the host may still change the answer. Arm and cancel run one after the
// other, because on the host a cancel can overtake an arm that is still waiting and leave the request armed.
import { useSyncExternalStore } from "react";
import { AccountHttpError } from "./cloudAccountApi.ts";
import { subscribeDesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { getCloudAccountHttpBridge } from "./cloudAccountClient.ts";
import {
  armReplaceDevice,
  cancelReplaceDevice,
  fetchReplaceStatus,
  isRouteMissing,
  type ArmReplaceInput,
  type ReplaceStatus,
} from "./cloudAccountRecoveryApi.ts";

export interface DeviceReplacementSnapshot {
  /** false once the host answered that it has no such route. */
  readonly supported: boolean | null;
  readonly status: ReplaceStatus | null;
  readonly busy: "arm" | "cancel" | null;
  /** The last request from here only asked whether the replaced computer may go; the host's status does not say so. */
  readonly checking: boolean;
  /** The last arm or cancel did not reach the host or was refused; its reason. */
  readonly actionError: string | null;
  readonly dismissedKey: string | null;
}

const DISMISSED_STORAGE_KEY = "goat2:replace-device-dismissed";
const MOVING_POLL_MS = 2000;
const RETIRE_CHECK_POLL_MS = 10_000;
const RETRY_MS = 3000;
const MAX_FAILED_READS = 5;

const EMPTY: DeviceReplacementSnapshot = { supported: null, status: null, busy: null, checking: false, actionError: null, dismissedKey: null };

let state: DeviceReplacementSnapshot = EMPTY;
const listeners = new Set<() => void>();
let timer: ReturnType<typeof setTimeout> | null = null;
let failedReads = 0;
/** Moves on with every arm and cancel, so a read begun before one is dropped. */
let actions = 0;
let reads = 0;
let queue: Promise<unknown> = Promise.resolve();
let hostKey: string | null = null;
let stopEndpointWatch: (() => void) | null = null;

function emit(next: DeviceReplacementSnapshot): void {
  state = next;
  for (const listener of [...listeners]) listener();
}

/** The host to ask. Another host than before (the desktop app restarted it, or connected elsewhere) starts from nothing. */
function currentHost(): ReturnType<typeof getCloudAccountHttpBridge> {
  const bridge = getCloudAccountHttpBridge();
  const key = bridge.config ? bridge.config.baseUrl + "\0" + bridge.config.token : hostKey;
  if (key !== hostKey) {
    hostKey = key;
    actions += 1;
    failedReads = 0;
    queue = Promise.resolve();
    emit({ ...EMPTY, dismissedKey: state.dismissedKey });
  }
  return bridge;
}

function storedDismissal(): string | null {
  try {
    return globalThis.localStorage?.getItem(DISMISSED_STORAGE_KEY) ?? null;
  } catch {
    return null;
  }
}

function storeDismissal(key: string | null): void {
  try {
    if (key === null) globalThis.localStorage?.removeItem(DISMISSED_STORAGE_KEY);
    else globalThis.localStorage?.setItem(DISMISSED_STORAGE_KEY, key);
  } catch {
    // Without storage the result shows again after a reload.
  }
}

export function isReplaceRunning(status: ReplaceStatus | null): boolean {
  switch (status?.phase) {
    case "armed":
    case "enrolling_hub":
    case "replicating_copy":
    case "switching_hub":
      return true;
    default:
      return false;
  }
}

/** Names an ended replacement, so closing its card does not hide the next one. */
export function replaceResultKey(status: ReplaceStatus): string {
  return [status.phase, status.targetNodeId, status.replacingNodeId].join("|");
}

/** The phase decides, not "active": the host calls a move inactive after 30 minutes although it still finishes it. */
function nextReadIn(): number | null {
  if (state.supported === false || listeners.size === 0) return null;
  if (failedReads > 0) return failedReads < MAX_FAILED_READS || isReplaceRunning(state.status) ? RETRY_MS : null;
  if (isReplaceRunning(state.status)) return MOVING_POLL_MS;
  const s = state.status;
  const retireMayFollow =
    s?.phase === "completed" && s.replacingNodeId !== null && s.error === null && !s.canRetirePrevious;
  return retireMayFollow ? RETIRE_CHECK_POLL_MS : null;
}

function schedule(): void {
  if (timer !== null) clearTimeout(timer);
  timer = null;
  const delay = nextReadIn();
  if (delay === null) return;
  timer = setTimeout(() => {
    timer = null;
    void refreshDeviceReplacement();
  }, delay);
}

/** Reads the status now. null: this read brought no answer that counts. */
export async function refreshDeviceReplacement(): Promise<ReplaceStatus | null> {
  const { config, fetchImpl } = currentHost();
  if (!config) return null;
  const [read, action] = [++reads, actions];
  try {
    const status = await fetchReplaceStatus(config, fetchImpl);
    if (read !== reads || action !== actions) return null;
    failedReads = 0;
    emit({ ...state, supported: true, status });
    schedule();
    return status;
  } catch (err) {
    if (read !== reads || action !== actions) return null;
    if (isRouteMissing(err)) emit({ ...state, supported: false, status: null });
    // Only a host that is still starting is worth asking again.
    else if (err instanceof AccountHttpError && err.status < 500) failedReads = MAX_FAILED_READS;
    else failedReads += 1;
  }
  schedule();
  return null;
}

function act(kind: "arm" | "cancel", send: () => Promise<ReplaceStatus>, checking = false): Promise<boolean> {
  currentHost();
  const host = hostKey;
  // An answer of the host that was asked says nothing about another one connected since.
  const sameHost = () => {
    currentHost();
    return hostKey === host;
  };
  actions += 1;
  emit({ ...state, busy: kind, actionError: null });
  const run = queue.then(async () => {
    if (!sameHost()) return false;
    try {
      const status = await send();
      if (!sameHost()) return false;
      failedReads = 0;
      emit({ ...state, supported: true, status, checking });
      return true;
    } catch (err) {
      if (!sameHost()) return false;
      if (isRouteMissing(err)) emit({ ...state, supported: false, status: null });
      else emit({ ...state, actionError: err instanceof Error ? err.message : String(err) });
      return false;
    }
  });
  const mine = run.finally(() => {
    if (!sameHost()) return;
    actions += 1;
    if (queue === mine) {
      emit({ ...state, busy: null });
      schedule();
    }
  });
  queue = mine;
  return mine;
}

/** Asks the host to make this computer take another one's place. Answers whether the host saved it. */
export function armDeviceReplacement(input: ArmReplaceInput): Promise<boolean> {
  storeDismissal(null);
  emit({ ...state, dismissedKey: null });
  return act("arm", async () => {
    const { config, fetchImpl } = currentHost();
    if (!config) throw new Error("No answer from the host yet.");
    return armReplaceDevice(config, input, fetchImpl);
  }, !input.preferMakeHub);
}

/**
 * Asks the host whether the computer this one replaced may go. It never moves the Hub. The host looks at the chat channels
 * only while the Hub is here, so where the Hub is gets read afresh first.
 */
export async function checkReplacedComputer(nodeId: string): Promise<void> {
  if (state.busy !== null) return;
  emit({ ...state, busy: "arm", actionError: null });
  const latest = await refreshDeviceReplacement();
  if (latest !== null && latest.currentHubNodeId !== null && latest.currentHubNodeId === latest.targetNodeId) {
    await armDeviceReplacement({ preferMakeHub: false, replacingNodeId: nodeId, expectedPreviousHubNodeId: nodeId });
    return;
  }
  emit({ ...state, busy: null, actionError: latest === null ? "No answer from the host yet." : null });
}

export function cancelDeviceReplacement(): Promise<boolean> {
  return act("cancel", async () => {
    const { config, fetchImpl } = currentHost();
    if (!config) throw new Error("No answer from the host yet.");
    return cancelReplaceDevice(config, fetchImpl);
  });
}

/**
 * Makes sure no replacement runs any more, for a step that must not carry it along (leaving the join, a fleet reset).
 * false: the host may still hold one.
 */
export async function withdrawDeviceReplacement(): Promise<boolean> {
  currentHost();
  if (state.supported === false) return true;
  if (state.busy === null && state.status !== null && !isReplaceRunning(state.status)) return true;
  return (await cancelDeviceReplacement()) || getSnapshot().supported === false;
}

export function dismissDeviceReplacement(): void {
  if (state.status === null) return;
  const key = replaceResultKey(state.status);
  storeDismissal(key);
  emit({ ...state, dismissedKey: key });
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (listeners.size === 1) {
    failedReads = 0;
    state = { ...state, dismissedKey: storedDismissal() };
    stopEndpointWatch = subscribeDesktopHostEndpoint(() => void refreshDeviceReplacement());
    void refreshDeviceReplacement();
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size > 0) return;
    stopEndpointWatch?.();
    stopEndpointWatch = null;
    schedule();
  };
}

const getSnapshot = (): DeviceReplacementSnapshot => state;

export function useDeviceReplacement(): DeviceReplacementSnapshot {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
