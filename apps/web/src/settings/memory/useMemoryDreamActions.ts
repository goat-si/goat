// Extracted Dreaming & remote-peer sync action handlers for Settings > Memory.
// Keeps MemorySettingsPage.tsx well below the 1000-line file-size ratchet while providing
// immediate completion/fallback/error feedback in MemoryDreamingBar and safe cross-machine peer sync.
import { useRef, useState } from "react";
import type { MemoryDreamRunOutcome } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import {
  memoryCancelDream,
  memoryDreamNow,
  memorySyncNow,
  readMemoryStatusDetail,
  type MemoryClientLike,
  type MemoryStatusFeed,
  type MemoryStatusSnapshot,
} from "../../host/memory.ts";
import type { Transport } from "../../host/transport.ts";
import { useWebT } from "../../i18n/index.ts";
import type { SettingsMachineScopeContextValue, SettingsScopeMachine } from "../settingsScope.tsx";
import { formatDreamFallbackReason, isNonBenignDreamFallback } from "./MemoryDreamingBar.tsx";

export interface UseMemoryDreamActionsArgs {
  readonly homeClient: Pick<HostClient, "command">;
  readonly client: MemoryClientLike;
  readonly transport: Transport | null;
  readonly scopeCtx: SettingsMachineScopeContextValue | null;
  readonly onDreamSettled: () => void;
  readonly onSyncStatusUpdated: (status: MemoryStatusSnapshot) => void;
  readonly onSyncNotice: (notice: string | null) => void;
  readonly onSyncActionError: (error: string | null) => void;
}

type SettledDream = Pick<MemoryDreamRunOutcome, "status" | "factsWritten"> & {
  readonly fallbackReason?: string | null | undefined;
  readonly error?: string | null | undefined;
};

export function findOnlineScopeMachineByNodeId(
  scopeCtx: SettingsMachineScopeContextValue | null,
  nodeId: string,
): SettingsScopeMachine | null {
  if (!scopeCtx || !nodeId) return null;
  const scope = scopeCtx.scope;
  if (scope.kind === "all") {
    return scope.onlineMachines.find((m) => m.nodeId === nodeId && m.online) ?? null;
  }
  if (scope.kind === "environment") {
    const match = scopeCtx.machines.find((m) => m.nodeId === nodeId && m.online);
    return match ?? null;
  }
  return null;
}

