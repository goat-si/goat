import { HostErrorText } from "../../../../i18n/HostErrorText";
// Adapted from v1 SidebarOpenSubagent.tsx:23-103 @ 916b5ccc1b2; GOAT 2 uses its host's run-fenced stop port.
import { useState } from "react";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import type { ScopedThreadRef } from "@goat/contracts";
import { BotIcon, SquareIcon } from "../../../components/solar/index.tsx";
import { useClient, useHostSelector } from "../../../../host/HostProvider.tsx";
import { createStopAgentsPort } from "../../../../agents/stopAgents.ts";
import { delegatedChildState } from "../../goat2/sidebar/delegatedChildState.ts";
import { useLocalNodeId } from "../../state/fleetSnapshot.ts";
import { formatRelativeTimeLabel } from "../../../timestampFormat.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { GOAT2_ENVIRONMENT_ID } from "../../goat2/environment.ts";
import { useWebT } from "../../../../i18n/index.ts";
import { HintTooltip } from "../../goat2/HintTooltip.tsx";
import { useNowMinute } from "../../../hooks/useNowMinute.ts";

// React Compiler cannot compile a component holding try/finally, so the stop request runs in this module function.
async function stopOpenSubagent(
  stopChild: () => Promise<ReadonlyArray<{ readonly status: string; readonly message?: string | undefined }>>,
  setPending: (pending: boolean) => void,
  setError: (error: string | null) => void,
  failureMessage: (status: string | undefined) => string,
): Promise<void> {
  setPending(true); setError(null);
  try {
    const results = await stopChild();
    if (!results[0] || !["stopped", "stopping"].includes(results[0].status)) setError(results[0]?.message ?? failureMessage(results[0]?.status));
  } catch (e) { setError(e instanceof Error ? e.message : String(e)); }
  finally { setPending(false); }
}

export function SidebarOpenSubagent({ thread, onOpen, onContextMenu }: { thread: EnvironmentThreadShell; onOpen: (ref: ScopedThreadRef) => void; onStop?: (ref: ScopedThreadRef) => void; onContextMenu?: (ref: ScopedThreadRef, position: {x: number; y: number}) => void; isStopping?: boolean }) {
  const client = useClient();
  const t = useWebT();
  const machine = thread.environmentId === GOAT2_ENVIRONMENT_ID ? null : { nodeId: thread.environmentId };
  const childKey = threadKey(thread.id, machine);
  const card = useHostSelector(s => s.state.cards[childKey], Object.is);
  const cards = useHostSelector(s => s.state.cards, Object.is);
  const localNodeId = useLocalNodeId();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const runId = card?.activeRunId;
  const ownerId = card?.parent?.threadId;
  const enabled = !!runId && !!ownerId && !card?.fenced && !card?.archivedAt;
  // v1 SidebarOpenSubagent.tsx:33-43: the status word comes from the delegated-child state P5-U ports
  // (delegatedChildState, v1 sidebarDelegatedChildState), so the open row and the owner's Priority lift agree.
  const state = card ? delegatedChildState(card, cards, localNodeId) : null;
  // The relative label follows the subscribed minute tick (as the sidebar's RelativeTimeLabel does), so it also moves on
  // while nothing else re-renders the row.
  const nowMs = Date.parse(`${useNowMinute()}:00.000Z`);
  const label = state === "attention" ? t("sidebar.subagent.needsInput") : state === "working" ? t("sidebar.subagent.running") : state === "queued" ? t("sidebar.subagent.queued")
    : formatRelativeTimeLabel(card?.updatedAt ?? thread.updatedAt, nowMs);
  const stop = async () => {
    if (!runId || !ownerId || pending || !enabled) return;
    await stopOpenSubagent(
      () => createStopAgentsPort(client, threadKey(ownerId, machine))([{ key: childKey, target: { kind: "thread", threadId: thread.id, expectedRunId: runId } }]),
      setPending,
      setError,
      (status) => t("sidebar.subagent.stopFailed", { status: status ?? t("sidebar.subagent.noResult") }),
    );
  };
  return <ul role="group" aria-label={t("sidebar.subagent.groupAria")} onPointerDown={e => e.stopPropagation()}><li className="group/delegated-child flex h-7 items-center rounded-md bg-sidebar-row-active pl-6 pr-2 text-xs text-sidebar-foreground hover:bg-sidebar-row-hover">
    <button type="button" aria-current="page" aria-label={`${thread.title}, ${label}`} onClick={() => onOpen(scopeThreadRef(thread.environmentId, thread.id))} onContextMenu={onContextMenu ? (e) => { e.preventDefault(); onContextMenu(scopeThreadRef(thread.environmentId, thread.id), { x: e.clientX, y: e.clientY }); } : undefined} className="flex h-7 min-w-0 flex-1 items-center gap-1.5 rounded-md text-left focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"><BotIcon aria-hidden className="size-3 shrink-0" /><span className="min-w-0 flex-1 truncate">{thread.title}</span><span className="inline-flex shrink-0 items-center gap-1 tabular-nums">{state !== null && state !== "finished" ? <span aria-hidden className="size-1 rounded-full bg-sidebar-muted-foreground" /> : null}{label}</span></button>
    <HintTooltip label={enabled ? t("sidebar.subagent.stopTask") : t("sidebar.subagent.noActiveRun")}><span tabIndex={enabled ? undefined : 0} aria-label={enabled ? undefined : t("sidebar.subagent.noActiveRun")} className="ml-1 shrink-0 opacity-0 focus:opacity-100 focus-within:opacity-100 group-hover/delegated-child:opacity-100"><button type="button" aria-label={t("sidebar.subagent.stopTaskAria", { title: thread.title })} disabled={!enabled || pending} onClick={() => void stop()}><SquareIcon aria-hidden className="size-3" /></button></span></HintTooltip>
    {error && <span role="alert"><HostErrorText message={error} /></span>}
  </li></ul>;
}
