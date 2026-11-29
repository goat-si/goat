// P3-T wp5b: the side chat tab, adapted from v1 apps/web/src/components/sideChat/SideChatSurface.tsx @ 916b5ccc1b2.
// Same header markup and copy (:166-226), parent status (sideChat.logic.ts sideChatParentStatus), newest live side chat
// (findSideChatThread over v1 shells from seam sidebar/cardShell.ts), start on open (:115-127) and the `/side` question
// asked once the side chat exists (:129-149). GOAT 2 differences: a side chat starts with start_thread {sideChatOf}
// (the host inherits the parent's engine settings and adds v1's side-chat note and parent context to every side input, so
// v1's fork of the parent's last turn, :78-91, is not needed); the question goes out through the client outbox with the
// side thread's follow-up rule (host/followUpMode.ts, as every GOAT 2 composer); "Start a new side chat" archives the side
// chat (GOAT 2 has no thread delete; an archived side chat is not live for findSideChatThread); the tab's start (v1
// startedThreadId / startingRef / start error, :71-73) is kept per main thread in sideChatStarts.ts, since GOAT 2 unmounts
// the tab on close where v1 keeps it mounted; under an archived main thread the tab shows the host's refusal and starts
// again once the main thread is unarchived (or gets back the side chats archived with it); the embedded thread is GOAT 2's
// thread column, passed in as renderThread where v1 lazy-loads ChatView (:26, 228-238). Listed in docs/PROVENANCE.md
// (P3-T side chat).
import { ThreadId } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import type { ThreadCard } from "@goat2/contracts-rs";
import { useEffect, useEffectEvent, useMemo, useRef, useState, type ReactNode } from "react";
import { useClient } from "../../../../host/HostProvider.tsx";
import { followUpModeOf } from "../../../../host/followUpMode.ts";
import { ExternalLinkIcon, MessagesSquareIcon, RotateCcwIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { Toggle } from "../../../components/ui/toggle";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import {
  findSideChatThread,
  sideChatParentStatus,
  type SideChatParentTone,
} from "../../../components/sideChat/sideChat.logic";
import { useSideChatStore } from "../../../components/sideChat/sideChatStore";
import { V1Boundary } from "../../V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { cardShell } from "../sidebar/cardShell";
import { clearSideChatStart, currentSideChatStart, startSideChat, useSideChatStarts } from "./sideChatStarts";

const PARENT_TONE_CLASSES: Record<SideChatParentTone, { text: string; dot: string }> = {
  active: { text: "text-info-foreground", dot: "bg-info" },
  attention: {
    text: "text-warning-foreground",
    dot: "bg-warning",
  },
  idle: { text: "text-muted-foreground", dot: "bg-muted-foreground/60" },
  error: { text: "text-destructive-foreground", dot: "bg-destructive" },
};

const IDLE_PARENT = { runtime: null, latestRun: null, hasPendingApprovals: false, hasPendingUserInput: false, goal: null } as const;

export function V1SideChatSurface({
  parent,
  cards,
  renderThread,
  onOpenThread,
}: {
  readonly parent: ThreadCard;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly renderThread: (threadId: string) => ReactNode;
  readonly onOpenThread: (threadId: string) => void;
}) {
  const client = useClient();
  const parentRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(parent.id));
  const parentKey = scopedThreadKey(parentRef);
  // Only this parent's side chats become v1 shells (cardShell caches per card object).
  const shells = useMemo(() => {
    const out: EnvironmentThreadShell[] = [];
    for (const card of Object.values(cards)) {
      if (card.sideChatOf !== parent.id) continue;
      const shell = cardShell(card, cards);
      if (shell) out.push(shell);
    }
    return out;
  }, [cards, parent.id]);
  const selectedSideChat = useSideChatStore((state) => state.selectedSideChats[parentKey]);
  const sideThread = findSideChatThread(shells, parentRef, selectedSideChat);

  // The side chat this main thread's tab started (in flight, or whose card has not arrived yet), or the host's refusal.
  const recorded = useSideChatStarts((state) => state.byParent[parent.id]);
  const sideChatStart = currentSideChatStart(recorded, parent, cards);
  // A failure of "Start a new side chat" (the side chat itself is still there).
  const [error, setError] = useState<string | null>(null);
  const parentArchivedAt = useRef(parent.archivedAt);
  parentArchivedAt.current = parent.archivedAt;

  const start = useEffectEvent(() => {
    const title = `Side chat: ${parent.title}`;
    setError(null);
    const parentId = parent.id;
    const archivedAt = parentArchivedAt;
    startSideChat(parentId, async () => {
      const created = await client.command({ type: "start_thread", kind: "user", title, sideChatOf: parentId });
      const threadId = created.ok ? created.value?.threadId : undefined;
      return threadId ? { ok: true, threadId } : { ok: false, message: created.error?.message ?? "Could not start the side chat." };
    }, () => archivedAt.current);
  });

  const needsThread = sideThread === null && sideChatStart === null;
  useEffect(() => {
    if (needsThread) start();
  }, [needsThread]);
  const startError = sideChatStart?.state === "failed" ? sideChatStart.message : null;

  // `/side <question>` asks once the side chat exists.
  const pendingPrompt = useSideChatStore((state) => state.pendingPrompts[parentKey] ?? null);
  const sideThreadId = sideThread?.id ?? null;
  const sideMode = followUpModeOf(sideThreadId !== null ? cards[sideThreadId] : null);
  useEffect(() => {
    if (pendingPrompt === null || sideThreadId === null) return;
    const prompt = useSideChatStore.getState().takePendingPrompt(parentKey);
    if (prompt === null) return;
    client.sendMessage({ threadId: sideThreadId }, prompt, sideMode);
  }, [client, parentKey, pendingPrompt, sideThreadId, sideMode]);

  // Side chats are disposable: starting over archives this one and starts a new one.
  const startOver = async () => {
    if (sideThreadId === null) return;
    const result = await client.command({ type: "archive_thread", threadId: sideThreadId, archived: true });
    if (!result.ok) {
      setError(result.error?.message ?? "Could not clear the side chat.");
      return;
    }
    clearSideChatStart(parent.id);
    setError(null);
  };

  const parentShell = cardShell(parent, cards);
  const parentStatus = sideChatParentStatus(parentShell ?? IDLE_PARENT);
  const parentTone = PARENT_TONE_CLASSES[parentStatus.tone];

  return (
    <div style={{ display: "flex", flexDirection: "column", height: "100%", minHeight: 0 }} data-side-chat-surface="">
      <V1Boundary>
        <div className="flex h-9 shrink-0 items-center gap-2 border-b border-border px-3">
          <Tooltip>
            <TooltipTrigger
              render={
                <p className="flex min-w-0 flex-1 items-baseline gap-1 text-xs text-muted-foreground" />
              }
            >
              <span className="shrink-0">Side chat of</span>
              <span className="min-w-0 truncate font-medium text-foreground">{parent.title}</span>
            </TooltipTrigger>
            <TooltipPopup side="bottom">
              Sees the main thread's latest messages and status. Nothing said here is added to it.
            </TooltipPopup>
          </Tooltip>
          <span
            role="status"
            aria-label={`Main thread: ${parentStatus.label}`}
            className={`inline-flex shrink-0 items-center gap-1 text-2xs ${parentTone.text}`}
            data-side-chat-parent-status={parentStatus.tone}
          >
            <span aria-hidden className={`size-1.5 rounded-full ${parentTone.dot}`} />
            {parentStatus.label}
          </span>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost"
                  size="icon-xs"
                  aria-label="Start a new side chat"
                  disabled={sideThread === null}
                  onClick={() => void startOver()}
                />
              }
            >
              <RotateCcwIcon />
            </TooltipTrigger>
            <TooltipPopup side="bottom">Start a new side chat</TooltipPopup>
          </Tooltip>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  variant="ghost"
                  size="icon-xs"
                  aria-label="Open side chat as a full thread"
                  disabled={sideThread === null}
                  onClick={() => {
                    if (sideThread !== null) onOpenThread(sideThread.id);
                  }}
                />
              }
            >
              <ExternalLinkIcon />
            </TooltipTrigger>
            <TooltipPopup side="bottom">Open as a full thread</TooltipPopup>
          </Tooltip>
        </div>
      </V1Boundary>
      <div style={{ display: "flex", flex: 1, flexDirection: "column", minHeight: 0, position: "relative" }}>
        {sideThread !== null ? (
          renderThread(sideThread.id)
        ) : (
          <V1Boundary style={{ display: "flex", flex: 1, minHeight: 0 }}>
            {startError !== null || error !== null ? (
              <div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center">
                <p role="alert" className="text-sm text-destructive-foreground">
                  {startError ?? error}
                </p>
                <Button variant="outline" size="xs" onClick={() => { setError(null); clearSideChatStart(parent.id); }}>
                  Try again
                </Button>
              </div>
            ) : (
              <p role="status" className="m-auto text-sm text-muted-foreground">
                Starting side chat…
              </p>
            )}
          </V1Boundary>
        )}
      </div>
    </div>
  );
}

/** v1 ChatHeader.tsx:506-522: the header's side chat toggle. */
export function V1SideChatToggle({ pressed, onToggle, shortcutLabel }: { readonly pressed: boolean; readonly onToggle: () => void; readonly shortcutLabel?: string | null }) {
  return (
    <V1Boundary style={{ display: "contents" }}>
      <Tooltip>
        <TooltipTrigger render={<span className="flex shrink-0" />}>
          <Toggle
            className="shrink-0 [-webkit-app-region:no-drag]"
            pressed={pressed}
            onPressedChange={onToggle}
            aria-label="Toggle side chat"
            variant="ghost"
            size="sm"
          >
            <MessagesSquareIcon className="size-4" />
          </Toggle>
        </TooltipTrigger>
        <TooltipPopup side="bottom">
          Side chat{shortcutLabel ? ` (${shortcutLabel})` : ""}
        </TooltipPopup>
      </Tooltip>
    </V1Boundary>
  );
}
