import { useWebT } from "../../../../i18n/index.ts";
// Seam (lane F / Wave 6-W5): replaces v1 apps/web/src/components/chat/AssistantCitationChip.tsx @916b5ccc1b2.
// Renders accessible assistant citation embeds/chips (excerpt with highlighted quote, optional user comment,
// scroll-to-source when mounted or navigate to the cited thread via GOAT 2's router seam, and copy-quote action)
// without requiring v1's history-paging or composer comment-editor IPCs.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useRef, useState, type ReactNode } from "react";
import type { AssistantCitation, ResponseContextRecord } from "@goat/contracts";
import {
  assistantCitationLabel,
  serializeAssistantCitation,
} from "@goat/shared/assistantCitations";
import { useNavigate } from "@tanstack/react-router";
import { CheckIcon, CopyIcon, QuoteIcon } from "../../../components/solar";
import { ContextChip, ContextChipAction, ContextChipLabel } from "../../../components/ContextChip";
import { cn } from "../../../lib/utils";
import { textDirection } from "../../../textDirection";
import { HintTooltip } from "../../goat2/HintTooltip.tsx";

const flat = (text: string) => text.replace(/\s+/g, " ");

function findMountedCitationSource(citation: AssistantCitation): HTMLElement | null {
  if (typeof document === "undefined") return null;
  for (const element of document.querySelectorAll<HTMLElement>("[data-assistant-citation-source]")) {
    if (
      element.dataset.assistantCitationSource === citation.messageId &&
      element.dataset.assistantCitationThread === citation.threadId &&
      element.dataset.assistantCitationEnvironment === citation.environmentId
    ) {
      return element;
    }
  }
  return null;
}

function useCitationActions(citation: AssistantCitation) {
  const navigate = useNavigate();
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const openSource = () => {
    const mounted = findMountedCitationSource(citation);
    if (mounted) {
      mounted.scrollIntoView?.({ behavior: "smooth", block: "center" });
      return;
    }
    void navigate({
      to: `/${encodeURIComponent(citation.environmentId)}/${encodeURIComponent(citation.threadId)}`,
    });
  };

  const copyQuote = () => {
    const clipboard = typeof navigator !== "undefined" ? navigator.clipboard : undefined;
    if (!clipboard?.writeText) return;
    void clipboard.writeText(citation.text).then(
      () => {
        setCopied(true);
        if (timerRef.current !== null) clearTimeout(timerRef.current);
        timerRef.current = setTimeout(() => setCopied(false), 1_500);
      },
      () => {
        // Clipboard permission denied or unavailable; ignore gracefully.
      },
    );
  };

  const clearTimer = (node: HTMLElement | null) => {
    if (node !== null) return;
    const timer = timerRef.current;
    if (timer !== null) {
      clearTimeout(timer);
      timerRef.current = null;
    }
  };

  return { copied, openSource, copyQuote, clearTimer };
}

/**
 * The card a response shows inside a message. Clicking reveals the source message (or navigates
 * to its thread); a sibling button copies the quoted excerpt, and a user comment follows below.
 */
function ResponseCard({
  citation,
  copyMarkdown,
  cardCopyMarkdown = copyMarkdown,
  label,
  title,
  preview,
  comment,
  leading,
  trailing,
}: {
  readonly citation: AssistantCitation;
  readonly copyMarkdown: string;
  readonly cardCopyMarkdown?: string;
  readonly label: string;
  readonly title?: string | undefined;
  readonly preview: ReactNode;
  readonly comment?: string | undefined;
  readonly leading: boolean;
  readonly trailing: boolean;
}) {
  const t = useWebT();
  const { copied, openSource, copyQuote, clearTimer } = useCitationActions(citation);

  return (
    <span
      ref={clearTimer}
      data-assistant-citation-embed="true"
      data-markdown-copy={copyMarkdown}
      className={cn("block", !leading && "mt-[0.65rem]", !trailing && "mb-[0.65rem]")}
    >
      <span
        data-markdown-copy={cardCopyMarkdown}
        data-thread-find-ignore=""
        className="flex min-w-0 items-start gap-2 rounded-lg border border-border/60 bg-black/6 px-2.5 py-1.5 text-start text-sm text-muted-foreground dark:bg-black/35"
      >
        <button
          type="button"
          onClick={openSource}
          aria-label={label}
          className="flex min-w-0 flex-1 cursor-pointer items-start gap-1.5 rounded-sm bg-transparent p-0 text-start text-inherit no-underline transition-colors hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
        >
          <QuoteIcon aria-hidden="true" className="mt-0.5 size-3.5 shrink-0 opacity-70" />
          <span className="min-w-0 flex-1 wrap-break-word">
            {title ? (
              <span className="block truncate text-xs font-medium text-foreground/80" dir="auto">
                {title}
              </span>
            ) : null}
            <span className="line-clamp-2" dir={textDirection(citation.text)}>
              {preview}
            </span>
          </span>
        </button>
        <HintTooltip label={t(copied ? "settings.account.copiedAction" : "chat.copyQuote")}>
          <button
            type="button"
            onClick={copyQuote}
            aria-label={t(copied ? "chat.quoteCopied" : "chat.quoteCopy")}
            data-citation-copy-button="true"
            className="mt-0.5 inline-flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent/50 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
          >
            {copied ? (
              <CheckIcon aria-hidden="true" className="size-3.5 text-success" />
            ) : (
              <CopyIcon aria-hidden="true" className="size-3.5" />
            )}
          </button>
        </HintTooltip>
      </span>
      {comment ? (
        <span className="mt-1.5 block whitespace-pre-wrap" dir={textDirection(comment)}>
          {comment}
        </span>
      ) : null}
    </span>
  );
}

