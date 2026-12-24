// Denials that can still be taken back: each is offered for ten seconds, and the time stands still while the person holds
// it (pointer or focus on its bar). Kept outside the dock, whose request cards come and go meanwhile.
import { useSyncExternalStore } from "react";
import { AccountHttpError } from "../auth/cloudAccountApi.ts";
import { getCloudAccountHttpBridge } from "../auth/cloudAccountClient.ts";
import { clearDeniedJoin, fetchDeniedJoins, sameDeniedComputer } from "../auth/cloudAccountRecoveryApi.ts";

export const UNDO_MS = 10_000;
const UNDONE_MS = 5_000;

export interface DeniedComputer {
  readonly id: string;
  readonly fingerprint: string;
  readonly name: string;
}

export interface DeniedUndo {
  readonly computer: DeniedComputer;
  /** How long the denial lasts from now; null when the host did not say. */
  readonly blockedForMs: number | null;
  readonly state: "offered" | "clearing" | "undone" | "failed";
}

const NONE: ReadonlyArray<DeniedUndo> = [];
let undos: ReadonlyArray<DeniedUndo> = NONE;
const listeners = new Set<() => void>();
const timers = new Map<string, ReturnType<typeof setTimeout>>();

function emit(next: ReadonlyArray<DeniedUndo>): void {
  undos = next.length === 0 ? NONE : next;
  for (const listener of [...listeners]) listener();
}

/** Stops the countdown of one bar. */
export function holdJoinUndo(id: string): void {
  clearTimeout(timers.get(id));
  timers.delete(id);
}

export function closeJoinUndo(id: string): void {
  holdJoinUndo(id);
  emit(undos.filter((undo) => undo.computer.id !== id));
}

/** Starts the countdown again. A failed Undo has none: the person has to read where to go on. */
export function releaseJoinUndo(id: string): void {
  holdJoinUndo(id);
  const state = undos.find((undo) => undo.computer.id === id)?.state;
  const lifetime = state === "offered" ? UNDO_MS : state === "undone" ? UNDONE_MS : null;
  if (lifetime !== null) timers.set(id, setTimeout(() => closeJoinUndo(id), lifetime));
}

function setState(id: string, state: DeniedUndo["state"]): void {
  emit(undos.map((undo) => (undo.computer.id === id ? { ...undo, state } : undo)));
  releaseJoinUndo(id);
}

/**
 * How long this computer blocks the one just denied. undefined: it cannot be taken back here (an older host or Pen does
 * not list it). null: the host was asked and did not answer, so Undo is offered without a time.
 */
async function blockedFor(computer: DeniedComputer): Promise<number | null | undefined> {
  const { config, fetchImpl } = getCloudAccountHttpBridge();
  if (!config) return undefined;
  try {
    const entry = (await fetchDeniedJoins(config, fetchImpl)).find((denied) => sameDeniedComputer(denied, computer));
    return entry ? entry.deniedUntilMs - Date.now() : undefined;
  } catch (err) {
    return err instanceof AccountHttpError && err.status < 500 ? undefined : null;
  }
}

export async function offerJoinUndo(computer: DeniedComputer): Promise<void> {
  const blockedForMs = await blockedFor(computer);
  if (blockedForMs === undefined || listeners.size === 0) return;
  emit([...undos.filter((undo) => undo.computer.id !== computer.id), { computer, blockedForMs, state: "offered" }]);
  releaseJoinUndo(computer.id);
}

export async function undoJoinDenial(computer: DeniedComputer): Promise<void> {
  const { config, fetchImpl } = getCloudAccountHttpBridge();
  setState(computer.id, "clearing");
  const cleared =
    config !== null &&
    (await clearDeniedJoin(config, computer, fetchImpl).then(
      () => true,
      () => false,
    ));
  setState(computer.id, cleared ? "undone" : "failed");
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    if (listeners.size > 0) return;
    for (const id of [...timers.keys()]) holdJoinUndo(id);
    undos = NONE;
  };
}

const getSnapshot = (): ReadonlyArray<DeniedUndo> => undos;

export function useJoinUndos(): ReadonlyArray<DeniedUndo> {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
