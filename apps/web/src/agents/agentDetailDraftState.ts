import { useState } from "react";
import { composerDraftKeyForThread, setComposerDraftText, useComposerDraft } from "../composer/composerDraftStore.ts";
import type { AgentEntry } from "./model.ts";

export function agentDraftIdentity(draftStoreKey: string | null): string | undefined {
  return draftStoreKey ? `agent:${draftStoreKey}:draft` : undefined;
}

export function agentDockDraftOption(draftStoreKey: string | null): { readonly messageDraftKey?: string } {
  return draftStoreKey ? { messageDraftKey: draftStoreKey } : {};
}

export function resolveNativeAgentTiming(
  agent: AgentEntry,
  hydratedDurationMs: number | null,
): { readonly startedMs: number | null; readonly completedMs: number | null } {
  const startedMs =
    agent.createdAt ??
    (agent.updatedAt !== null && hydratedDurationMs !== null && hydratedDurationMs > 0
      ? Math.max(0, agent.updatedAt - hydratedDurationMs)
      : null);
  const completedMs =
    agent.lifecycle === "running"
      ? null
      : startedMs !== null && hydratedDurationMs !== null && hydratedDurationMs > 0
        ? startedMs + hydratedDurationMs
        : agent.updatedAt;
  return { startedMs, completedMs };
}

export function useAgentDetailDraftAndRun(
  agent: AgentEntry,
  attempt: number,
  onTargetChanged: () => void,
) {
  const childThreadTarget = agent.viewThreadId ?? agent.childThreadId;
  const draftStoreKey = agent.origin === "app_owned" && childThreadTarget
    ? composerDraftKeyForThread(childThreadTarget)
    : null;
  const persistedDraft = useComposerDraft(draftStoreKey);
  const [ephemeralDraft, setEphemeralDraft] = useState("");
  const draft = draftStoreKey !== null ? persistedDraft.text : ephemeralDraft;
  const setDraft = (update: string | ((current: string) => string)) => {
    if (draftStoreKey !== null) persistedDraft.setText(update);
    else setEphemeralDraft(update);
  };
  const clearSentDraft = (sentDraftKey: string | null, sentText: string) => {
    if (sentDraftKey !== null) {
      setComposerDraftText(sentDraftKey, (current) => (current.trim() === sentText ? "" : current));
    } else {
      setEphemeralDraft((current) => (current.trim() === sentText ? "" : current));
    }
  };

  // Preserve the last non-null runId across turn completion (runId -> null) for app_owned agents so active drafting
  // never flashes or reloads, while switching immediately when a distinct replacement runId arrives.
  const [appDetailRun, setAppDetailRun] = useState<{ readonly key: string; readonly runId: string | null }>(() => ({
    key: agent.key,
    runId: agent.origin === "app_owned" ? agent.runId : null,
  }));
  const nextAppRunId =
    agent.origin !== "app_owned"
      ? null
      : appDetailRun.key !== agent.key
        ? agent.runId
        : agent.runId ?? appDetailRun.runId;
  if (appDetailRun.key !== agent.key || appDetailRun.runId !== nextAppRunId) {
    setAppDetailRun({ key: agent.key, runId: nextAppRunId });
  }
  const detailRunId = agent.origin === "app_owned" ? nextAppRunId : agent.runId;
  const detailTarget = JSON.stringify([agent.key, detailRunId, agent.origin, agent.itemId, childThreadTarget, attempt]);
  const [renderedTarget, setRenderedTarget] = useState(detailTarget);
  if (renderedTarget !== detailTarget) {
    setRenderedTarget(detailTarget);
    onTargetChanged();
  }

  return {
    childThreadTarget,
    draftStoreKey,
    draftIdentity: agentDraftIdentity(draftStoreKey),
    draft,
    setDraft,
    clearSentDraft,
    detailRunId,
    detailTarget,
  };
}
