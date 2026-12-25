// Quoted replies on web: building the quote of a message, and the quote a saved message shows. The words come from
// @goat2/client/quoted-reply, which every client shares.
import type { QuotedMessageView } from "@goat2/contracts";
import type { QuotedMessage } from "@goat2/contracts-rs";
import { fallbackText, isSlashCommand, QUOTE_SELECTION_MAX, quoteExcerpt, splitLegacyQuote, withoutControls } from "@goat2/client/quoted-reply";
import { threadKeyParts } from "../host/threadIdentity.ts";

const LABEL_MAX = 200;

const clean = (text: string): string => withoutControls(text.replace(/\r\n?/g, "\n"));

const head = (text: string, max: number): string => (text.length <= max ? text : [...text].slice(0, max).join(""));

export interface QuoteSource {
  /** The message's Markdown. */
  readonly markdown: string;
  /** The part of it the person selected, when they quoted a part. */
  readonly selected?: string | undefined;
  /** The host's own id of the message. */
  readonly messageId: string;
  readonly authorKind: NonNullable<QuotedMessage["authorKind"]>;
  readonly authorLabel?: string | undefined;
  readonly authorBotId?: string | undefined;
  /** The thread that holds the message, when it is not the one the reply goes to. */
  readonly sourceThreadId?: string | undefined;
}

export function quoteMessage(source: QuoteSource): QuotedMessage {
  const selected = head(clean(source.selected ?? "").trim(), QUOTE_SELECTION_MAX);
  const label = head(clean(source.authorLabel ?? "").replace(/\s+/g, " ").trim(), LABEL_MAX);
  return {
    excerpt: quoteExcerpt(selected || source.markdown),
    messageId: source.messageId,
    ...(selected ? { selectedText: selected } : {}),
    ...(label ? { authorLabel: label } : {}),
    authorKind: source.authorKind,
    ...(source.authorBotId ? { authorBotId: source.authorBotId } : {}),
    ...(source.sourceThreadId ? { sourceThreadId: source.sourceThreadId } : {}),
  };
}

/** A person's message as shown: its quote apart from their words, also when it was saved as a > block above them. */
export function shownQuote(
  text: string,
  quote: QuotedMessage | undefined,
  hasAttachments: boolean,
): { readonly text: string; readonly quotedMessage?: QuotedMessageView } {
  // The model gets no quote with a command, also when a queued message was changed into one.
  if (quote) return isSlashCommand(text) ? { text } : { text, quotedMessage: quote };
  const legacy = splitLegacyQuote(text, hasAttachments);
  if (!legacy) return { text };
  return { text: legacy.body, quotedMessage: { excerpt: legacy.excerpt, selectedText: legacy.quoted, legacy: true } };
}

/** The quote as another thread receives it: it names the thread that holds the message, unless that is the receiver. */
export function quoteFor(receiver: string, quote: QuotedMessage, from: string | undefined): QuotedMessage {
  const { sourceThreadId, ...rest } = quote;
  const source = sourceThreadId ?? from;
  return source === undefined || source === receiver ? rest : { ...rest, sourceThreadId: source };
}

/** Words that join a draft with the quote in kept. A draft holds one quote, so another one is written above its own words. */
export function wordsBeside(kept: QuotedMessage | undefined, quote: QuotedMessage | undefined, text: string): string {
  if (!kept || !quote) return text;
  const same = kept.messageId === quote.messageId && kept.excerpt === quote.excerpt && kept.selectedText === quote.selectedText;
  return same ? text : fallbackText(quote, text);
}

const placeOf = (key: string) => threadKeyParts(key) ?? { threadId: key, nodeId: undefined };

/** The quote with the thread of its message, for the stash, which every chat shares. key is the chat's threadKey. */
export function quoteLeaving(key: string | null, quote: QuotedMessage): QuotedMessage {
  if (key === null || quote.messageId === undefined) return quote;
  const at = placeOf(key);
  const machine = quote.sourceMachineId ?? at.nodeId;
  return { ...quote, sourceThreadId: quote.sourceThreadId ?? at.threadId, ...(machine === undefined ? {} : { sourceMachineId: machine }) };
}

/** A quote out of the stash as the chat with this threadKey sends it. */
export function quoteArriving(key: string | null, quote: QuotedMessage): QuotedMessage {
  if (key === null) return quote;
  const at = placeOf(key);
  const { messageId, sourceThreadId, sourceMachineId, ...words } = quote;
  if (sourceMachineId === at.nodeId) {
    const { sourceMachineId: _here, ...rest } = quote;
    return quoteFor(at.threadId, rest, undefined);
  }
  // Another machine cannot name a message of this one, which has no machine id here.
  return sourceMachineId === undefined && sourceThreadId !== undefined ? words : quote;
}

const PROMPT_BLOCK = "\n\n<quoted_message ";

/** A projected user message with its quote. An engine's echo of the turn ends with the block the host wrote for the model,
 * which is not part of the message. Only a person's own message is read for a quote saved in its text. */
export function withQuote<T extends Record<string, unknown>>(item: T, quote: QuotedMessage | undefined): T {
  const raw = typeof item["text"] === "string" ? item["text"] : "";
  const at = item["creationSource"] === "provider" && raw.trimEnd().endsWith("</quoted_message>") ? raw.indexOf(PROMPT_BLOCK) : -1;
  const text = at < 0 ? raw : raw.slice(0, at);
  const own = item["createdBy"] !== "agent" && item["createdBy"] !== "system";
  const attachments = item["attachments"];
  if (!quote && !own) return at < 0 ? item : { ...item, text };
  return { ...item, ...shownQuote(text, quote, Array.isArray(attachments) && attachments.length > 0) };
}

/** The whole stored quote, for when its message is not on screen. */
export const storedQuoteText = (quote: QuotedMessageView): string =>
  quote.legacy ? quote.excerpt : (quote.selectedText ?? quote.excerpt);

export function sanitizeQuotedMessage(raw: unknown): QuotedMessage | undefined {
  if (typeof raw !== "object" || raw === null) return undefined;
  const { excerpt, authorKind, ...rest } = raw as Record<string, unknown>;
  if (typeof excerpt !== "string" || excerpt === "") return undefined;
  const text = (key: string) => {
    const value = rest[key];
    return typeof value === "string" && value !== "" ? { [key]: value } : {};
  };
  return {
    excerpt,
    ...text("messageId"),
    ...text("selectedText"),
    ...text("authorLabel"),
    ...(authorKind === "person" || authorKind === "bot" || authorKind === "agent" ? { authorKind } : {}),
    ...text("authorBotId"),
    ...text("sourceThreadId"),
    ...text("sourceMachineId"),
  };
}
