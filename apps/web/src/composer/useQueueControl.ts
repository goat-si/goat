// Shared queue CAS + Hold/Resume and 65% pre-compaction context fork helpers (0 useEffect).
import { useState } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import {
  buildHoldQueueCommand,
  buildListQueuedCommand,
  isQueueRevisionMismatch,
  withExpectedQueueRevision,
} from "@goat2/client/queue-rpc";
import { buildPreCompactForkCommand } from "@goat2/client/pre-compaction";
import type { HostClient } from "../host/client.ts";
import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import "../i18n/groups/composerView.ts";
import { webT } from "../i18n/index.ts";

type Command = Parameters<HostClient["command"]>[0];
type Result = Awaited<ReturnType<HostClient["command"]>>;

const CAS_QUEUE_COMMANDS = new Set([
  "edit_queued",
  "cancel_queued",
  "reorder_queued",
  "resume_queue",
  "hold_queue",
]);

export function useQueueCasControl(params: {
  readonly run: (command: Command) => Promise<Result>;
  readonly threadId: string | null;
  readonly machine?: MachineRef | undefined;
  readonly cardQueueRevision?: number | undefined;
}) {
  const { run, threadId, machine, cardQueueRevision } = params;
  const [resynced, setResynced] = useState<{
    readonly threadId: string;
    readonly revision: number;
    readonly held: boolean;
  } | null>(null);
  const [conflictNotice, setConflictNotice] = useState<{
    readonly threadId: string;
    readonly currentRevision: number;
  } | null>(null);
  const [holdingBusy, setHoldingBusy] = useState(false);

  const useResynced =
    threadId !== null &&
    resynced?.threadId === threadId &&
    (cardQueueRevision === undefined || resynced.revision > cardQueueRevision);

  const effectiveRevision = useResynced ? resynced.revision : cardQueueRevision;

  const activeConflict =
    threadId !== null && conflictNotice?.threadId === threadId ? conflictNotice : null;

  const syncFromResult = (tid: string, result: Result) => {
    const snap = result.ok ? result.value?.queueState : undefined;
    if (snap) {
      setResynced({ threadId: tid, revision: snap.queueRevision, held: snap.held });
    }
  };

  const runWithCas = async (command: Command): Promise<Result> => {
    const payload =
      CAS_QUEUE_COMMANDS.has(command.type) && effectiveRevision !== undefined
        ? (withExpectedQueueRevision(
            command as Record<string, unknown>,
            effectiveRevision,
          ) as Command)
        : command;
    const result = await run(payload);
    if (threadId === null) return result;
    if (result.ok) {
      syncFromResult(threadId, result);
      setConflictNotice(null);
      return result;
    }
    const mismatch = isQueueRevisionMismatch(result.error);
    if (mismatch) {
      setConflictNotice({ threadId, currentRevision: mismatch.currentQueueRevision });
      const refreshed = await run(buildListQueuedCommand({ threadId, machine }));
      const snap = refreshed.ok ? refreshed.value?.queueState : undefined;
      if (snap) {
        setResynced({ threadId, revision: snap.queueRevision, held: snap.held });
      } else {
        setResynced((prev) => ({
          threadId,
          revision: mismatch.currentQueueRevision,
          held: prev?.threadId === threadId ? prev.held : false,
        }));
      }
    }
    return result;
  };

  const toggleHold = async (nextHeld: boolean): Promise<Result | null> => {
    if (threadId === null || holdingBusy) return null;
    setHoldingBusy(true);
    return runWithCas(
      buildHoldQueueCommand({
        threadId,
        held: nextHeld,
        expectedQueueRevision: effectiveRevision,
        machine,
      }),
    ).finally(() => setHoldingBusy(false));
  };

  return {
    effectiveRevision,
    resyncedHeld: useResynced ? resynced.held : undefined,
    conflictRevision: activeConflict?.currentRevision ?? null,
    clearConflict: () => setConflictNotice(null),
    holdingBusy,
    runWithCas,
    toggleHold,
  };
}

export function usePreCompactForkControl(params: {
  readonly card: ThreadCard | null;
  readonly run: (command: Command) => Promise<Result>;
  readonly onOpenThread?: ((key: string) => void) | undefined;
  readonly disabled?: boolean | undefined;
}) {
  const { card, run, onOpenThread, disabled = false } = params;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const onPreCompactFork =
    card && !disabled
      ? () => {
          if (busy) return;
          setBusy(true);
          setError(null);
          void run(
            buildPreCompactForkCommand({
              threadId: card.id,
              machine: card.machine,
            }),
          )
            .then((result) => {
              if (!result.ok) {
                setError(result.error?.message ?? webT("composerView.preCompactForkFailed"));
                return;
              }
              const forkId = result.value?.preCompactFork?.threadId ?? result.value?.threadId;
              if (forkId && onOpenThread) {
                onOpenThread(threadKey(forkId, card.machine));
              }
            })
            .finally(() => setBusy(false));
        }
      : undefined;

  return {
    onPreCompactFork,
    preCompactForkBusy: busy,
    preCompactForkError: error,
  };
}
