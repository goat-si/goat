import type { EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import {
  defaultHotShellKvStore,
  registerHotShellBackendInstalledHook,
  registerHotShellStoreResetHook,
} from "../persistence/hot-shell-store";

const key = (id: string) => "resume-retired:" + JSON.stringify(id);
const epochs = new Map<string, number>();
export const resumeEpoch = (id: string) => epochs.get(id) ?? 0;
const checked = new Set<string>();
const pending = new Map<string, Promise<void>>();

registerHotShellBackendInstalledHook(() => {
  checked.clear();
});
registerHotShellStoreResetHook(() => {
  checked.clear();
});

const writes = new Map<string, Set<Promise<void>>>();

/** Capture the owner before scheduling. Finish admitted writes before deleting their rows. */
export function ownedCacheWrite<A extends readonly unknown[], E>(
  save: (id: EnvironmentId, ...args: A) => Effect.Effect<void, E>,
) {
  return (id: EnvironmentId, ...args: A) => {
    const owner = resumeEpoch(id);
    return Effect.suspend(() => {
      if (resumeCacheBlocked(id) || resumeEpoch(id) !== owner) return Effect.void;
      const done = Promise.withResolvers<void>();
      const active = writes.get(id) ?? new Set<Promise<void>>();
      writes.set(id, active);
      active.add(done.promise);
      return save(id, ...args).pipe(Effect.ensuring(Effect.sync(() => {
        active.delete(done.promise);
        if (!active.size) writes.delete(id);
        done.resolve();
      })));
    }).pipe(Effect.uninterruptible);
  };
}

/** A failed or interrupted purge keeps the old baseline inaccessible on the next launch. */
export function resumeCacheBlocked(id: string) {
  if (pending.has(id)) return true;
  if (checked.has(id)) return false;
  try {
    if (defaultHotShellKvStore.getStringSync(key(id)) !== null) return true;
    checked.add(id);
    return false;
  } catch {
    return true;
  }
}

export async function retireResumeCache(id: string, clear: () => Promise<void>) {
  epochs.set(id, resumeEpoch(id) + 1);
  const task = Promise.all([
    pending.get(id)?.catch(() => undefined),
    ...(writes.get(id) ?? []),
  ]).then(clear);
  pending.set(id, task);
  defaultHotShellKvStore.setStringSync(key(id), "1");
  return task.then(() => {
    if (pending.get(id) !== task) return;
    defaultHotShellKvStore.deleteKeySync(key(id));
    pending.delete(id);
  });
}