export function useMemoryDreamActions({
  homeClient,
  client,
  transport,
  scopeCtx,
  onDreamSettled,
  onSyncStatusUpdated,
  onSyncNotice,
  onSyncActionError,
}: UseMemoryDreamActionsArgs) {
  const webT = useWebT();
  const [dreaming, setDreaming] = useState(false);
  const [cancellingDream, setCancellingDream] = useState(false);
  const [dreamNotice, setDreamNotice] = useState<string | null>(null);
  const [dreamError, setDreamError] = useState<string | null>(null);
  const [enablingPeerNodeId, setEnablingPeerNodeId] = useState<string | null>(null);
  // Hosts answer "Dream now" with `running` at once and publish the run's end in the memory status
  // (`dreamRecentOutcomes`). The run this page started and still follows, and the latest status frame.
  const followedRunId = useRef<string | null>(null);
  const lastFeed = useRef<MemoryStatusFeed | null>(null);

  const showSettledDream = (end: SettledDream) => {
    const fallback = end.fallbackReason ?? null;
    if (end.status === "failed") {
      const reason = end.error
        ?? (fallback ? formatDreamFallbackReason(fallback, webT) : webT("settings.memory.dreamBar.fallbackModelFailure"));
      setDreamError(webT("settings.memory.dreamBar.failedNotice", { reason }));
    } else if (end.status === "completed") {
      setDreamNotice(
        isNonBenignDreamFallback(fallback)
          ? webT("settings.memory.dreamBar.finishedFallback", { reason: formatDreamFallbackReason(fallback, webT) })
          : webT("settings.memory.config.dreamFinished", { count: end.factsWritten }),
      );
    }
  };

  const stopFollowing = () => {
    followedRunId.current = null;
    setDreaming(false);
  };

  /** Settles the followed run once a status frame lists its outcome. */
  const settleFrom = (feed: MemoryStatusFeed | null) => {
    const runId = followedRunId.current;
    if (runId === null || feed === null) return;
    if (feed.state === "unavailable" || feed.state === "disconnected") {
      // A restarted or unreachable host cannot report this run; the bar keeps showing the live stage.
      stopFollowing();
      return;
    }
    if (feed.state !== "ready" || feed.status === null) return;
    const outcome = readMemoryStatusDetail(feed.status).dreamRecentOutcomes.find((o) => o.runId === runId);
    if (!outcome) return;
    stopFollowing();
    showSettledDream(outcome);
    onDreamSettled();
  };

  /** Feed every memory status frame here (the page's existing subscription does). */
  const observeStatus = (feed: MemoryStatusFeed) => {
    lastFeed.current = feed;
    settleFrom(feed);
  };

  const handleDreamNow = () => {
    if (dreaming) return;
    setDreaming(true);
    onSyncActionError(null);
    setDreamNotice(null);
    setDreamError(null);
    void memoryDreamNow(client, {}, transport).then((outcome) => {
      if (!outcome.ok) {
        setDreaming(false);
        setDreamError(outcome.message);
        onSyncActionError(outcome.message);
        return;
      }
      const report = outcome.value;
      if (report.status === "running") {
        // Keep Dreaming on until the status reports this run's end; it may already have.
        followedRunId.current = report.runId;
        settleFrom(lastFeed.current);
        return;
      }
      // An older host answers when the run is over.
      setDreaming(false);
      if (report.status === "failed" || report.status === "completed") showSettledDream(report);
      else setDreamNotice(webT("settings.memory.config.dreamRunning"));
      onDreamSettled();
    });
  };

  const handleCancelDream = () => {
    if (cancellingDream) return;
    setCancellingDream(true);
    followedRunId.current = null;
    onSyncActionError(null);
    setDreamError(null);
    void memoryCancelDream(client, transport).then((outcome) => {
      setCancellingDream(false);
      setDreaming(false);
      if (!outcome.ok) {
        setDreamError(outcome.message);
        onSyncActionError(outcome.message);
        return;
      }
      setDreamNotice(null);
    });
  };

  const canEnablePeerSync = (nodeId: string): boolean =>
    findOnlineScopeMachineByNodeId(scopeCtx, nodeId) !== null;

  // Always dispatch peer `update_settings` through the home HostClient (never RemoteMemoryClient,
  // which rewrites `machine` to the currently viewed remote host).
  const handleEnablePeerSync = (nodeId: string) => {
    if (enablingPeerNodeId !== null) return;
    const target = findOnlineScopeMachineByNodeId(scopeCtx, nodeId);
    if (!target) return;
    setEnablingPeerNodeId(nodeId);
    onSyncActionError(null);
    onSyncNotice(null);
    void homeClient
      .command({
        type: "update_settings",
        memorySyncEnabled: true,
        ...(!target.isLocal ? { machine: target.ref } : {}),
      })
      .then(async (res) => {
        if (!res.ok) {
          onSyncActionError(res.error?.message || webT("settings.memory.scoped.hostDidNotSave"));
          setEnablingPeerNodeId(null);
          return;
        }
        onSyncNotice(webT("settings.memory.sync.remoteSyncEnabled", { device: target.name }));
        const syncOutcome = await memorySyncNow(client, undefined, transport);
        if (syncOutcome.ok) {
          onSyncStatusUpdated(syncOutcome.value);
        }
        setEnablingPeerNodeId(null);
      })
      .catch((error: unknown) => {
        onSyncActionError(error instanceof Error ? error.message : String(error));
        setEnablingPeerNodeId(null);
      });
  };

  return {
    dreaming,
    dreamNotice,
    dreamError,
    enablingPeerNodeId,
    canEnablePeerSync,
    handleDreamNow,
    handleCancelDream,
    handleEnablePeerSync,
    observeStatus,
  };
}
