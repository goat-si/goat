import { useEffect, useSyncExternalStore } from "react";
import { Alert } from "react-native";
import { useAtomValue } from "@effect/atom-react";
import type { Goat2MemoryClient } from "../../connection/goat2RuntimeBridge";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import { useGT } from "../../i18n/I18nProvider";
import { environmentSession } from "../../state/session";
import { claimMemoryUndo, clearQueuedMemoryUndo, failQueuedMemoryUndo, forgetQueuedMemoryUndo, memoryUndoHasScreen, memoryUndoSnapshot, readQueuedMemoryUndo, releaseMemoryUndo, subscribeMemoryUndo, takeInterruptedMemoryUndo, type QueuedUndo } from "./memoryUndoQueue";

export function InterruptedMemoryUndoNotice() {
  const gt = useGT();
  const { queued, hasScreen } = useSyncExternalStore(subscribeMemoryUndo, memoryUndoSnapshot, memoryUndoSnapshot);
  // oxlint-disable-next-line goat/react-effect-budget -- Consume the previous process's metadata once at launch.
  useEffect(() => {
    void takeInterruptedMemoryUndo().then((notice) => {
      if (notice) Alert.alert(gt("Memory restore interrupted"), gt("GOAT closed before the restore of {name} was confirmed. Check {machine} and remove it again if needed.", { name: notice.name, machine: notice.machine }));
    }).catch(() => {
      Alert.alert(gt("Memory restore notice unavailable"), gt("Could not read the interrupted restore notice. Restart GOAT to try again."));
    });
  }, [gt]);
  return queued && !queued.failed && !hasScreen ? <BackgroundMemoryUndo entry={queued} /> : null;
}

function BackgroundMemoryUndo({ entry }: { readonly entry: QueuedUndo }) {
  const gt = useGT();
  const session = useAtomValue(environmentSession.preparedConnectionValueAtom(entry.environmentId));
  const rpc = useAtomValue(environmentSession.transportSessionValueAtom(entry.environmentId));
  const client = Option.isSome(session) && session.value.target?._tag === "Goat2PenConnectionTarget" && Option.isSome(rpc)
    ? rpc.value.client as unknown as Goat2MemoryClient : null;
  // oxlint-disable-next-line goat/react-effect-budget -- Continue the queued operation while settings is not mounted.
  useEffect(() => {
    if (!client) return;
    let active = true;
    const abort = new AbortController();
    void runBackgroundUndo(client, entry, gt, abort.signal, () => active);
    return () => { active = false; abort.abort(); };
  }, [client, entry, gt]);
  return null;
}

async function runBackgroundUndo(client: Goat2MemoryClient, entry: QueuedUndo, gt: ReturnType<typeof useGT>, signal: AbortSignal, isActive: () => boolean) {
  try {
    // The memory client (and its wire codecs) loads only when a queued restore runs in the background.
    const { undoGoat2MemoryRemove, watchGoat2MemorySnapshots } = await import("./Goat2Memory");
    const snapshot = await Effect.runPromise(watchGoat2MemorySnapshots(client, entry.machine).pipe(Stream.runHead), { signal });
    if (!isActive() || Option.isNone(snapshot) || readQueuedMemoryUndo() !== entry || memoryUndoHasScreen(entry.environmentId) || !claimMemoryUndo()) return;
    try {
      if (snapshot.value.deviceId !== entry.deviceId) { await clearQueuedMemoryUndo(); return; }
      const result = await undoGoat2MemoryRemove(client, entry.path, entry.content);
      try { await clearQueuedMemoryUndo(); }
      catch {
        forgetQueuedMemoryUndo();
        Alert.alert(gt("Memory restore notice unavailable"), gt("The restore finished, but its saved notice could not be cleared. Restarting GOAT may show an outdated notice."));
        return;
      }
      const name = entry.path.split("/").at(-1) ?? entry.path;
      Alert.alert(gt("Memory"), result === "conflict" ? gt("A file with that name exists again; nothing was overwritten.") : gt("Restored {name}", { name }));
    } catch {
      failQueuedMemoryUndo();
      Alert.alert(gt("Memory restore interrupted"), gt("Could not restore the file. Open Memory settings to try again."));
    } finally { releaseMemoryUndo(); }
  } catch {
    if (isActive() && !signal.aborted) {
      failQueuedMemoryUndo();
      Alert.alert(gt("Memory restore interrupted"), gt("Could not restore the file. Open Memory settings to try again."));
    }
  }
}
