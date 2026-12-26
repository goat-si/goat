// Seam for v1 apps/web/src/composerHandleContext.ts (goat 916b5ccc1b2).
// Bridges GOAT 2's published main composer (threads/mainComposer.ts) into v1's ComposerHandleContext
// so Files tree "Add to chat", AssistantSelectionToolbar quote-reply, and Reply-to-Response insert
// directly into the active thread's composer and focus it.
import { createContext, createElement, use, type ReactNode } from "react";
import type { QuotedMessage } from "@goat2/contracts-rs";
import { useMainComposer, type MainComposerSend } from "./threads/mainComposer.ts";

export interface ComposerHandle {
  readonly focusAtEnd: () => void;
  /** Puts the quoted message above the composer's text; false when the composer cannot take it now. */
  readonly replyToResponse: (quote: QuotedMessage) => boolean;
  /** v1 ChatComposerHandle.insertTextAtEnd (the Files tree's "Add to chat"); false when the composer cannot take it. */
  readonly insertTextAtEnd: (text: string, options?: { readonly ensureLeadingBoundary?: boolean }) => boolean;
}

export type ComposerHandleRef = { readonly current: ComposerHandle | null };

export const ComposerHandleContext = createContext<ComposerHandleRef | null>(null);

export function useComposerHandleContext(): ComposerHandleRef | null {
  return use(ComposerHandleContext);
}

const ACTIVE_COMPOSER_SELECTORS = [
  '[data-chat-column] [data-chat-composer-area] [data-goat2-composer-editor="true"]',
  '[data-chat-column] [data-chat-composer-area] [role="textbox"]',
  '[data-chat-column] [data-chat-composer-area] textarea',
  '[data-chat-column] [data-goat2-composer-editor="true"]',
  '[data-chat-column] [role="textbox"]',
  '[data-chat-column] textarea.goat2-input',
  '[data-chat-column] textarea',
  '[data-goat2-composer-editor="true"]',
  "textarea.goat2-input",
] as const;

export function queryActiveComposerInput(): HTMLElement | null {
  if (typeof document === "undefined") return null;
  for (const selector of ACTIVE_COMPOSER_SELECTORS) {
    for (const candidate of document.querySelectorAll<HTMLElement>(selector)) {
      if (!candidate.closest("[data-side-chat-surface]")) return candidate;
    }
  }
  return null;
}

function focusActiveComposerInput(): void {
  const input = queryActiveComposerInput();
  if (!input) return;
  input.focus();
  if (input instanceof HTMLTextAreaElement) {
    input.setSelectionRange(input.value.length, input.value.length);
  }
}

export function createMainComposerHandle(composer: MainComposerSend): ComposerHandle {
  return {
    focusAtEnd: () => {
      if (composer.focusAtEnd) {
        composer.focusAtEnd();
        return;
      }
      focusActiveComposerInput();
    },
    insertTextAtEnd: (text) => {
      if (!text) return false;
      composer.insert(text);
      return true;
    },
    replyToResponse: (quote) => composer.quote?.(quote) ?? false,
  };
}

/**
 * Tracks the live ComposerHandleRef for a thread's published main composer (null when no composer is active).
 * Emits a new ref object when availability changes so memoized ComposerHandleContext consumers re-render.
 */
export function useThreadComposerHandleRef(threadId: string | null): ComposerHandleRef {
  const mainComposer = useMainComposer(threadId);
  const handle = (mainComposer ? createMainComposerHandle(mainComposer) : null);
  return ({ current: handle });
}

export function ThreadComposerHandleProvider(props: {
  readonly threadId: string | null;
  readonly children: ReactNode;
}) {
  const handleRef = useThreadComposerHandleRef(props.threadId);
  return createElement(ComposerHandleContext.Provider, { value: handleRef }, props.children);
}
