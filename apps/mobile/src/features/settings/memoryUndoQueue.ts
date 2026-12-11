import type { EnvironmentId } from "@goat2/contracts";
import { secureStore } from "../../persistence/namespaced-secure-store";

export const MEMORY_UNDO_KEY = "memory-undo-queue";
export type QueuedUndo = { environmentId: EnvironmentId; path: string; content: string; deviceId: string; machine: string; failed?: boolean };
type UndoNotice = { name: string; deviceId: string; machine: string };
let queued: QueuedUndo | null = null;
let operation: Promise<void> = Promise.resolve();
const screens = new Map<EnvironmentId, number>();
let claimed = false;
let snapshot: { queued: QueuedUndo | null; hasScreen: boolean } = { queued: null, hasScreen: false };
const listeners = new Set<() => void>();
function changed() { snapshot = { queued, hasScreen: queued ? (screens.get(queued.environmentId) ?? 0) > 0 : false }; listeners.forEach((listener) => listener()); }
export function subscribeMemoryUndo(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; }
export function memoryUndoSnapshot() { return snapshot; }
export function memoryUndoHasScreen(environmentId: EnvironmentId) { return (screens.get(environmentId) ?? 0) > 0; }
export function enterMemoryUndoScreen(environmentId: EnvironmentId) { screens.set(environmentId, (screens.get(environmentId) ?? 0) + 1); changed(); return () => { const remaining = (screens.get(environmentId) ?? 1) - 1; if (remaining) screens.set(environmentId, remaining); else screens.delete(environmentId); changed(); }; }
export function claimMemoryUndo() { if (claimed) return false; claimed = true; return true; }
export function releaseMemoryUndo() { claimed = false; changed(); }


function serialize(action: () => Promise<void>): Promise<void> {
  const next = operation.then(action, action);
  operation = next.catch(() => {});
  return next;
}

export function readQueuedMemoryUndo() { return queued; }
export function failQueuedMemoryUndo() { if (queued) { queued = { ...queued, failed: true }; changed(); } }
export function forgetQueuedMemoryUndo() { queued = null; changed(); }
export async function queueMemoryUndo(value: QueuedUndo) {
  const name = value.path.split("/").at(-1) ?? value.path;
  await serialize(async () => {
    if (queued && (queued.environmentId !== value.environmentId || queued.deviceId !== value.deviceId || queued.path !== value.path)) throw new Error("A restore is already queued");
    await secureStore.setItem(MEMORY_UNDO_KEY, JSON.stringify({ name, machine: value.machine, deviceId: value.deviceId }));
    queued = value;
    changed();
  });
}
export async function clearQueuedMemoryUndo() {
  await serialize(async () => {
    await secureStore.removeItem(MEMORY_UNDO_KEY);
    queued = null;
    changed();
  });
}
export async function takeInterruptedMemoryUndo(): Promise<UndoNotice | null> {
  let result: UndoNotice | null = null;
  await serialize(async () => {
    if (queued) return;
    const raw = await secureStore.getItem(MEMORY_UNDO_KEY);
    if (!raw) return;
    const value: unknown = JSON.parse(raw);
    if (typeof value !== "object" || !value || !("name" in value) || !("machine" in value) || !("deviceId" in value) || typeof value.name !== "string" || typeof value.machine !== "string" || typeof value.deviceId !== "string") throw new Error("Invalid memory undo notice");
    await secureStore.removeItem(MEMORY_UNDO_KEY);
    result = { name: value.name, machine: value.machine, deviceId: value.deviceId };
  });
  return result;
}
