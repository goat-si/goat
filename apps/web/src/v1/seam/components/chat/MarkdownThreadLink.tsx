// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/MarkdownThreadLink.tsx @916b5cc. A thread link shows its label (thread chips need v1's thread lookup).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, ThreadId } from "@goat/contracts";

export function MarkdownThreadLink(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly label: string;
  readonly markdown: string;
}) {
  return <span>{props.label}</span>;
}
