// Workspace-level Live Voice coordinator & lazy Live host mount.
// Lives in Workspace.tsx (outside per-thread/per-bot composers) so a Live call persists across thread/bot/tab
// navigation, auto-stops when the workspace is blocked, and stays fed with bounded context updates of the
// thread it is bound to, with zero React useEffect hooks and stable mount refs.
import { lazy, Suspense, useRef, useState } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { useClient } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import { threadSendTarget } from "../bot-home/poolMainBot.ts";
import { webT } from "../i18n/index.ts";
import { buildLiveVoiceContextDelta, liveVoiceFinishedNotice, redactVoiceContextText } from "./liveVoiceContext.ts";
import {
  followLiveVoiceThread,
  getLiveVoiceSnapshot,
  isLiveVoiceSessionActive,
  noteLiveVoiceThreadFinished,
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
  readonly onOpenThread?: ((threadId: string) => void) | undefined;
}

const CONTEXT_SYNC_DEBOUNCE_MS = 450;

export function LiveVoiceWorkspaceHost({
  activeThreadId,
  activeBotId,
  activeBotName,
  workspaceBlocked,
  onOpenVoiceSettings,
  onOpenThread,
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
  const walkedCardsRef = useRef<object | null>(null);
  const debounceTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const schedulePush = (reason: "thread_switched" | "turn_updated") => {
    if (debounceTimerRef.current !== null) clearTimeout(debounceTimerRef.current);
    debounceTimerRef.current = setTimeout(() => {
      debounceTimerRef.current = null;
      const live = getLiveVoiceSnapshot();
      if (!isLiveVoiceSessionActive(live) || !live.mode) return;
      const cur = propsRef.current;
      // The call's own binding decides which thread it hears about; a pinned call ignores navigation.
      const threadId = live.activeThreadId;
      const seq = threadId ? (cur.client.getSnapshot().state.cards[threadId]?.appliedSeq ?? 0) : 0;
      const key = `${live.sessionId ?? ""}:${threadId ?? "none"}:${seq}`;
      if (key === lastPushedKeyRef.current) return;
      const delta = buildLiveVoiceContextDelta(
        {
          client: cur.client,
          mode: live.mode,
          activeThreadId: threadId,
          activeBotId: live.activeBotId ?? cur.activeBotId,
          activeBotName: live.botName ?? cur.activeBotName,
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
        if (!card) return { ok: false, code: "thread_not_found" };
        // #6208: a Hub bot conversation is told under its Hub's fence, as Bot Home sends.
        const target = threadSendTarget(curClient, card);
        if (!target) return { ok: false, code: "send_failed", detail: webT("composer.hubBotUnavailable") };
        const result = await curClient.command({
          type: "send_input",
          threadId: card.id,
          text,
          mode: "followup",
          ...(card.machine ? { machine: card.machine } : {}),
          ...(target.expectedPoolOwner ? { expectedPoolOwner: target.expectedPoolOwner } : {}),
        });
        return result.ok ? { ok: true } : { ok: false, code: "send_failed", ...(result.error?.message ? { detail: result.error.message } : {}) };
      },
    });

    const unsubscribeClient = propsRef.current.client.subscribe(() => {
      const live = getLiveVoiceSnapshot();
      if (!isLiveVoiceSessionActive(live)) return;
      const cur = propsRef.current;
      const threadId = live.activeThreadId;
      const cards = cur.client.getSnapshot().state.cards;
      // Streamed text wakes this too: only a new card map can hold a run that started or ended.
      if (cards !== walkedCardsRef.current) {
        walkedCardsRef.current = cards;
        const prevRunning = runningCardsRef.current;
        const nextRunning = new Set<string>();
        for (const card of Object.values(cards)) {
          const key = threadKey(card.id, card.machine);
          if (card.status === "running") {
            nextRunning.add(key);
          } else if (prevRunning.has(key) && key !== threadId) {
            // A sibling thread finished: one card in the transcript, spoken when the line is quiet.
            noteLiveVoiceThreadFinished({
              id: key,
              title: redactVoiceContextText(card.title || card.id).slice(0, 64),
              notice: () => liveVoiceFinishedNotice(card),
              seq: card.appliedSeq,
            });
          }
        }
        runningCardsRef.current = nextRunning;
      }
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
  // a live debounce timer when a snapshot change triggers a re-render).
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
    const cards = client.getSnapshot().state.cards;
    if (activeThreadId !== null && activeThreadId !== lastObservedThreadRef.current) {
      lastObservedThreadRef.current = activeThreadId;
      // Follow mode moves the call to the thread the person opened, by id. The transcript records the move.
      if (followLiveVoiceThread(activeThreadId, cards[activeThreadId]?.title ?? null)) {
        schedulePush("thread_switched");
        return;
      }
    }
    lastObservedThreadRef.current = activeThreadId ?? lastObservedThreadRef.current;
    // The bound thread was renamed: the header shows its current title.
    const boundTitle = live.mode === "thread_live" && live.activeThreadId ? (cards[live.activeThreadId]?.title ?? null) : null;
    if (boundTitle && boundTitle !== live.contextLabel) updateLiveVoiceContextMeta({ contextLabel: boundTitle });
  };

  // A failed call and an ended call keep their panel (and transcript) until the person closes it.
  const shouldMountOrb = isLiveVoiceSessionActive(snap) || snap.state === "error" || (snap.state === "closed" && snap.endedAtMs !== null);

  return (
    <>
      <span ref={attachCoordinator} hidden aria-hidden="true" />
      <span ref={syncNavigation} hidden aria-hidden="true" />
      {shouldMountOrb ? (
        <Suspense fallback={null}>
          <LazyLiveVoiceOrbHost onOpenVoiceSettings={onOpenVoiceSettings} onOpenThread={onOpenThread} />
        </Suspense>
      ) : null}
    </>
  );
}
