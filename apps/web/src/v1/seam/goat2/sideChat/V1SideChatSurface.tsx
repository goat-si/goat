// P3-T: one side chat tab, adapted from v1 apps/web/src/components/sideChat/SideChatSurface.tsx @ 916b5ccc1b2 and redone
// ChatGPT-style (PRD part3/side-chat.md sections 3, 5 and 7, goat2-design 56928eb). Kept from v1: the parent status
// (sideChat.logic.ts sideChatParentStatus, its tones), and the "/side" question asked once the side chat exists
// (:129-149), now keyed by the side thread (v1 sideChatStore pendingPrompts). GOAT 2 differences: no header row (v1
// :166-226, "Side chat of", status, start over, open as a full thread): the tab row is the head; the tab shows exactly
// one side chat, its threadId, which sideChatPort.ts started with start_thread {sideChatOf, title "Side N"} (the host adds
// v1's side-chat note and the parent's context to every side input, so v1's fork of the parent's last turn, :78-91, and
// its inherited rows never exist); before the first message the timeline area holds one line, "Ask on the side. The
// main thread keeps going.", and the parent status under it; the question goes out through the client outbox under the
// side thread's follow-up rule (host/followUpMode.ts); the embedded thread is GOAT 2's thread column, passed in as
// renderThread where v1 lazy-loads ChatView (:26, 228-238). The close confirm is ChatGPT's "Close side chat?" with
// "Don't ask again", in v1's dialog. Listed in docs/PROVENANCE.md (P3-T side chat).
import { ThreadId } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import type { ThreadCard } from "@goat2/contracts-rs";
import { useEffect, useId, useState, type ReactNode } from "react";
import { useStore } from "zustand";
import { useClient } from "../../../../host/HostProvider.tsx";
import { followUpModeOf } from "../../../../host/followUpMode.ts";
import { MessagesSquareIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { Checkbox } from "../../../components/ui/checkbox";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPopup,
  DialogTitle,
} from "../../../components/ui/dialog";
import { Toggle } from "../../../components/ui/toggle";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { sideChatParentStatus, type SideChatParentTone } from "../../../components/sideChat/sideChat.logic";
import { useSideChatStore } from "../../../components/sideChat/sideChatStore";
import { V1Boundary } from "../../V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { cardShell } from "../sidebar/cardShell";
import { answerCloseSideChats, useSideChatClose } from "./sideChatPort";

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
  threadId,
  cards,
  renderThread,
}: {
  readonly parent: ThreadCard;
  /** The side chat this tab shows. */
  readonly threadId: string;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  /** Draws the side thread; empty is what its timeline area shows before the first message. */
  readonly renderThread: (threadId: string, empty: ReactNode) => ReactNode;
}) {
  const client = useClient();
  const card = cards[threadId];
  const sideKey = scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)));
  const parentKey = scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(parent.id)));

  // The last viewed side chat of the main thread (v1 selectedSideChats): "/side", mod+/ and the toggle come back here.
  useEffect(() => {
    useSideChatStore.getState().selectSideChat(parentKey, ThreadId.make(threadId));
  }, [parentKey, threadId]);

  // "/side <question>" asks once the side chat exists.
  const pendingPrompt = useSideChatStore((state) => state.pendingPrompts[sideKey] ?? null);
  const sideMode = followUpModeOf(card);
  const ready = card !== undefined;
  useEffect(() => {
    if (pendingPrompt === null || !ready) return;
    const prompt = useSideChatStore.getState().takePendingPrompt(sideKey);
    if (prompt === null) return;
    client.sendMessage({ threadId }, prompt, sideMode);
  }, [client, sideKey, pendingPrompt, ready, threadId, sideMode]);

  const parentShell = cardShell(parent, cards);
  const parentStatus = sideChatParentStatus(parentShell ?? IDLE_PARENT);
  const parentTone = PARENT_TONE_CLASSES[parentStatus.tone];
  const empty = (
    <V1Boundary data-side-chat-empty="" style={{ display: "flex", flex: 1, minHeight: 0 }}>
      <div className="m-auto flex flex-col items-center gap-1.5 px-6 text-center">
        <p className="text-sm text-muted-foreground">Ask on the side. The main thread keeps going.</p>
        <span
          role="status"
          aria-label={"Main thread: " + parentStatus.label}
          className={"inline-flex items-center gap-1 text-2xs " + parentTone.text}
          data-side-chat-parent-status={parentStatus.tone}
        >
          <span aria-hidden className={"size-1.5 rounded-full " + parentTone.dot} />
          {parentStatus.label}
        </span>
      </div>
    </V1Boundary>
  );

  return (
    <div style={{ display: "flex", flex: 1, flexDirection: "column", height: "100%", minHeight: 0, minWidth: 0 }} data-side-chat-surface={threadId}>
      {ready ? renderThread(threadId, empty) : empty}
    </div>
  );
}

/** ChatGPT's close confirm for side chats with a conversation ("Close side chat?" + "Don't ask again"), in v1's dialog. */
export function V1SideChatCloseConfirm() {
  const client = useClient();
  const pending = useStore(useSideChatClose, (state) => state.confirm);
  const [dontAsk, setDontAsk] = useState(false);
  const checkboxId = useId();
  const count = pending?.threadIds.length ?? 0;
  return (
    <V1Boundary style={{ display: "contents" }}>
      <Dialog
        open={pending !== null}
        onOpenChange={(open) => {
          if (!open) answerCloseSideChats(client, false, false);
        }}
      >
        <DialogPopup className="max-w-sm" showCloseButton={false} data-side-chat-close-confirm="">
          <DialogHeader>
            <DialogTitle>{count > 1 ? "Close " + count + " side chats?" : "Close side chat?"}</DialogTitle>
            <DialogDescription>
              {count > 1 ? "They are archived with their conversations." : "It is archived with its conversation."}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter className="items-center sm:justify-between">
            <label htmlFor={checkboxId} className="flex items-center gap-2 text-sm text-muted-foreground">
              <Checkbox id={checkboxId} checked={dontAsk} onCheckedChange={(checked) => setDontAsk(checked === true)} />
              Don't ask again
            </label>
            <div className="flex gap-2">
              <Button variant="outline" size="sm" onClick={() => answerCloseSideChats(client, false, false)}>
                Cancel
              </Button>
              <Button
                size="sm"
                onClick={() => {
                  answerCloseSideChats(client, true, dontAsk);
                  setDontAsk(false);
                }}
              >
                Close
              </Button>
            </div>
          </DialogFooter>
        </DialogPopup>
      </Dialog>
    </V1Boundary>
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
          Side chat{shortcutLabel ? " (" + shortcutLabel + ")" : ""}
        </TooltipPopup>
      </Tooltip>
    </V1Boundary>
  );
}
