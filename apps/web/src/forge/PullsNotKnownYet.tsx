// What the pull request list shows while an answer it needs has not arrived: whether this host has pull requests
// (host_status), or which projects it has. Not known is neither "no projects" nor "not enabled".
import { PullRequestGlyph } from "../components/pullRequest/pullRequestIcons";
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "../components/ui/empty";
import type { HostClient } from "../host/client.ts";
import { useHostConnectionEpoch } from "../host/useHostConnectionEpoch.ts";
import { useWebT } from "../i18n/index.ts";
import { PullRequestListSkeleton } from "./V1PullRequestsRow.tsx";

export function PullsNotKnownYet({ client }: { readonly client: HostClient | null }) {
  const webT = useWebT();
  const connected = useHostConnectionEpoch(client) >= 0;
  if (connected) return <PullRequestListSkeleton />;
  return (
    <Empty data-pulls-offline="" role="status">
      <EmptyMedia variant="icon"><PullRequestGlyph.pullRequest /></EmptyMedia>
      <EmptyHeader>
        <EmptyTitle>{webT("context.offline")}</EmptyTitle>
        <EmptyDescription>{webT("pulls.offlineDescription")}</EmptyDescription>
      </EmptyHeader>
    </Empty>
  );
}
