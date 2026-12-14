import { defaultHotShellKvStore } from "../persistence/hot-shell-store";

const key = (id: string) => "resume-retired:" + JSON.stringify(id);
const epochs = new Map<string, number>();
export const resumeEpoch = (id: string) => epochs.get(id) ?? 0;
const checked = new Set<string>();
const pending = new Map<string, Promise<void>>();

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
  const task = (pending.get(id) ?? Promise.resolve()).catch(() => undefined).then(clear);
  pending.set(id, task);
  defaultHotShellKvStore.setStringSync(key(id), "1");
  return task.then(() => {
    if (pending.get(id) !== task) return;
    defaultHotShellKvStore.deleteKeySync(key(id));
    pending.delete(id);
  });
}
