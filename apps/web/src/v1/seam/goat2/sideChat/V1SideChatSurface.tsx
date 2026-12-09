// P3-T: one side chat tab, adapted from v1 apps/web/src/components/sideChat/SideChatSurface.tsx @ 916b5ccc1b2 and redone
// as the PRD specifies (part3/side-chat.md sections 3, 5 and 7, goat2-design 56928eb). Kept from v1: the parent status
// (sideChat.logic.ts sideChatParentStatus, its tones). The "/side" question v1 asks from here once the side chat exists
// (:129-149) is asked by sideChatPort.ts useSideChats instead, keyed by the side thread (v1 sideChatStore
// pendingPrompts), since only the active tab of the shown thread is mounted. GOAT 2 differences: no header row (v1
// :166-226, "Side chat of", status, start over, open as a full thread): the tab row is the head; the tab shows exactly
// one side chat, its threadId, which sideChatPort.ts started with start_thread {sideChatOf, title "Side N"} (the host adds
// v1's side-chat note and the parent's context to every side input, so v1's fork of the parent's last turn, :78-91, and
// its inherited rows never exist); before the first message the timeline area holds one line, "Ask on the side. The
// main thread keeps going.", and the parent status under it; the embedded thread is GOAT 2's thread column, passed in as
// renderThread where v1 lazy-loads ChatView (:26, 228-238). The close confirm is the PRD's (part3/side-chat.md
// section 1: ask before closing a side chat with a conversation, with "Don't ask again"), in v1's dialog. Listed in docs/PROVENANCE.md (P3-T side chat).
import { useWebT, type WebTranslationKey } from "../../../../i18n/index";
import { ThreadId } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import type { ThreadCard } from "@goat2/contracts-rs";
import { useEffect, type ReactNode } from "react";
import { MessagesSquareIcon } from "../../../components/solar";
import { Toggle } from "../../../components/ui/toggle";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { sideChatParentStatus, type SideChatParentTone } from "../../../components/sideChat/sideChat.logic";
import { useSideChatStore } from "../../../components/sideChat/sideChatStore";
import { V1Boundary } from "../../V1Boundary";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { cardShell } from "../sidebar/cardShell";
import { useLocalNodeId } from "../../state/fleetSnapshot";
import { threadKey } from "../../../../host/threadIdentity";

const PARENT_TONE_CLASSES: Record<SideChatParentTone, { text: string; dot: string }> = {
  active: { text: "text-info-foreground", dot: "bg-info" },
  attention: {
    text: "text-warning-foreground",
    dot: "bg-warning",
  },
  idle: { text: "text-muted-foreground", dot: "bg-muted-foreground/60" },
  error: { text: "text-destructive-foreground", dot: "bg-destructive" },
};

const PARENT_STATUS_KEYS: Record<string, WebTranslationKey> = {
  "Needs approval": "sideChat.parentNeedsApproval",
  "Needs input": "sideChat.parentNeedsInput",
  Starting: "sideChat.parentStarting",
  Working: "previewSessions.working",
  "Goal paused": "sideChat.parentGoalPaused",
  Interrupted: "sideChat.parentInterrupted",
  Failed: "botHome.tasks.statusFailed",
  Idle: "settings.memory.peer.idle",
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
  const t = useWebT();
  const card = cards[threadId];
  // The main thread's status as the sidebar shows it: another machine's task never holds it (cardShell localNodeId).
  const localNodeId = useLocalNodeId();
  // The main thread by its key (machine-scoped on another machine), as sideChatPort.ts keys its side chats.
  const parentKey = scopedThreadKey(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadKey(parent.id, parent.machine))));

  // The last viewed side chat of the main thread (v1 selectedSideChats): "/side", mod+/ and the toggle come back here.
  useEffect(() => {
    useSideChatStore.getState().selectSideChat(parentKey, ThreadId.make(threadId));
  }, [parentKey, threadId]);

  const ready = card !== undefined;
  const parentShell = cardShell(parent, cards, localNodeId);
  const parentStatus = sideChatParentStatus(parentShell ?? IDLE_PARENT);
  const parentTone = PARENT_TONE_CLASSES[parentStatus.tone];
  const statusKey = PARENT_STATUS_KEYS[parentStatus.label];
  const parentLabel = statusKey ? t(statusKey) : parentStatus.label;
  const empty = (
    <V1Boundary data-side-chat-empty="" style={{ display: "flex", flex: 1, minHeight: 0 }}>
      <div className="m-auto flex flex-col items-center gap-1.5 px-6 text-center">
        <p className="text-sm text-muted-foreground">{t("sideChat.empty")}</p>
        <span
          role="status"
          aria-label={t("sideChat.parentAria", { status: parentLabel })}
          className={"inline-flex items-center gap-1 text-2xs " + parentTone.text}
          data-side-chat-parent-status={parentStatus.tone}
        >
          <span aria-hidden className={"size-1.5 rounded-full " + parentTone.dot} />
          {parentLabel}
        </span>
      </div>
    </V1Boundary>
  );

  return (
    <div style={{ containerType: "inline-size", display: "flex", flex: 1, flexDirection: "column", height: "100%", minHeight: 0, minWidth: 0 }} data-side-chat-surface={threadId}>
      {ready ? renderThread(threadId, empty) : empty}
    </div>
  );
}

/** Kept as a no-op export for @v1/surfaces compatibility; closing a side chat now archives immediately with a 5s Undo toast. */
export function V1SideChatCloseConfirm() {
  return null;
}

/** v1 ChatHeader.tsx:506-522: the header's side chat toggle. */
export function V1SideChatToggle({ pressed, onToggle, shortcutLabel }: { readonly pressed: boolean; readonly onToggle: () => void; readonly shortcutLabel?: string | null }) {
  const t = useWebT();
  return (
    <V1Boundary style={{ display: "contents" }}>
      <Tooltip>
        <TooltipTrigger render={<span className="flex shrink-0" />}>
          <Toggle
            className="shrink-0 [-webkit-app-region:no-drag]"
            pressed={pressed}
            onPressedChange={onToggle}
            aria-label={t("sideChat.toggleAria")}
            variant="ghost"
            size="sm"
          >
            <MessagesSquareIcon className="size-4" />
          </Toggle>
        </TooltipTrigger>
        <TooltipPopup side="bottom">
          {shortcutLabel ? t("sideChat.labelShortcut", { shortcut: shortcutLabel }) : t("sideChat.label")}
        </TooltipPopup>
      </Tooltip>
    </V1Boundary>
  );
}
