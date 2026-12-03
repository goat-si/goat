// PR search is separate from the other composer mention sources so it can use the thread's own directory.
import { useEffect, useRef, useState } from "react";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useForgePort } from "../forge/forgePort.ts";
import type { PullRequestListResult, PullRequestSummary } from "@goat2/contracts-rs";
import type { ComposerTrigger } from "./composerTriggerEngine.ts";

export interface ComposerPullRequestSuggestion {
  readonly number: number;
  readonly title: string;
  readonly url: string;
  readonly state?: "open" | "draft" | "merged" | "closed";
}

export interface ComposerPullRequestPort {
  listPullRequests(input: { cwd: string; query?: string; state: "all"; involvement: "all"; limit: number }): Promise<PullRequestListResult>;
  getPullRequest(input: { cwd: string; pullRequest: { host: string; repository: string; number: number } }): Promise<{ summary: PullRequestSummary }>;
}

export function useComposerPullRequestSource({ trigger, pullRequestCwd, pullRequests, pullRequestPort }: {
  readonly trigger: ComposerTrigger | null;
  readonly pullRequestCwd: string | null;
  readonly pullRequests: ReadonlyArray<ComposerPullRequestSuggestion> | null | undefined;
  readonly pullRequestPort: ComposerPullRequestPort | undefined;
}) {
  const client = useOptionalHostClient();
  const prClient = trigger?.kind === "pull-request" && pullRequests === undefined && !pullRequestPort && typeof client?.watchForgeCapability === "function" ? client : null;
  const { port: forgePort, enabled: forgeEnabled } = useForgePort(prClient);
  const portCache = useRef<{ source: typeof forgePort; value: ComposerPullRequestPort } | null>(null);
  const listPullRequests = forgePort.listPullRequests;
  if (listPullRequests && portCache.current?.source !== forgePort) {
    portCache.current = { source: forgePort, value: {
      listPullRequests: (input) => listPullRequests(input),
      getPullRequest: (input) => forgePort.getPullRequest({ ...input, refresh: true }),
    } };
  }
  const defaultPrPort = prClient && forgeEnabled && listPullRequests ? portCache.current?.value ?? null : null;
  const activePrPort = pullRequestPort ?? defaultPrPort;
  const prQuery = trigger?.kind === "pull-request" ? trigger.query.trim() : null;
  const [prResult, setPrResult] = useState<{ key: string; items: ReadonlyArray<ComposerPullRequestSuggestion>; loading: boolean; error?: string }>({ key: "", items: [], loading: false });
  const prKey = JSON.stringify([pullRequestCwd, prQuery]);
  // ratchet-allow react-effect-hooks -- debounces host searches and cancels stale responses when the query or thread changes
  useEffect(() => {
    if (pullRequests !== undefined || prQuery === null || !pullRequestCwd || !activePrPort) return;
    let cancelled = false;
    setPrResult({ key: prKey, items: [], loading: true });
    const timer = setTimeout(() => {
      void (async () => {
        try {
          const numeric = /^[1-9]\d*$/.test(prQuery);
          const page = await activePrPort.listPullRequests({ cwd: pullRequestCwd, ...(prQuery && !numeric ? { query: prQuery } : {}), state: "all", involvement: "all", limit: 20 });
          if (cancelled) return;
          let items = page.items;
          if (numeric && Number.isSafeInteger(Number(prQuery)) && !items.some((item) => item.number === Number(prQuery))) {
            try {
              const exact = await activePrPort.getPullRequest({ cwd: pullRequestCwd, pullRequest: { host: page.host, repository: page.repository, number: Number(prQuery) } });
              items = [exact.summary, ...items];
            } catch (error) { if ((error as { reason?: string }).reason !== "not_found") throw error; }
          }
          if (!cancelled) setPrResult({ key: prKey, loading: false, items: items.map((item) => ({ number: item.number, title: item.title, url: item.url, state: item.isDraft && item.state === "open" ? "draft" : item.state as "open" | "merged" | "closed" })) });
        } catch (error) {
          if (!cancelled) {
            const reason = (error as { reason?: string }).reason;
            const message = reason === "no_repository" ? "No repository origin found." : reason === "authentication_required" ? "Sign in to search pull requests." : reason === "forbidden" ? "You don't have access to these pull requests." : reason === "rate_limited" ? "Pull request search is rate limited." : reason === "payload_too_large" ? "Pull request list is too large. Narrow your search." : reason === "not_available" ? "Pull request search is unavailable." : "Couldn't search pull requests.";
            setPrResult({ key: prKey, items: [], loading: false, error: message });
          }
        }
      })();
    }, prQuery ? 180 : 0);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [activePrPort, pullRequestCwd, prKey, prQuery, pullRequests]);
  const currentPr = activePrPort && prResult.key === prKey ? prResult : { key: prKey, items: [], loading: prQuery !== null && !!pullRequestCwd && !!activePrPort };
  const effectivePullRequests = pullRequests !== undefined ? pullRequests : currentPr.items;
  return { activePrPort, prQuery, currentPr, effectivePullRequests };
}
