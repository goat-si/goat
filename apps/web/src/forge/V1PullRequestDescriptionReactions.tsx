import { useWebT, webT } from "../i18n/index";
import { useContext, useEffect, useState } from "react";
import type { PullRequestActivity, PullRequestRef } from "@goat2/contracts-rs";
import { ReadOnlyReactions } from "../components/pullRequest/PullRequestTimelineTab";
import { PullRequestReactionBar } from "../components/pullRequest/PullRequestReactions";
import { PullRequestDiscussionContext } from "../components/pullRequest/PullRequestDiscussionContext";
import { Button } from "../components/ui/button";
import type { ForgePort } from "./forgePort";
import { localizeForgeError } from "./localizeForgeError";
import "../i18n/groups/prDetail";

export function V1PullRequestDescriptionReactions({ port, cwd, threadId, reference, version, refreshTick }: { port: ForgePort; cwd: string; threadId: string | null; reference: PullRequestRef; version: number; refreshTick: number }) {
  const t = useWebT();
  const [activity, setActivity] = useState<PullRequestActivity | null>(null);
  const controls = useContext(PullRequestDiscussionContext);
  const [error, setError] = useState<string | null>(null);
  const [retry, setRetry] = useState(0);
  // ratchet-allow react-effect-hooks -- v1 summary loads activity separately and ignores results after the PR changes.
  useEffect(() => {
    if (!port.supportsPullRequestTimeline?.() || !port.getPullRequestTimeline) return;
    let cancelled = false;
    setError(null);
    void port.getPullRequestTimeline({ cwd, pullRequest: reference, ...(threadId ? { threadId } : {}), ...(refreshTick || retry ? { refresh: true } : {}) }).then((value) => { if (!cancelled) setActivity(value); }).catch((err: unknown) => { if (!cancelled) setError(err instanceof Error ? localizeForgeError(err.message) : webT("prDetail.reactionsLoadFailed")); });
    return () => { cancelled = true; };
  }, [port, cwd, threadId, reference.host, reference.repository, reference.number, version, refreshTick, retry]);
  if (error) return <div className="text-xs text-destructive">{error} <Button size="xs" variant="outline" onClick={() => setRetry((value) => value + 1)}>{t("pullRequestPanel.retryReactions")}</Button></div>;
  if (!activity) return null;
  return controls ? <PullRequestReactionBar reactions={activity?.reactions ?? []} canReact={controls.canReact(null)} pending={controls.pending || controls.blocked} onToggle={(content, reacted) => controls.react(undefined, content, reacted)} /> : <ReadOnlyReactions reactions={activity?.reactions ?? []} />;
}
