// The agents surface of the thread right panel and the native subagent main view (split from ThreadMode.tsx).
import { localizeHostError } from "../../i18n/hostErrors";
import { useEffect, useRef, useState } from "react";
import { V1Boundary } from "../../surfaces.ts";
import { useProviderEntries } from "../../providers/context.tsx";
import { FENCED_TEXT } from "../../host/store.ts";
import { modelChangePending } from "../../providers/ModelChip.tsx";
import { followUpModeOf } from "../../host/followUpMode.ts";
import { useAgents } from "../../agents/useAgents.ts";
import { AgentsSurface } from "../../agents/AgentsSurface.tsx";
import { createStopAgentsPort } from "../../agents/stopAgents.ts";
import { AgentHistoryRecovery } from "../../agents/agentHistory.ts";
import { AgentDetail, type LoadAgentDetail } from "../../agents/AgentDetail.tsx";
import { loadChildThreadDetail } from "../../agents/loadChildThreadDetail.ts";
import { loadNativeAgentDetail } from "../../agents/loadNativeDetail.ts";
import { findAgentEntry } from "../../agents/workflowAgents.ts";
import type { AgentEntry } from "../../agents/model.ts";
import { type HostClient } from "../../host/client.ts";
import "../../i18n/groups/threadView.ts";
import { webT } from "../../i18n/index.ts";

export function AgentsPanel({ threadId, client, selectedAgentKey, selectionRevision, onOpenThread, onOpenAgent }: {
  threadId: string; client: HostClient; selectedAgentKey: string | undefined;
  selectionRevision: number | undefined; onOpenThread: (threadId: string) => void; onOpenAgent: (agent: AgentEntry) => void;
}) {
  const projection = useAgents(client, threadId);
  const stopAgents = createStopAgentsPort(client, threadId);
  const providers = useProviderEntries();
  const [error, setError] = useState<string | null>(null);
  const recoveryRef = useRef<AgentHistoryRecovery | null>(null);
  useEffect(() => {
    setError(null);
    const recovery = new AgentHistoryRecovery(client, threadId, (e) => setError(e.message));
    recoveryRef.current = recovery;
    recovery.start();
    return () => { recoveryRef.current = null; recovery.close(); };
  }, [client, threadId]);
  // AgentDetail's load effect depends on it: React Compiler caches it on client and threadId, the values it reads.
  const loadDetail: LoadAgentDetail = async (agent, signal, onUpdate) => {
    if (agent.origin === "provider_native") {
      return loadNativeAgentDetail(client, threadId, agent, signal, onUpdate, webT("agents.detail.unavailableNative"));
    }
    const child = agent.viewThreadId ?? agent.childThreadId;
    if (!child) return { kind: "unavailable", reason: webT("agents.detail.unavailableDefault") };
    return loadChildThreadDetail(client, child, agent, signal, onUpdate);
  };
  const sendAgentMessage = async (child: string, text: string) => {
    const card = client.getSnapshot().state.cards[child];
    if (card?.fenced) throw new Error(FENCED_TEXT);
    if (modelChangePending(child)) throw new Error(webT("threadView.modelChangePending"));
    const target = card ? { threadId: card.id, ...(card.machine ? { machine: card.machine } : {}) } : { threadId: child };
    client.sendMessage(target, text, followUpModeOf(card));
  };
  return <AgentsSurface onOpenAgent={onOpenAgent} sendMessage={sendAgentMessage} projection={projection} providers={providers ?? []} visible stopAgents={stopAgents} selectedAgentKey={selectedAgentKey ?? null} {...(selectionRevision === undefined ? {} : { selectionRevision })} onOpenThread={onOpenThread} loadDetail={loadDetail} error={error ? localizeHostError(error) : error} onRetryHistory={() => { setError(null); recoveryRef.current?.retry(); }} />;
}

// Native subagents have no GOAT child thread. The v1 provider bar and timeline are shown in the main column.
export function NativeAgentView({ initial, client, onParent, providers }: { initial: AgentEntry; client: HostClient; onParent: () => void; providers: readonly import("@goat2/contracts-rs").ServerProviderEntry[] }) {
  const projection = useAgents(client, initial.parentThreadId);
  const agent = findAgentEntry(projection.entries, initial.key) ?? initial;
  // AgentDetail's load effect depends on it, as loadDetail above: React Compiler caches it on client.
  const load: LoadAgentDetail = async (entry, signal, onUpdate) => {
    return loadNativeAgentDetail(client, entry.parentThreadId, entry, signal, onUpdate, webT("threadView.transcriptUnavailable"));
  };
  return <V1Boundary style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0 }}><AgentDetail agent={agent} visible nativeMain provider={providers.find(p => p.instanceId === agent.providerInstanceId) ?? null} loadDetail={load} onBack={onParent} onOpenThread={onParent} /></V1Boundary>;
}
