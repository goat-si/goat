// Seam for v1 apps/web/src/composerHandleContext.ts (goat 916b5ccc1b2).
// Bridges GOAT 2's published main composer (threads/mainComposer.ts) into v1's ComposerHandleContext
// so Files tree "Add to chat", AssistantSelectionToolbar quote-reply, and Reply-to-Response insert
// directly into the active thread's composer and focus it.
import { createContext, createElement, use, useMemo, type ReactNode } from "react";
import { useMainComposer, type MainComposerSend } from "../../threads/mainComposer.ts";

export interface ComposerHandle {
  readonly focusAtEnd: () => void;
  /** Inserts a formatted quote for an assistant response or citation into the composer; returns false when unavailable. */
  readonly replyToResponse: (response: unknown) => boolean;
  /** v1 ChatComposerHandle.insertTextAtEnd (the Files tree's "Add to chat"); false when the composer cannot take it. */
  readonly insertTextAtEnd: (text: string, options?: { readonly ensureLeadingBoundary?: boolean }) => boolean;
}

export type ComposerHandleRef = { readonly current: ComposerHandle | null };

export const ComposerHandleContext = createContext<ComposerHandleRef | null>(null);

export function useComposerHandleContext(): ComposerHandleRef | null {
  return use(ComposerHandleContext);
}

/** Formats selected or referenced assistant prose as a calm Markdown blockquote for the composer. */
export function formatQuotedMarkdownBlock(rawText: string): string {
  const normalized = rawText.replace(/\r\n?/g, "\n").trim();
  if (normalized.length === 0) return "";
  const quoted = normalized
    .split("\n")
    .map((line) => (line.length > 0 ? `> ${line}` : ">"))
    .join("\n");
  return `${quoted}\n\n`;
}

/** Extracts plain quote text from a v1 ResponseContextRecord, AssistantCitation, or string payload. */
export function extractQuotedReplyText(response: unknown): string | null {
  if (typeof response === "string") {
    const trimmed = response.trim();
    return trimmed.length > 0 ? trimmed : null;
  }
  if (typeof response !== "object" || response === null) return null;
  const record = response as {
    readonly text?: unknown;
    readonly citation?: { readonly text?: unknown } | null;
  };
  if (typeof record.citation?.text === "string" && record.citation.text.trim().length > 0) {
    return record.citation.text.trim();
  }
  if (typeof record.text === "string" && record.text.trim().length > 0) {
    return record.text.trim();
  }
  return null;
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

function readActiveComposerDraft(): string {
  const input = queryActiveComposerInput();
  if (!input) return "";
  if (input instanceof HTMLTextAreaElement) return input.value;
  return input.textContent ?? "";
}

/** Formats a quoted Markdown block so it always starts at column 0 of a new line when appended to a non-empty draft. */
export function formatQuotedReplyInsert(rawText: string, existingDraft = ""): string {
  const block = formatQuotedMarkdownBlock(rawText);
  if (!block) return "";
  if (existingDraft.trim().length === 0) return block;
  if (existingDraft.endsWith("\n\n")) return block;
  if (existingDraft.endsWith("\n")) return `\n${block}`;
  return `\n\n${block}`;
}

export function createMainComposerHandle(
  composer: MainComposerSend,
  options?: { readonly readDraft?: () => string },
): ComposerHandle {
  const readDraft = options?.readDraft ?? composer.getDraft ?? readActiveComposerDraft;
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
    replyToResponse: (response) => {
      const quotedText = extractQuotedReplyText(response);
      if (!quotedText) return false;
      const formatted = formatQuotedReplyInsert(quotedText, readDraft());
      if (!formatted) return false;
      composer.insert(formatted);
      return true;
    },
  };
}

/**
 * Tracks the live ComposerHandleRef for a thread's published main composer (null when no composer is active).
 * Emits a new ref object when availability changes so memoized ComposerHandleContext consumers re-render.
 */
export function useThreadComposerHandleRef(threadId: string | null): ComposerHandleRef {
  const mainComposer = useMainComposer(threadId);
  const handle = useMemo(
    () => (mainComposer ? createMainComposerHandle(mainComposer) : null),
    [mainComposer],
  );
  return useMemo<ComposerHandleRef>(() => ({ current: handle }), [handle]);
}

export function ThreadComposerHandleProvider(props: {
  readonly threadId: string | null;
  readonly children: ReactNode;
}) {
  const handleRef = useThreadComposerHandleRef(props.threadId);
  return createElement(ComposerHandleContext.Provider, { value: handleRef }, props.children);
}
