import type { QuotedMessage } from "@goat2/contracts-rs";

import type { ComposerHandleRef } from "../../composerHandleContext";
import { useStableCallback } from "../../hooks/useStableCallback";

/** Key handles by form so Reply targets the adjacent composer even when two columns show the same thread. */
const handles = new WeakMap<Element, ComposerHandleRef>();

export function useComposerReplyTarget(
  formRef: { current: HTMLFormElement | null },
  handleRef: ComposerHandleRef,
) {
  return useStableCallback((form: HTMLFormElement | null) => {
    formRef.current = form;
    if (!form) return;
    handles.set(form, handleRef);
    return () => {
      handles.delete(form);
      formRef.current = null;
    };
  });
}

export type ReplyOutcome = "replying" | "refused" | "no-composer";

/** Hands a reply to the composer in the same chat column as `element`. */
export function replyFromTimeline(element: Element, quote: QuotedMessage): ReplyOutcome {
  const form = element
    .closest("[data-chat-column]")
    ?.querySelector('[data-chat-composer-form="true"]');
  const handle = form ? handles.get(form)?.current : null;
  if (!handle) return "no-composer";
  return handle.replyToResponse(quote) ? "replying" : "refused";
}
