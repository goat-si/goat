// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/pullRequest/PullRequestLinkPreview.tsx @916b5cc. No pull request previews in GOAT 2: the plain link shows.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ReactNode } from "react";

export function PullRequestLinkPreview(props: {
  readonly link: ReactNode;
  readonly onOpenPullRequest?: (targetUrl: string) => unknown;
  readonly onOpenFallback?: (targetUrl: string) => unknown;
} & Record<string, unknown>) {
  return <>{props.link}</>;
}
