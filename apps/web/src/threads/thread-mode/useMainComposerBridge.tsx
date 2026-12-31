import { noteSentSecrets } from "../../composer/composerSecretUi.ts";
import { useLatestRef, useStableCallback } from "../../lib/useLatest.ts";
import { useEffect, useState } from "react";
import { useV1ThreadComposerState } from "../../surfaces.ts";
import type { ThreadCard } from "../../host/wire.ts";
import { threadKey } from "../../host/threadIdentity.ts";
import { remoteThreadContextUnsupportedError, useRemoteThreadContextSupported } from "../../host/remoteThreadContextCapability.ts";
import { useComposerDock } from "../../requests/useDock.tsx";
import { quoteFor } from "../../quote/quotedMessage.ts";
import { toastManager } from "../../components/ui/toast.tsx";
import { draftWithInsert, NEW_THREAD_COMPOSER, publishMainComposer, useMainComposer } from "../mainComposer.ts";
import { useWebLocale, webT, useWebT } from "../../i18n/index.ts";
import { FROM_SIDE_CHAT_PREFIX } from "./constants.ts";
import { pastedTextInlineSendRefusal } from "../../composer/largePaste.ts";
import type { HostSnapshot } from "@goat2/client";
import type { ThreadColumnFollowUp, ThreadComposerInputRef } from "./threadColumnHelpers.ts";
import "../../i18n/groups/threadView.ts";

