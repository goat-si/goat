// The answer section of Work Peek (#7221): a "Needs you" task is answered in the bot's side panel with the thread's own
// request dock (requests/useDock.tsx: questions, decisions, approvals, sign-in, secrets, handoffs, resend holds and
// Computer Use), on this machine or on the worker's. Without a request it can answer, it names the thread as the place.
import { sendUnlessHeld } from "../composer/composerSendCheck.ts";
import { useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import { BackgroundThreadContext } from "../components/chat/backgroundThread.ts";
import { useHostSelector, type useThread } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import type { ThreadCard } from "../host/wire.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWebLocale } from "../i18n/index.ts";
import { isEditableFocused } from "../lib/editableFocus.ts";
import { useComposerDock } from "../requests/useDock.tsx";
import { useV1Navigate, V1ComposerEditor, V1ThreadComposer, type V1ComposerEditorHandle } from "../surfaces.ts";
import { useBotHomeCopy } from "./copy.ts";

/** Half-typed answers by task, for the page's life like the dock's own drafts (dock/keptDocks.ts): Back and reopening the
 * task finds the text again. */
const typedAnswers = new Map<string, string>();

/** The chat beside the panel answers its question on document-wide 1-9 keys: one pressed on the panel's controls must not
 * reach it. A text field keeps its digits. */
function keepDigitsHere(event: KeyboardEvent<HTMLElement>) {
  if (!event.metaKey && !event.ctrlKey && !event.altKey && /^[1-9]$/.test(event.key) && !isEditableFocused(event.target)) event.preventDefault();
}

/** The controls leave once the request is answered. Focus that was on them goes to the panel's title, never on to whatever
 * the page has next. One stable ref callback: a new one each render would run this cleanup while the person types. */
function keepFocusInPanel(area: HTMLDivElement) {
  const frame = area.closest("[data-worker-frame]");
  let held = area.contains(document.activeElement);
  const enter = () => { held = true; };
  // A control that turns disabled while its answer is sent drops focus to nowhere: that still counts as held.
  const leave = (event: FocusEvent) => { if (event.relatedTarget instanceof Node && !area.contains(event.relatedTarget)) held = false; };
  area.addEventListener("focusin", enter);
  area.addEventListener("focusout", leave);
  return () => {
    area.removeEventListener("focusin", enter);
    area.removeEventListener("focusout", leave);
    if (!held) return;
    queueMicrotask(() => {
      if (document.activeElement === null || document.activeElement === document.body) frame?.querySelector<HTMLElement>("[data-panel-title]")?.focus({ preventScroll: true });
    });
  };
}

export function WorkerAnswerDock({ card, threadId, thread, loading, onOpen }: {
  readonly card: ThreadCard;
  /** The store key (threadKey: machine-scoped for a remote card); commands take card.id plus card.machine. */
  readonly threadId: string;
  readonly thread: ReturnType<typeof useThread>;
  readonly loading: boolean;
  readonly onOpen: () => void;
}): ReactNode {
  const copy = useBotHomeCopy();
  const locale = useWebLocale();
  const navigate = useV1Navigate();
  const { machine } = card;
  // Bot ids repeat across machines (every main bot is "goat"): a remote worker's bot is named by its own session's card.
  const botName = useHostSelector((s) => {
    if (!machine) return card.botId ? s.state.bots[card.botId]?.name : undefined;
    const parent = card.parent ? s.state.cards[threadKey(card.parent.threadId, machine)] : undefined;
    return parent?.kind === "bot" ? parent.title : undefined;
  }, Object.is);
  const editorRef = useRef<V1ComposerEditorHandle | null>(null);
  const [draft, setDraftText] = useState(() => typedAnswers.get(threadId) ?? "");
  const setDraft = (text: string) => {
    setDraftText(text);
    if (text) typedAnswers.set(threadId, text);
    else typedAnswers.delete(threadId);
  };
  const dock = useComposerDock({
    threadId: card.id,
    ...(machine ? { machine } : {}),
    // Its own scope: under the thread's, the thread's composer would take its unsent message for this answer.
    draftScope: "worker-panel:" + threadId,
    openRequests: thread.openRequests,
    requestItems: thread.requestItems,
    hasOlder: thread.hasOlder,
    draft,
    setDraft,
    ...(botName ? { botName } : {}),
    // The dock's default opens this computer's permissions: a worker elsewhere needs its own machine's page.
    ...(machine ? { onOpenComputerUseSettings: () => void navigate({ to: "/settings/computer-use", ...{ search: { scopeMachine: machine.nodeId } } }) } : {}),
    locale,
  });
  const answersInThread = card.needsYou?.kind !== "usage_limit";
  const summary = card.needsYou?.summary || card.latestAnswerExcerpt;
  const openThread = (
    <button type="button" data-worker-answer-open="" onClick={onOpen} className="bh-button" data-variant="outline" style={{ alignSelf: "flex-start" }}>
      {answersInThread ? copy.peekAnswerInThread : copy.peekOpenInThreads}
    </button>
  );
  return (
    <div ref={keepFocusInPanel} className="bh-worker-answer" onKeyDown={keepDigitsHere}>
      {dock.drawer === null ? (
        <>
          {summary ? <div className="bh-worker-body bh-worker-clamp-4">{goatBotPreviewText(summary)}</div> : null}
          {loading ? <div role="status" className="bh-worker-note">{copy.peekLoadingRequest}</div> : null}
          {openThread}
        </>
      ) : (
        <BackgroundThreadContext value={true}>
          {dock.active === "question" && dock.primary ? (
            <V1ThreadComposer
              showAttach={false}
              providerUsage={null}
              drawer={dock.drawer}
              input={
                <V1ComposerEditor
                  ref={editorRef}
                  secretDestination={threadId}
                  value={draft}
                  placeholder={dock.placeholder ?? ""}
                  ariaLabel={copy.peekAnswerLabel}
                  disabled={dock.inputDisabled}
                  enableInlineChips={false}
                  onChange={dock.onInput}
                  onSubmit={() => sendUnlessHeld(editorRef, undefined, () => void dock.beforeSend(editorRef.current?.getValue() ?? draft))}
                />
              }
              picker={null}
              send={dock.primary}
            />
          ) : (
            // No text box beside these: the dock would decline the request and pass the words on, even for a typed "yes".
            <div data-goat2-composer="" data-worker-answer-card="">{dock.drawer}</div>
          )}
          {dock.missingItems ? openThread : null}
        </BackgroundThreadContext>
      )}
      {dock.error ? <div role="alert" className="bh-worker-note">{localizeHostError(dock.error, locale)}</div> : null}
    </div>
  );
}
