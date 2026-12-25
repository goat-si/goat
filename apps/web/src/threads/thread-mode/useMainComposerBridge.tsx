import { noteSentSecrets } from "../../composer/composerSecretUi.ts";
import { useLatestRef } from "../../lib/useLatest.ts";
// The link between a main thread's composer and its side chat (split from ThreadMode.tsx).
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
import type { HostSnapshot } from "../../host/client.ts";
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
  // A main thread's composer publishes its follow-up path for its side chat's Send to main thread, with the reason it
  // could not send a follow-up now: its Send answers an open question instead, a model change is still pending, or an
  // open approval cannot be declined while the host is not connected.
  const followUpBlocked = dock.active === "question" ? t("threadView.mainAnswerFirst")
    : modelPending ? t("threadView.mainModelPending")
    : dock.active === "approval" && snap.connection !== "open" ? t("threadView.mainApprovalOffline")
    : null;
  const followUpRef = useLatestRef(followUp);
  const cardRef = useLatestRef(card);
  // Ask's insert goes through the same path as typing (dock.onInput), so an open question's typed answer follows it.
  const typeRef = useLatestRef({ draft, onInput: dock.onInput, setQuote: composer.setQuotedMessage, asking: dock.active === "question", editing: editing !== null });
  // The new-thread page publishes too (under NEW_THREAD_COMPOSER), so a Browser tab's Ask can start a thread about a page;
  // it has no thread to follow up yet, so its send never goes out (only a real thread's composer is asked to send).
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
      // P3-B Ask: the text joins the draft and the composer takes focus with the caret at the end.
      insert: (text) => {
        const typed = typeRef.current;
        typed.onInput(draftWithInsert(typed.draft, text));
        requestAnimationFrame(() => {
          inputRef.current?.focusAtEnd();
        });
      },
      // Wave B-2 "Edit from here": replaces the draft with the chosen message and focuses the composer.
      replaceDraft: (text) => {
        typeRef.current.onInput(text);
        requestAnimationFrame(() => {
          inputRef.current?.focusAtEnd();
        });
      },
    });
  }, [publishes, publishKey, followUpBlocked]);
  // "Send to main thread" (owner, P3-T wp5b; v1 has none): the typed text goes to the main thread as one input, prefixed,
  // through the main thread's own composer path (mainComposer.ts): its dock first, then its follow-up rule, through the
  // same outbox. The button is disabled, with the main composer's reason, whenever that composer could not send.
  const mainComposer = useMainComposer(sideChatOf ? threadKey(sideChatOf.id, sideChatOf.machine) : null);
  const toMainBlocked = sideChatOf === undefined ? null : mainComposer === null ? t("threadView.mainNotOpen") : mainComposer.blocked;
  const [sendingToMain, setSendingToMain] = useState(false);
  const canSendToMain = sideChatOf !== undefined && !editing && composer.hasContent && toMainBlocked === null && !sendingToMain;
  const sendToMain = async () => {
    const snapshot = composer.snapshotForSend();
    const text = composer.buildSubmitPayload(snapshot.text).trim();
    if (!canSendToMain || !mainComposer || !text) return;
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
  };
  const toMain = sideChatOf ? (
    // An icon button beside send (the side panel's composer is narrow); the name is in its aria-label.
    <button
      type="button"
      data-send-to-main=""
      aria-label={toMainBlocked ? webT("thread.sendToMainBlocked", { reason: toMainBlocked }, locale) : webT("thread.sendToMain", undefined, locale)}
      aria-disabled={!canSendToMain}
      onClick={() => void sendToMain()}
      className="cursor-pointer transition-colors hover:bg-black/[0.04] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring dark:hover:bg-white/[0.08]"
      style={{ alignItems: "center", background: "transparent", border: "0.5px solid var(--goat2-card-border, #E2E2E2)", borderRadius: 9999, display: "flex", flexShrink: 0, height: 28, justifyContent: "center", opacity: canSendToMain ? 1 : 0.4, padding: 0, width: 28 }}
    >
      <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true"><path d="M9 14L4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11" fill="none" stroke="var(--goat2-ink, #0D0D0D)" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" /></svg>
    </button>
  ) : null;
  return { toMain };
}
