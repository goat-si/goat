// Workspace-level Live Voice coordinator & lazy Orb host mount.
// Lives in Workspace.tsx (outside per-thread/per-bot composers) so Live Voice calls persist
// across thread/bot/tab navigation, auto-stop when the workspace is blocked, and stay fed with
// bounded active-thread context updates — with zero React `useEffect` hooks and stable mount refs.
import { lazy, Suspense, useRef, useState } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { useClient } from "../host/HostProvider.tsx";
import { buildLiveVoiceContextDelta } from "./liveVoiceContext.ts";
import {
  enqueueLiveVoiceWorkNotice,
  getLiveVoiceSnapshot,
  isLiveVoiceSessionActive,
  pushLiveVoiceContextUpdate,
  registerLiveVoiceWorkspaceBridge,
  stopLiveVoiceSession,
  updateLiveVoiceContextMeta,
  useLiveVoiceSnapshot,
} from "./liveVoiceSession.ts";

const LazyLiveVoiceOrbHost = lazy(() => import("./LiveVoiceOrbHost.tsx"));

export interface LiveVoiceWorkspaceHostProps {
  readonly activeThreadId: string | null;
  readonly activeBotId: string | null;
  readonly activeBotName: string | null;
  readonly workspaceBlocked: boolean;
  readonly onOpenVoiceSettings?: (() => void) | undefined;
}

const CONTEXT_SYNC_DEBOUNCE_MS = 450;

