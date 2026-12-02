import { useEffect, useState } from "react";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import type { DiffList } from "../../../../host/wire.ts";
import type { TurnDiffSummary } from "../../../types.ts";

/** A turn-specific list is authoritative; never use the host's fallback for another run. */
export function turnDiffFromHost(summary: TurnDiffSummary, list: DiffList): TurnDiffSummary {
  if (list.state !== "ready" || list.scope !== "turn" || list.runId !== summary.runId) return summary;
  const previous = new Map(summary.files.map((file) => [file.path, file]));
  const files = list.files.map((file) => {
    const old = previous.get(file.path);
    // The host's numstat wire currently represents binary '-' as zero. A 0/0 without
    // known source counts is ambiguous, except for a pure rename.
    const unknown = file.additions === 0 && file.deletions === 0 && file.changeType !== "rename-pure" &&
      (old?.additions === undefined || old.deletions === undefined);
    return { path: file.path, kind: file.changeType ?? "modified", additions: unknown ? undefined : file.additions, deletions: unknown ? undefined : file.deletions };
  });
  const complete = files.every((file) => file.additions !== undefined && file.deletions !== undefined);
  return { ...summary, files, filesTotal: { count: list.totals.count, additions: complete ? list.totals.additions : undefined, deletions: complete ? list.totals.deletions : undefined } };
}

export function useTurnDiffFromHost(turnSummary: TurnDiffSummary, threadId: string | undefined): TurnDiffSummary {
  const client = useOptionalHostClient();
  const [hostDiff, setHostDiff] = useState<DiffList | null>(null);
  // ratchet-allow react-effect-hooks -- read this completed turn's authoritative file list and retry a pending checkpoint
  useEffect(() => {
    setHostDiff(null);
    if (!client || !threadId) return;
    let live = true;
    let pending = false;
    let settled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const read = () => {
      if (!live || pending || settled || client.getSnapshot().connection !== "open") return;
      if (timer) { clearTimeout(timer); timer = undefined; }
      pending = true;
      void client.vcsDiff({ threadId, scope: "turn", runId: turnSummary.runId, ignoreWhitespace: false }).then((list) => {
        pending = false;
        if (!live) return;
        if (list.state === "waiting_for_checkpoint") timer = setTimeout(read, 2000);
        else { settled = true; setHostDiff(list); }
      }, (error: unknown) => {
        pending = false;
        if (live) { settled = true; console.error("Could not load turn diff:", error); }
      });
    };
    read();
    let connection = client.getSnapshot().connection;
    const unsubscribe = client.subscribe(() => {
      const next = client.getSnapshot().connection;
      if (next === "open" && connection !== "open") { settled = false; read(); }
      connection = next;
    });
    return () => { live = false; unsubscribe(); if (timer) clearTimeout(timer); };
  }, [client, threadId, turnSummary.runId]);
  return hostDiff ? turnDiffFromHost(turnSummary, hostDiff) : turnSummary;
}
