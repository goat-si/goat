import { useEffect, useRef, useState } from "react";
import type { IssueDetail } from "@goat2/contracts-rs";
import { buildIssueItems, type ComposerIssueSuggestion } from "./composerIssueItems.ts";
import { useRenderPhase } from "../../../../lib/renderPhase.ts";
import { pullRequestSearchTarget, PR_SEARCH_DEBOUNCE_MS, isPullRequestNotFoundError, classifyPullRequestSearchError, type ComposerPullRequestPort, type PullRequestSearchScope } from "./useComposerPullRequestSource.ts";

function isEligibleQuery(query: string): boolean { return query.length <= 256 && !/\p{Cc}/u.test(query) && (Array.from(query.trim()).length >= 2 || /^[1-9]\d*$/u.test(query)); }

type SearchBatch = readonly [readonly ComposerIssueSuggestion[], readonly ComposerIssueSuggestion[], { host: string; repository: string } | null];
const compactIssue = ({ number, title, url, state }: ComposerIssueSuggestion): ComposerIssueSuggestion => ({ number, title, url, state });
type Pending = { controller: AbortController; promise: Promise<SearchBatch> };

const EMPTY_ISSUES: ReturnType<typeof buildIssueItems> = [];

/** Separate issue reads keep an unsupported peer from disrupting the existing PR picker. */
export function useComposerIssueSource(port: ComposerPullRequestPort | null | undefined, scope: PullRequestSearchScope, query: string | null, threadId: string | null) {
  const target = pullRequestSearchTarget(scope);
  const cwd = target?.cwd ?? null;
  const nodeId = target?.machine?.nodeId ?? null;
  const machineName = target?.machine?.name ?? "";
  const scopeKey = JSON.stringify([cwd, nodeId, threadId]);
  const cache = useRef<{ scope: string; port: typeof port; values: Map<string, ReturnType<typeof buildIssueItems>>; pending: Map<string, Pending>; batches: Map<string, SearchBatch>; exact: Map<string, Promise<IssueDetail | null>> }>({ scope: scopeKey, port, values: new Map(), pending: new Map(), batches: new Map(), exact: new Map() });
  // The result cache and the search-session epoch are reset during render on purpose (a closed picker drops late
  // replies); useRenderPhase keeps those reads and writes per render.
  useRenderPhase(() => {
    if (cache.current.scope !== scopeKey || cache.current.port !== port || query === null) cache.current = { scope: scopeKey, port, values: new Map(), pending: new Map(), batches: new Map(), exact: new Map() };
  });
  const rawKey = JSON.stringify([cwd, nodeId, query, threadId]);
  const session = useRef({ key: rawKey, epoch: 0 });
  const sessionEpoch = useRenderPhase(() => {
    if (session.current.key !== rawKey) session.current = { key: rawKey, epoch: session.current.epoch + 1 };
    return session.current.epoch;
  });
  const key = JSON.stringify([rawKey, sessionEpoch]);
  const [result, setResult] = useState<{ key: string; items: ReturnType<typeof buildIssueItems>; error: boolean; unsupported: boolean }>({ key: "", items: [], error: false, unsupported: false });
  // ratchet-allow react-effect-hooks -- debounce issue searches and discard replies from closed or changed picker sessions.
  useEffect(() => {
    if (!port?.searchIssues || !cwd || query === null || !isEligibleQuery(query)) return;
    const cached = cache.current.values.get(query);
    if (cached) { setResult({ key, items: cached, error: false, unsupported: false }); return; }
    let cancelled = false;
    const sessionCache = cache.current;
    let active: Pending | undefined;
    const search = port.searchIssues;
    const machine = nodeId ? { machine: { nodeId, name: machineName } } : {};
    const context = { cwd, ...machine, ...(threadId ? { threadId } : {}) };
    const numeric = /^[1-9]\d*$/u.test(query) && Number.isSafeInteger(Number(query)) && Number(query) <= 4294967295;
    const timer = setTimeout(() => {
      const input = { query: numeric ? "" : query, labels: [], assignedToMe: false, page: 1 };
      active = sessionCache.pending.get(query);
      const cachedBatch = sessionCache.batches.get(query);
      if (!active && cachedBatch) active = { controller: new AbortController(), promise: Promise.resolve(cachedBatch) };
      if (!active) {
        const controller = new AbortController();
        const signal = controller.signal;
        const promise: Promise<SearchBatch> = Promise.all([
          search({ ...context, signal, input: { ...input, state: "open" } }),
          search({ ...context, signal, input: { ...input, state: "closed" } }),
          numeric && port.getIssue ? port.listPullRequests({ cwd, state: "all", involvement: "all", limit: 1, ...machine }) : Promise.resolve(null),
        ]).then(([open, closed, repository]) => [open.items.map(compactIssue), closed.items.map(compactIssue), repository ? { host: repository.host, repository: repository.repository } : null]);
        active = { controller, promise };
        if (sessionCache.pending.size >= 24) { const oldest = sessionCache.pending.keys().next().value; if (oldest !== undefined) sessionCache.pending.delete(oldest); }
        sessionCache.pending.set(query, active);
        const started = active;
        void promise.then((batch) => { if (sessionCache.pending.get(query) === started) { sessionCache.pending.delete(query); if (sessionCache.batches.size >= 24) { const oldest = sessionCache.batches.keys().next().value; if (oldest !== undefined) sessionCache.batches.delete(oldest); } sessionCache.batches.set(query, batch); } }, () => { if (sessionCache.pending.get(query) === started) sessionCache.pending.delete(query); });
      }
      const request = active;
      void request.promise.then(async ([open, closed, repository]) => {
        let items: ComposerIssueSuggestion[] = Array.from(new Map([...open, ...closed].map((item) => [item.number, item])).values());
        if (!cancelled && numeric && repository && "host" in repository && port.getIssue) {
          let lookup = sessionCache.exact.get(query);
          if (!lookup) {
            lookup = port.getIssue({ ...context, signal: request.controller.signal, issue: { host: repository.host, repository: repository.repository, number: Number(query) } }).catch((error: unknown) => { if (isPullRequestNotFoundError(error)) return null; throw error; });
            if (sessionCache.exact.size >= 24) { const oldest = sessionCache.exact.keys().next().value; if (oldest !== undefined) sessionCache.exact.delete(oldest); }
            sessionCache.exact.set(query, lookup);
            const started = lookup;
            void lookup.then(() => { if (sessionCache.exact.get(query) === started) sessionCache.exact.delete(query); }, () => { if (sessionCache.exact.get(query) === started) sessionCache.exact.delete(query); });
          }
          const exact = await lookup;
          if (exact) items = [exact, ...items.filter((item) => item.number !== exact.number)];
        }
        if (!cancelled) {
          const built = buildIssueItems(items.slice(0, 60), query);
          if (cache.current.values.size >= 24) { const oldest = cache.current.values.keys().next().value; if (oldest !== undefined) cache.current.values.delete(oldest); }
          cache.current.values.set(query, built);
          setResult({ key, items: built, error: false, unsupported: false });
        }
      }).catch((error: unknown) => { if (!cancelled) { const unsupported = classifyPullRequestSearchError(error).category === "remoteOutdated"; setResult({ key, items: [], error: !unsupported, unsupported }); } });
    }, query ? PR_SEARCH_DEBOUNCE_MS : 0);
    return () => { cancelled = true; clearTimeout(timer); if (active && port.abortableIssueSearch) { active.controller.abort(); sessionCache.exact.delete(query); if (sessionCache.pending.get(query) === active) sessionCache.pending.delete(query); } };
  }, [port, cwd, nodeId, machineName, query, key, threadId]);
  const items = query !== null && result.key === key ? result.items : EMPTY_ISSUES;
  const loading = Boolean(port?.searchIssues && cwd && query !== null && isEligibleQuery(query) && result.key !== key);
  return { items, loading, error: query !== null && result.key === key && result.error, unsupported: query !== null && result.key === key && result.unsupported };
}