export function LiveVoiceWorkspaceHost({
  activeThreadId,
  activeBotId,
  activeBotName,
  workspaceBlocked,
  onOpenVoiceSettings,
}: LiveVoiceWorkspaceHostProps) {
  const client = useClient();
  const snap = useLiveVoiceSnapshot();
  const propsRef = useLatestRef({
    client,
    activeThreadId,
    activeBotId,
    activeBotName,
    workspaceBlocked,
  });
  const lastPushedKeyRef = useRef<string>("");
  const lastObservedThreadRef = useRef<string | null>(null);
  const runningCardsRef = useRef<Set<string>>(new Set());
  const debounceTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const schedulePush = (reason: "thread_switched" | "turn_updated") => {
    if (debounceTimerRef.current !== null) clearTimeout(debounceTimerRef.current);
    debounceTimerRef.current = setTimeout(() => {
      debounceTimerRef.current = null;
      const live = getLiveVoiceSnapshot();
      if (!isLiveVoiceSessionActive(live) || !live.mode) return;
      const cur = propsRef.current;
      const threadId = cur.activeThreadId ?? live.activeThreadId;
      const seq = threadId ? (cur.client.getSnapshot().state.cards[threadId]?.appliedSeq ?? 0) : 0;
      const key = `${live.sessionId ?? ""}:${threadId ?? "none"}:${seq}`;
      if (key === lastPushedKeyRef.current) return;
      const delta = buildLiveVoiceContextDelta(
        {
          client: cur.client,
          mode: live.mode,
          activeThreadId: threadId,
          activeBotId: cur.activeBotId ?? live.activeBotId,
          activeBotName: cur.activeBotName ?? live.botName,
        },
        reason,
      );
      if (pushLiveVoiceContextUpdate(delta)) {
        lastPushedKeyRef.current = key;
      }
    }, CONTEXT_SYNC_DEBOUNCE_MS);
  };
  const schedulePushRef = useLatestRef(schedulePush);

  // Stable React 19 mount-once ref callback: owns HostClient bridge registration, card
  // subscription, and true-unmount cleanup without cancelling debounce timers on re-renders.
  const [attachCoordinator] = useState(() => (node: HTMLSpanElement | null) => {
    if (!node) return;
    const unregisterBridge = registerLiveVoiceWorkspaceBridge({
      getContextSource: (input) => {
        const cur = propsRef.current;
        return {
          client: cur.client,
          mode: input.mode,
          activeThreadId: input.threadId ?? cur.activeThreadId,
          activeBotId: input.botId ?? cur.activeBotId,
          activeBotName: input.botName ?? cur.activeBotName,
        };
      },
      dispatchConfirmedMessage: async (threadId, text) => {
        const curClient = propsRef.current.client;
        const card = curClient.getSnapshot().state.cards[threadId];
        if (!card) return { ok: false, error: "Thread not found." };
        const result = await curClient.command({
          type: "send_input",
          threadId: card.id,
          text,
          mode: "followup",
          ...(card.machine ? { machine: card.machine } : {}),
        });
        return result.ok
          ? { ok: true }
          : { ok: false, error: result.error?.message ?? "Failed to send message." };
      },
    });

    const unsubscribeClient = propsRef.current.client.subscribe(() => {
      const live = getLiveVoiceSnapshot();
      if (!isLiveVoiceSessionActive(live)) return;
      const cur = propsRef.current;
      const threadId = cur.activeThreadId ?? live.activeThreadId;
      const cards = cur.client.getSnapshot().state.cards;
      const prevRunning = runningCardsRef.current;
      const nextRunning = new Set<string>();
      for (const card of Object.values(cards)) {
        if (card.status === "running") {
          nextRunning.add(card.id);
        } else if (prevRunning.has(card.id) && card.id !== threadId) {
          enqueueLiveVoiceWorkNotice(
            `${card.id}:${card.appliedSeq}`,
            `Thread "${card.title || card.id}" finished (${card.status}).`,
          );
        }
      }
      runningCardsRef.current = nextRunning;
      if (!threadId) return;
      const seq = cards[threadId]?.appliedSeq ?? 0;
      const key = `${live.sessionId ?? ""}:${threadId}:${seq}`;
      if (key !== lastPushedKeyRef.current) {
        schedulePushRef.current("turn_updated");
      }
    });

    return () => {
      if (debounceTimerRef.current !== null) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }
      unsubscribeClient();
      unregisterBridge();
    };
  });

  // Post-commit prop sync (no cleanup returned, so it never tears down the bridge or cancels
  // a live debounce timer when `updateLiveVoiceContextMeta` triggers a re-render).
  const syncNavigation = (node: HTMLSpanElement | null) => {
    if (!node) return;
    if (workspaceBlocked && isLiveVoiceSessionActive()) {
      void stopLiveVoiceSession();
      return;
    }
    const live = getLiveVoiceSnapshot();
    if (!isLiveVoiceSessionActive(live) || !live.mode) {
      lastPushedKeyRef.current = "";
      lastObservedThreadRef.current = activeThreadId;
      if (debounceTimerRef.current !== null) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }
      return;
    }
    const activeTitle = activeThreadId
      ? (client.getSnapshot().state.cards[activeThreadId]?.title ?? null)
      : null;
    const label = activeTitle ?? activeBotName ?? null;
    const threadChanged =
      activeThreadId !== null &&
      activeThreadId !== lastObservedThreadRef.current &&
      activeThreadId !== live.activeThreadId;
    lastObservedThreadRef.current = activeThreadId;
    if (threadChanged) {
      schedulePush("thread_switched");
    }
    if (label && label !== live.contextLabel) {
      updateLiveVoiceContextMeta({
        contextLabel: label,
        activeThreadId: activeThreadId ?? live.activeThreadId,
      });
    }
  };

  const shouldMountOrb = isLiveVoiceSessionActive(snap) || snap.state === "error";

  return (
    <>
      <span ref={attachCoordinator} hidden aria-hidden="true" />
      <span ref={syncNavigation} hidden aria-hidden="true" />
      {shouldMountOrb ? (
        <Suspense fallback={null}>
          <LazyLiveVoiceOrbHost onOpenVoiceSettings={onOpenVoiceSettings} />
        </Suspense>
      ) : null}
    </>
  );
}
