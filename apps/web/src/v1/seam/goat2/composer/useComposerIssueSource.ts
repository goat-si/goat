import { useEffect, useRef, useState } from "react";
import { buildIssueItems, type ComposerIssueSuggestion } from "./composerIssueItems.ts";
import { pullRequestSearchTarget, PR_SEARCH_DEBOUNCE_MS, isPullRequestNotFoundError, classifyPullRequestSearchError, type ComposerPullRequestPort, type PullRequestSearchScope } from "./useComposerPullRequestSource.ts";

const EMPTY_ISSUES: ReturnType<typeof buildIssueItems> = [];

/** Separate issue reads keep an unsupported peer from disrupting the existing PR picker. */
export function useComposerIssueSource(port: ComposerPullRequestPort | null | undefined, scope: PullRequestSearchScope, query: string | null, threadId: string | null) {
  const target = pullRequestSearchTarget(scope);
  const cwd = target?.cwd ?? null;
  const nodeId = target?.machine?.nodeId ?? null;
  const machineName = target?.machine?.name ?? "";
  const rawKey = JSON.stringify([cwd, nodeId, query, threadId]);
  const session = useRef({ key: rawKey, epoch: 0 });
  if (session.current.key !== rawKey) session.current = { key: rawKey, epoch: session.current.epoch + 1 };
  const key = JSON.stringify([rawKey, session.current.epoch]);
  const [result, setResult] = useState<{ key: string; items: ReturnType<typeof buildIssueItems>; error: boolean; unsupported: boolean }>({ key: "", items: [], error: false, unsupported: false });
  // ratchet-allow react-effect-hooks -- debounce issue searches and discard replies from closed or changed picker sessions.
  useEffect(() => {
    if (!port?.searchIssues || !cwd || query === null || (query.length > 256 || /\p{Cc}/u.test(query))) return;
    let cancelled = false;
    const search = port.searchIssues;
    const machine = nodeId ? { machine: { nodeId, name: machineName } } : {};
    const context = { cwd, ...machine, ...(threadId ? { threadId } : {}) };
    const numeric = /^[1-9]\d*$/u.test(query) && Number.isSafeInteger(Number(query)) && Number(query) <= 4294967295;
    const timer = setTimeout(() => {
      const input = { query: numeric ? "" : query, labels: [], assignedToMe: false, page: 1 };
      void Promise.all([
        search({ ...context, input: { ...input, state: "open" } }),
        search({ ...context, input: { ...input, state: "closed" } }),
        ...(numeric && port.getIssue ? [port.listPullRequests({ cwd, state: "all", involvement: "all", limit: 1, ...machine })] : []),
      ]).then(async ([open, closed, repository]) => {
        let items: ComposerIssueSuggestion[] = Array.from(new Map([...open.items, ...closed.items].map((item) => [item.number, item])).values());
        if (numeric && repository && "host" in repository && port.getIssue) {
          try {
            const exact = await port.getIssue({ ...context, issue: { host: repository.host, repository: repository.repository, number: Number(query) } });
            items = [exact, ...items.filter((item) => item.number !== exact.number)];
          } catch (error) { if (!isPullRequestNotFoundError(error)) throw error; }
        }
        if (!cancelled) setResult({ key, items: buildIssueItems(items.slice(0, 60), query), error: false, unsupported: false });
      }).catch((error: unknown) => { if (!cancelled) { const unsupported = classifyPullRequestSearchError(error).category === "remoteOutdated"; setResult({ key, items: [], error: !unsupported, unsupported }); } });
    }, query ? PR_SEARCH_DEBOUNCE_MS : 0);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [port, cwd, nodeId, machineName, query, key, threadId]);
  const items = query !== null && result.key === key ? result.items : EMPTY_ISSUES;
  const loading = Boolean(port?.searchIssues && cwd && query !== null && query.length <= 256 && !/\p{Cc}/u.test(query) && result.key !== key);
  return { items, loading, error: query !== null && result.key === key && result.error, unsupported: query !== null && result.key === key && result.unsupported };
}
