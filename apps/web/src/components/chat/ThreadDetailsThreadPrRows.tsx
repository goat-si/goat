// GOAT 2 seam (lane F, docs/PROVENANCE.md bridge table): v1 components/chat/ThreadDetailsThreadPrRows.tsx @916b5ccc1b2.
import type { MouseEvent } from "react";
import type { ScopedThreadRef } from "@goat2/contracts";
import type { EnvironmentProject, EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { useOpenPrLink } from "../../forge/openPullRequestLink.ts";
import { useQuietThreadShell } from "../../state/entities.ts";
import { ThreadDetailsPrRows } from "./ThreadDetailsPrRows.tsx";

/** Whether the rows below have a pull request to show from the thread shell alone. */
export function threadShellHasPullRequest(thread: EnvironmentThreadShell | null): boolean {
  if (!thread) return false;
  return (
    (thread.pullRequests?.length ?? 0) > 0 ||
    Boolean(thread.linkedPullRequest) ||
    Boolean(thread.branchPullRequest)
  );
}

export interface ThreadDetailsThreadPrRowsProps {
  readonly threadRef?: ScopedThreadRef;
  readonly project?: EnvironmentProject | null;
  readonly composerTarget?: unknown;
  readonly thread?: EnvironmentThreadShell | null;
  readonly pullRequests?: ReadonlyArray<PullRequestSummary>;
  readonly onOpen?: (event: MouseEvent<HTMLElement>) => void;
  readonly onOpenLink?: (event: MouseEvent<HTMLElement>, url: string) => void;
  readonly onOpenPullRequest?: (summary: PullRequestSummary) => void;
}

export function ThreadDetailsThreadPrRows(props: ThreadDetailsThreadPrRowsProps) {
  const quietShell = useQuietThreadShell(props.threadRef ?? null);
  const shell = props.thread ?? quietShell;
  const openPrLink = useOpenPrLink(props.threadRef);

  const links = shell?.pullRequests ?? [];
  const primaryLink = links[0] ?? null;
  const fallbackPr = shell?.linkedPullRequest ?? shell?.branchPullRequest ?? null;
  const number = primaryLink?.number ?? fallbackPr?.number;
  const url = primaryLink?.url ?? fallbackPr?.url;
  const title = primaryLink?.snapshot?.title ?? "";
  const state = primaryLink?.snapshot?.state;
  const hasExplicitPullRequests = (props.pullRequests?.length ?? 0) > 0;
  const cwd = props.project?.workspaceRoot ?? shell?.worktreePath ?? null;

  if (!hasExplicitPullRequests && number === undefined && !props.threadRef) {
    return null;
  }

  const handleOpenLink = props.onOpenLink ?? openPrLink;
  const handleOpen =
    props.onOpen ??
    (url ? (event: MouseEvent<HTMLElement>) => handleOpenLink(event, url) : undefined);

  return (
    <ThreadDetailsPrRows
      {...(props.threadRef ? { threadRef: props.threadRef } : {})}
      {...(props.project ? { project: props.project } : {})}
      {...(cwd ? { cwd } : {})}
      {...(props.pullRequests ? { pullRequests: props.pullRequests } : {})}
      {...(shell?.branch ? { currentBranch: shell.branch } : {})}
      links={links}
      currentLink={primaryLink}
      {...(number !== undefined ? { number } : {})}
      {...(number !== undefined
        ? {
            pr: {
              number,
              title,
              ...(url ? { url } : {}),
              ...(state ? { state } : {}),
            },
          }
        : {})}
      {...(url ? { openAriaLabel: url } : {})}
      onOpenLink={handleOpenLink}
      {...(handleOpen ? { onOpen: handleOpen } : {})}
      {...(props.onOpenPullRequest ? { onOpenPullRequest: props.onOpenPullRequest } : {})}
    />
  );
}
