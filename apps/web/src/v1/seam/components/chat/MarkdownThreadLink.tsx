// Seam (lane F, wp7 / Wave 2C / G25-5): replaces v1 apps/web/src/components/chat/MarkdownThreadLink.tsx @916b5cc.
// - Standard `goat-thread://v1/<id>` links resolve the target thread title from GOAT 2's card store (useThreadShell)
//   and navigate to that thread via GOAT 2's v1 router navigator on click.
// - Antigravity `conversation://<uuid>` links render as Light/Dark theme-aware interactive conversation chips and
//   resolve deterministically: matching thread card -> matching subagent -> Right Panel Agents tab -> calm info toast.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useSyncExternalStore } from "react";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { EnvironmentId, ThreadId } from "@goat/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";
import {
  formatConversationLink,
  formatThreadLink,
  parseConversationLinkHref,
  parseScopedThreadLinkToken,
  percentDecodedThreadLinkId,
} from "@goat/shared/threadLinks";
import { useNavigate } from "@tanstack/react-router";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { toastManager } from "../../../components/ui/toast.tsx";
import {
  CONVERSATION_UNLINKED_TOAST_TITLE,
  resolveConversationLink,
} from "../../goat2/timeline/conversationLinks.ts";
import { useTimelineConversationLink } from "../../goat2/timeline/threadContext.ts";
import { useThreadShell } from "../../state/entities.ts";

const EMPTY_CARDS: Readonly<Record<string, ThreadCard>> = {};
const NO_SUBSCRIBE = () => () => {};
const READ_EMPTY_CARDS = () => EMPTY_CARDS;

function MarkdownStandardThreadLink(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly label: string;
}) {
  const navigate = useNavigate();
  const scoped = parseScopedThreadLinkToken(props.threadId);
  const targetEnvId = scoped ? EnvironmentId.make(scoped.host) : props.environmentId;
  const rawThreadId = scoped ? ThreadId.make(scoped.threadId) : props.threadId;
  const decodedId = percentDecodedThreadLinkId(rawThreadId);
  const written = useThreadShell(scopeThreadRef(targetEnvId, rawThreadId));
  const decoded = useThreadShell(
    written === null && decodedId !== null ? scopeThreadRef(targetEnvId, decodedId) : null,
  );
  const thread = written ?? decoded;
  const resolvedId = thread?.id ?? decodedId ?? rawThreadId;
  const displayLabel = props.label.replace(/^Thread:\s+/, "");
  const title = thread?.title.trim() || displayLabel || resolvedId;
  const copyMarkdown = scoped
    ? `[Thread: ${title}](thread:${encodeURIComponent(scoped.host)}:${encodeURIComponent(resolvedId)})`
    : formatThreadLink(resolvedId, title);

  const handleOpen = () => {
    void navigate({
      to: `/${encodeURIComponent(targetEnvId)}/${encodeURIComponent(resolvedId)}`,
    });
  };

  return (
    <button
      type="button"
      data-markdown-thread-link={resolvedId}
      data-markdown-thread-host={scoped?.host}
      data-markdown-copy={copyMarkdown}
      title={`Open thread: ${title}`}
      onClick={handleOpen}
      className="inline-flex max-w-full items-center gap-1 rounded-md border border-border/70 bg-muted/50 px-1.5 py-0.5 text-[0.88em] font-medium text-foreground transition-colors hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring align-baseline"
    >
      <span className="truncate">{title}</span>
    </button>
  );
}

function MarkdownConversationLink(props: {
  readonly environmentId: EnvironmentId;
  readonly rawToken: string;
  readonly conversationId: string;
  readonly label: string;
}) {
  const navigate = useNavigate();
  const client = useOptionalHostClient();
  const timelineContext = useTimelineConversationLink();
  const cards = useSyncExternalStore(
    client ? client.subscribe : NO_SUBSCRIBE,
    client ? () => client.getSnapshot().state.cards : READ_EMPTY_CARDS,
    READ_EMPTY_CARDS,
  );

  const subagents = timelineContext?.subagents ?? [];
  const resolution = resolveConversationLink({
    conversationId: props.conversationId,
    cards,
    subagents,
    canOpenAgentsPanel: timelineContext?.onOpenAgentsPanel !== undefined,
  });

  const hasExplicitLabel =
    props.label.trim().length > 0 && props.label.trim().toLowerCase() !== props.rawToken;
  const resolvedTitle =
    resolution.kind === "thread" || resolution.kind === "subagent" ? resolution.title : null;
  const displayLabel = hasExplicitLabel
    ? props.label
    : (resolvedTitle ?? props.conversationId.slice(0, 8));
  const copyMarkdown = formatConversationLink(props.conversationId, displayLabel);

  const tooltip =
    resolution.kind === "thread"
      ? `Open thread: ${resolution.title ?? resolution.threadId}`
      : resolution.kind === "subagent"
        ? `Open subagent: ${resolution.title ?? props.conversationId}`
        : resolution.kind === "agents_panel"
          ? `Show subagents (${props.conversationId})`
          : `Subagent conversation: ${props.conversationId}`;

  const handleOpen = () => {
    if (resolution.kind === "thread") {
      if (timelineContext?.onOpenThread) {
        timelineContext.onOpenThread(resolution.threadId);
      } else {
        void navigate({
          to: `/${encodeURIComponent(props.environmentId)}/${encodeURIComponent(resolution.threadId)}`,
        });
      }
      return;
    }
    if (resolution.kind === "subagent") {
      timelineContext?.onOpenAgentsPanel?.(resolution.agentKey);
      return;
    }
    if (resolution.kind === "agents_panel") {
      timelineContext?.onOpenAgentsPanel?.();
      return;
    }
    toastManager.add({
      type: "info",
      title: CONVERSATION_UNLINKED_TOAST_TITLE,
    });
  };

  return (
    <button
      type="button"
      data-markdown-conversation-link={props.conversationId}
      data-markdown-copy={copyMarkdown}
      title={tooltip}
      onClick={handleOpen}
      className="inline-flex max-w-full cursor-pointer items-center gap-1 rounded-md border border-border/70 bg-muted/50 px-1.5 py-0.5 text-[0.88em] font-medium text-foreground transition-colors hover:border-border hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring align-baseline"
    >
      <svg
        width="12"
        height="12"
        viewBox="0 0 16 16"
        fill="none"
        aria-hidden="true"
        className="shrink-0 text-muted-foreground"
      >
        <path
          d="M2.5 3.75A1.75 1.75 0 0 1 4.25 2h7.5A1.75 1.75 0 0 1 13.5 3.75v5.5A1.75 1.75 0 0 1 11.75 11H6.5l-3 2.5V11H4.25A1.75 1.75 0 0 1 2.5 9.25v-5.5Z"
          stroke="currentColor"
          strokeWidth="1.3"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
      <span className="truncate">{displayLabel}</span>
    </button>
  );
}

export function MarkdownThreadLink(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly label: string;
  readonly markdown: string;
}) {
  const conversationId = parseConversationLinkHref(props.threadId);
  if (conversationId !== null) {
    return (
      <MarkdownConversationLink
        environmentId={props.environmentId}
        rawToken={props.threadId}
        conversationId={conversationId}
        label={props.label}
      />
    );
  }
  return (
    <MarkdownStandardThreadLink
      environmentId={props.environmentId}
      threadId={props.threadId}
      label={props.label}
    />
  );
}
