// GOAT 2 seam: the person's explicit watch on a thread's linked pull request (watch_thread_pull_request), in the
// pull request popover beside Unlink. The watch state comes from the thread card (ThreadCardPullRequest.watching), so
// a watch started anywhere (an agent, another window, the phone) shows here. Same words as the phone's link menu.
import { useState } from "react";
import type { PullRequestSummary, ThreadCardPullRequest } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";
import { useWebT } from "../../../../i18n/index.ts";
import { localizeHostError } from "../../../../i18n/hostErrors";
import { Button } from "../../../components/ui/button";
import { toastManager } from "../../../components/ui/toast";
import { summaryToRef } from "./forgePort.ts";

type CardPullRequest = Pick<ThreadCardPullRequest, "host" | "repository" | "number"> & { readonly watching?: boolean | undefined };

/** Whether the card says the person watches this pull request on the thread. */
export function cardWatchesPullRequest(cardPullRequests: ReadonlyArray<CardPullRequest> | undefined, summary: Pick<PullRequestSummary, "host" | "repository" | "number">): boolean {
  return (cardPullRequests ?? []).some((pr) =>
    pr.number === summary.number &&
    pr.host.toLowerCase() === summary.host.toLowerCase() &&
    pr.repository.toLowerCase() === summary.repository.toLowerCase() &&
    pr.watching === true);
}

export function V1ThreadPrWatchButton({
  client,
  threadId,
  summary,
  watching,
}: {
  readonly client: HostClient | null;
  readonly threadId: string;
  readonly summary: PullRequestSummary;
  readonly watching: boolean;
}) {
  const webT = useWebT();
  const [pending, setPending] = useState(false);
  // Starting a watch needs an open pull request; a watch already running can always be stopped.
  if (!client || (!watching && summary.state !== "open")) return null;
  const toggle = async () => {
    if (pending) return;
    setPending(true);
    const result = await client.setThreadPullRequestWatch({ threadId, pullRequest: summaryToRef(summary), watching: !watching, url: summary.url });
    setPending(false);
    if (!result.ok) {
      toastManager.add({
        type: "error",
        title: webT(watching ? "threadPr.unwatchFailed" : "threadPr.watchFailed"),
        description: result.error ? localizeHostError(result.error.message) : undefined,
      });
    }
  };
  return (
    <Button
      size="xs"
      variant="ghost"
      data-thread-pr-watch=""
      aria-pressed={watching}
      disabled={pending || client.getSnapshot().connection !== "open"}
      onClick={() => void toggle()}
    >
      {webT(watching ? "threadPr.stopWatching" : "threadPr.watch")}
    </Button>
  );
}
