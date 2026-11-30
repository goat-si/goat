// Seam (lane F, wp7 / Wave 2C): replaces v1 apps/web/src/components/chat/MarkdownThreadLink.tsx @916b5cc.
// Resolves the target thread title from GOAT 2's card store (useThreadShell) and navigates to that thread
// via GOAT 2's v1 router navigator on click.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { scopeThreadRef } from "@goat/client-runtime/environment";
import type { EnvironmentId, ThreadId } from "@goat/contracts";
import { formatThreadLink, percentDecodedThreadLinkId } from "@goat/shared/threadLinks";
import { useNavigate } from "@tanstack/react-router";
import { useThreadShell } from "../../state/entities.ts";

export function MarkdownThreadLink(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly label: string;
  readonly markdown: string;
}) {
  const navigate = useNavigate();
  const decodedId = percentDecodedThreadLinkId(props.threadId);
  const written = useThreadShell(scopeThreadRef(props.environmentId, props.threadId));
  const decoded = useThreadShell(
    written === null && decodedId !== null ? scopeThreadRef(props.environmentId, decodedId) : null,
  );
  const thread = written ?? decoded;
  const resolvedId = thread?.id ?? decodedId ?? props.threadId;
  const title = thread?.title.trim() || props.label || resolvedId;
  const copyMarkdown = formatThreadLink(resolvedId, title);

  const handleOpen = () => {
    void navigate({
      to: `/${encodeURIComponent(props.environmentId)}/${encodeURIComponent(resolvedId)}`,
    });
  };

  return (
    <button
      type="button"
      data-markdown-thread-link={resolvedId}
      data-markdown-copy={copyMarkdown}
      title={`Open thread: ${title}`}
      onClick={handleOpen}
      className="inline-flex max-w-full items-center gap-1 rounded-md border border-border/70 bg-muted/50 px-1.5 py-0.5 text-[0.88em] font-medium text-foreground transition-colors hover:bg-muted focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring align-baseline"
    >
      <span className="truncate">{title}</span>
    </button>
  );
}
