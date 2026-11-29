// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/SkillInlineText.tsx @916b5cc. No skill chips in GOAT 2: the text stays as written.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ReactNode } from "react";

export function renderSkillInlineMarkdownChildren(children: ReactNode, _skills: ReadonlyArray<unknown>, _threadRef: unknown): ReactNode {
  return children;
}