/** Publishes a main thread's composer for its side chat and Browser Ask, and gives a side chat its Send to main thread button. */
export function useMainComposerBridge({ card, pending = false, sideChatOf, dock, modelPending, snap, followUp, draft, inputRef, locale, editing, composer, remoteThreadContextSupported, setError, mounted }: {
  readonly card: ThreadCard | null;
  /** An opening thread's column (card not here yet): it is not the new-thread page, so it publishes nothing. */
  readonly pending?: boolean;
  readonly sideChatOf: ThreadCard | undefined;
  readonly dock: Pick<ReturnType<typeof useComposerDock>, "active" | "onInput">;
  readonly modelPending: boolean;
  readonly snap: { readonly connection: HostSnapshot["connection"] };
  readonly followUp: ThreadColumnFollowUp;
  readonly draft: string;
  readonly inputRef: ThreadComposerInputRef;
  readonly locale: ReturnType<typeof useWebLocale>;
  readonly editing: string | null;
  readonly composer: ReturnType<typeof useV1ThreadComposerState>;
  readonly remoteThreadContextSupported: ReturnType<typeof useRemoteThreadContextSupported>;
  readonly setError: (message: string | null) => void;
  readonly mounted: { readonly current: boolean };
}) {
  const t = useWebT();
  // Tell the side chat why the main composer cannot send, including an approval it cannot decline while offline.
  const followUpBlocked = dock.active === "question" ? t("threadView.mainAnswerFirst")
    : modelPending ? t("threadView.mainModelPending")
    : dock.active === "approval" && snap.connection !== "open" ? t("threadView.mainApprovalOffline")
    : null;
  const followUpRef = useLatestRef(followUp);
  const cardRef = useLatestRef(card);
  // Ask's insert goes through the same path as typing (dock.onInput), so an open question's typed answer follows it.
  const typeRef = useLatestRef({ draft, onInput: dock.onInput, setQuote: composer.setQuotedMessage, asking: dock.active === "question", editing: editing !== null });
  // Browser Ask can insert into a new draft before there is a thread to send follow-ups to.
  const publishes = card === null ? sideChatOf === undefined && !pending : !card.sideChatOf && sideChatOf === undefined;
  const publishKey = card ? threadKey(card.id, card.machine) : NEW_THREAD_COMPOSER;
  useEffect(() => {
    if (!publishes) return;
    return publishMainComposer(publishKey, {
      blocked: card ? followUpBlocked : webT("context.startFirst", undefined, locale),
      send: (text, options) =>
        cardRef.current
          ? followUpRef.current(
              cardRef.current,
              text,
              { ...(options?.contextRecords?.length ? { contextRecords: options.contextRecords } : {}), ...(options?.quotedMessage ? { quotedMessage: options.quotedMessage } : {}) },
            )
          : Promise.resolve(false),
      quote: (quote) => {
        if (typeRef.current.asking) return false;
        if (typeRef.current.editing) { toastManager.add({ type: "warning", title: webT("threadView.quoteFinishEdit") }); return true; }
        typeRef.current.setQuote(quote);
        requestAnimationFrame(() => inputRef.current?.focusAtEnd());
        return true;
      },
      focusAtEnd: () => inputRef.current?.focusAtEnd(),
      insert: (text) => {
        const typed = typeRef.current;
        typed.onInput(draftWithInsert(typed.draft, text));
        requestAnimationFrame(() => {
          inputRef.current?.focusAtEnd();
        });
      },
      replaceDraft: (text) => {
        typeRef.current.onInput(text);
        requestAnimationFrame(() => {
          inputRef.current?.focusAtEnd();
        });
      },
    });
  }, [publishes, publishKey, followUpBlocked]);
  // Route side-chat sends through the main composer so its dock, follow-up rules and outbox still apply.
  const mainComposer = useMainComposer(sideChatOf ? threadKey(sideChatOf.id, sideChatOf.machine) : null);
  const toMainBlocked = sideChatOf === undefined ? null : mainComposer === null ? t("threadView.mainNotOpen") : mainComposer.blocked;
  const [sendingToMain, setSendingToMain] = useState(false);
  const canSendToMain = sideChatOf !== undefined && !editing && composer.hasContent && toMainBlocked === null && !sendingToMain;
  // Stable, because a message with a key is sent later: the main thread may take no message any more by then.
  const passToMain = useStableCallback(async () => {
    if (!canSendToMain) {
      if (toMainBlocked !== null) setError(toMainBlocked);
      return;
    }
    const snapshot = composer.snapshotForSend();
    const text = composer.buildSubmitPayload(snapshot.text).trim();
    if (!mainComposer || !text) return;
    // Side-chat chips always go inline: past the host's message limit the send stops here with the reason.
    const inlineRefusal = pastedTextInlineSendRefusal(`${FROM_SIDE_CHAT_PREFIX} ${text}`, snapshot.largePastes, undefined, locale);
    if (inlineRefusal) {
      setError(inlineRefusal);
      return;
    }
    const unsupportedRemote = remoteThreadContextUnsupportedError(
      snapshot.contextRecords,
      remoteThreadContextSupported,
      locale,
    );
    if (unsupportedRemote) {
      setError(unsupportedRemote);
      return;
    }
    setSendingToMain(true);
    await (async () => {
      if (await mainComposer.send(`${FROM_SIDE_CHAT_PREFIX} ${text}`, { ...(snapshot.contextRecords.length > 0 ? { contextRecords: snapshot.contextRecords } : {}), ...(snapshot.quotedMessage ? { quotedMessage: quoteFor(sideChatOf.id, snapshot.quotedMessage, card?.id) } : {}) })) {
        setError(null);
        void noteSentSecrets(threadKey(sideChatOf.id, sideChatOf.machine), text).catch(() => undefined);
        composer.clearAfterSend(snapshot.text, snapshot.largePastes, snapshot.quotedMessage);
      }
    })().finally(() => { if (mounted.current) setSendingToMain(false); });
  });
  const sendToMain = () => {
    if (canSendToMain && inputRef.current?.holdForSecrets?.(undefined, () => void passToMain()) !== true) void passToMain();
  };
  const toMain = sideChatOf ? (
    // An icon button beside send (the side panel's composer is narrow); the name is in its aria-label.
    <button
      type="button"
      data-send-to-main=""
      aria-label={toMainBlocked ? webT("thread.sendToMainBlocked", { reason: toMainBlocked }, locale) : webT("thread.sendToMain", undefined, locale)}
      aria-disabled={!canSendToMain}
      onClick={sendToMain}
      className="cursor-pointer transition-colors hover:bg-black/[0.04] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring dark:hover:bg-white/[0.08]"
      style={{ alignItems: "center", background: "transparent", border: "0.5px solid var(--goat2-card-border, #E2E2E2)", borderRadius: 9999, display: "flex", flexShrink: 0, height: 28, justifyContent: "center", opacity: canSendToMain ? 1 : 0.4, padding: 0, width: 28 }}
    >
      <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true"><path d="M9 14L4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" /></svg>
    </button>
  ) : null;
  return { toMain };
}
