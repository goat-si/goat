// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/MarkdownFileLink.tsx @916b5cc. Opening workspace files is a Part 3 host feature: a file link shows its label as inline code text, with no chip actions.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { memo, type ReactNode } from "react";

export const MarkdownFileLink = memo(function MarkdownFileLink(props: {
  readonly label: ReactNode;
  readonly onOpenInPanel?: ((path: string) => void) | undefined;
} & Record<string, unknown>) {
  return <code>{props.label}</code>;
});