/** A passage quoted from a response, with its surrounding context and the user's comment. */
export function AssistantCitationEmbed({
  citation,
  leading = false,
  trailing = false,
}: {
  readonly citation: AssistantCitation;
  readonly leading?: boolean;
  readonly trailing?: boolean;
}) {
  const t = useWebT();
  const wholeResponse = citation.prefix === "" && citation.suffix === "";
  const { comment, ...quoted } = citation;
  return (
    <ResponseCard
      citation={citation}
      copyMarkdown={serializeAssistantCitation(citation)}
      cardCopyMarkdown={serializeAssistantCitation(quoted)}
      label={t("chat.goToQuote", { label: assistantCitationLabel(quoted) })}
      comment={comment}
      leading={leading}
      trailing={trailing}
      preview={
        wholeResponse ? (
          flat(citation.text)
        ) : (
          <>
            {citation.prefix ? `…${flat(citation.prefix)}` : null}
            <mark className="rounded-sm bg-foreground/12 px-0.5 text-foreground">
              {flat(citation.text)}
            </mark>
            {citation.suffix ? `${flat(citation.suffix)}…` : null}
          </>
        )
      }
    />
  );
}

/** The response a message replies to: its subagents, when it had any, and how it starts. */
export function ResponseReplyCard({
  record,
  copyMarkdown,
  leading = false,
  trailing = false,
}: {
  readonly record: ResponseContextRecord;
  readonly copyMarkdown: string;
  readonly leading?: boolean;
  readonly trailing?: boolean;
}) {
  const t = useWebT();
  return (
    <ResponseCard
      citation={record.citation}
      copyMarkdown={copyMarkdown}
      label={t("chat.goToReply", { label: record.label })}
      title={record.subagents?.map((subagent) => subagent.title).join(", ")}
      preview={flat(record.citation.text)}
      leading={leading}
      trailing={trailing}
    />
  );
}

/** Compact citation pill badge showing the citation label with source jump & copy actions. */
export function AssistantCitationChip({
  citation,
}: {
  readonly citation: AssistantCitation;
}) {
  const t = useWebT();
  const { copied, openSource, copyQuote, clearTimer } = useCitationActions(citation);
  const label = assistantCitationLabel(citation);

  return (
    <ContextChip
      ref={clearTimer}
      kind="citation"
      contentEditable={false}
      data-assistant-citation-chip="true"
      data-markdown-copy={serializeAssistantCitation(citation)}
    >
      <button
        type="button"
        onClick={openSource}
        className="inline-flex h-full min-w-0 cursor-pointer items-center gap-[0.33em] rounded-sm bg-transparent p-0 text-inherit no-underline focus-visible:outline-2 focus-visible:outline-foreground"
        aria-label={t("chat.viewCitation", { label })}
      >
        <QuoteIcon aria-hidden="true" />
        <ContextChipLabel className="max-w-[16em]" dir={textDirection(label)}>
          {label}
        </ContextChipLabel>
      </button>
      <ContextChipAction
        aria-label={t(copied ? "chat.quoteCopied" : "chat.quoteCopy")}
        data-citation-copy-button="true"
        onClick={copyQuote}
      >
        {copied ? <CheckIcon aria-hidden="true" /> : <CopyIcon aria-hidden="true" />}
      </ContextChipAction>
    </ContextChip>
  );
}
