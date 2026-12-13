// Workspace-level Live Voice coordinator & lazy Orb host mount.
// Lives in Workspace.tsx (outside per-thread/per-bot composers) so Live Voice calls persist
// across thread/bot/tab navigation, auto-stop when the workspace is blocked, and stay fed with
// bounded active-thread context updates — with zero React `useEffect` hooks.
import { lazy, Suspense, useRef } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import { useClient } from "../host/HostProvider.tsx";
import { buildLiveVoiceContextDelta } from "./liveVoiceContext.ts";
import {
  enqueueLiveVoiceWorkNotice,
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
  const navRef = useLatestRef({ activeThreadId, activeBotId, activeBotName });
  const lastPushedKeyRef = useRef<string>("");
  const runningCardsRef = useRef<Set<string>>(new Set());

  const active = isLiveVoiceSessionActive(snap);
  const activeMode = snap.mode;
  const activeSessionId = snap.sessionId;
  const snapThreadId = snap.activeThreadId;
  const snapBotId = snap.activeBotId;
  const snapBotName = snap.botName;
  const snapContextLabel = snap.contextLabel;

  const attachCoordinator = (node: HTMLSpanElement | null) => {
    if (!node) return;
    const unregisterBridge = registerLiveVoiceWorkspaceBridge({
      getContextSource: (input) => ({
        client,
        mode: input.mode,
        activeThreadId: input.threadId ?? navRef.current.activeThreadId,
        activeBotId: input.botId ?? navRef.current.activeBotId,
        activeBotName: input.botName ?? navRef.current.activeBotName,
      }),
      dispatchConfirmedMessage: async (threadId, text) => {
        const card = client.getSnapshot().state.cards[threadId];
        if (!card) return { ok: false, error: "Thread not found." };
        const result = await client.command({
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

    if (workspaceBlocked && isLiveVoiceSessionActive()) {
      void stopLiveVoiceSession();
    }

    if (!active || !activeMode) {
      lastPushedKeyRef.current = "";
      return () => {
        unregisterBridge();
      };
    }

    const activeTitle = activeThreadId
      ? (client.getSnapshot().state.cards[activeThreadId]?.title ?? null)
      : null;
    const label = activeTitle ?? activeBotName ?? null;
    if (label && label !== snapContextLabel) {
      updateLiveVoiceContextMeta({
        contextLabel: label,
        activeThreadId: activeThreadId ?? snapThreadId,
      });
    }

    let timer: ReturnType<typeof setTimeout> | null = null;
    const schedulePush = (reason: "thread_switched" | "turn_updated") => {
      if (timer !== null) clearTimeout(timer);
      timer = setTimeout(() => {
        timer = null;
        if (!isLiveVoiceSessionActive()) return;
        const cur = navRef.current;
        const threadId = cur.activeThreadId ?? snapThreadId;
        const seq = threadId ? (client.getSnapshot().state.cards[threadId]?.appliedSeq ?? 0) : 0;
        const key = `${activeSessionId ?? ""}:${threadId ?? "none"}:${seq}`;
        if (key === lastPushedKeyRef.current) return;
        lastPushedKeyRef.current = key;
        const delta = buildLiveVoiceContextDelta(
          {
            client,
            mode: activeMode,
            activeThreadId: threadId,
            activeBotId: cur.activeBotId ?? snapBotId,
            activeBotName: cur.activeBotName ?? snapBotName,
          },
          reason,
        );
        pushLiveVoiceContextUpdate(delta);
      }, CONTEXT_SYNC_DEBOUNCE_MS);
    };

    if (activeThreadId && activeThreadId !== snapThreadId) {
      schedulePush("thread_switched");
    }

    const unsubscribe = client.subscribe(() => {
      if (!isLiveVoiceSessionActive()) return;
      const cur = navRef.current;
      const threadId = cur.activeThreadId ?? snapThreadId;
      const cards = client.getSnapshot().state.cards;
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
      const key = `${activeSessionId ?? ""}:${threadId}:${seq}`;
      if (key !== lastPushedKeyRef.current) {
        schedulePush("turn_updated");
      }
    });

    return () => {
      if (timer !== null) clearTimeout(timer);
      unsubscribe();
      unregisterBridge();
    };
  };

  const shouldMountOrb = active || snap.state === "error";

  return (
    <>
      <span ref={attachCoordinator} hidden aria-hidden="true" />
      {shouldMountOrb ? (
        <Suspense fallback={null}>
          <LazyLiveVoiceOrbHost onOpenVoiceSettings={onOpenVoiceSettings} />
        </Suspense>
      ) : null}
    </>
  );
}
