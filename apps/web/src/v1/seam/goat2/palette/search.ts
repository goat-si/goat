// Global thread search helpers & debounced host search RPC adapter for Wave 6-W2 Command Palette.
// Matches P5-S SearchRequest / SearchMatch / SearchResults shapes (crates/goat2-host/src/search/mod.rs)
// while providing instant local fuzzy search over HostState.cards and honest offline/error fallback.
import { useEffect, useRef, useState } from "react";
import type { Project, ThreadCard, ThreadKindKnown } from "@goat2/contracts-rs";
import { effectiveThreadCwd } from "../../../../host/threadCwd.ts";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { useWebLocale, webT } from "../../../../i18n/index.ts";

export const DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS = 160;
const LOCAL_RECENT_LIMIT = 8;
const LOCAL_QUERY_LIMIT = 15;
const COMBINED_QUERY_LIMIT = 20;

export interface PaletteThreadSearchRequest {
  readonly query: string;
  readonly titlesOnly?: boolean;
  readonly kinds?: ReadonlyArray<ThreadKindKnown>;
  readonly excludeSideChats?: boolean;
  readonly projectIds?: ReadonlyArray<string>;
  /** Legacy singular project filter; normalized onto wire `projectIds` by `resolveHostThreadSearcher`. */
  readonly projectId?: string;
  readonly includeArchived?: boolean;
  /** Optional targeted peer host ids for verdict-97 Retry (skips local + healthy peers). */
  readonly hosts?: ReadonlyArray<string>;
  readonly limit?: number;
  readonly offset?: number;
}

export interface PaletteThreadSearchMatch {
  readonly threadId: string;
  readonly kind?: string;
  readonly sideChat?: boolean;
  readonly host?: string;
  readonly hostName?: string;
  readonly projectId?: string | null;
  readonly title: string;
  readonly status?: string;
  readonly updatedAt: string;
  readonly archived?: boolean;
  readonly source: "title" | "user_message" | "assistant_message" | string;
  readonly snippet?: string;
  readonly messageId?: string | null;
  readonly messageCreatedAt?: string | null;
}

export interface PaletteThreadSearchProgress {
  readonly indexed: number;
  readonly total: number;
}

export type PaletteUnavailableSearchHostReason = "offline" | "timed_out";

export interface PaletteUnavailableSearchHost {
  readonly host: string;
  readonly name: string;
  readonly reason: PaletteUnavailableSearchHostReason;
}

export interface PaletteThreadSearchResult {
  readonly matches: ReadonlyArray<PaletteThreadSearchMatch>;
  readonly hasMore?: boolean;
  readonly indexComplete?: boolean;
  readonly indexProgress?: PaletteThreadSearchProgress | null;
  readonly unavailableHosts?: ReadonlyArray<PaletteUnavailableSearchHost>;
  readonly allHostsFailed?: boolean;
}

export type HostThreadSearcher = (
  request: PaletteThreadSearchRequest,
  signal?: AbortSignal,
) => Promise<PaletteThreadSearchResult>;

export interface MergedThreadHit {
  readonly threadId: string;
  readonly title: string;
  readonly projectName: string | null;
  readonly status: string;
  readonly statusLabel: string;
  readonly updatedAt: string;
  readonly archived: boolean;
  readonly kind: "bot" | "user";
  readonly botId: string | null;
  readonly source: "local" | "title" | "user_message" | "assistant_message" | string;
  readonly snippet: string | null;
  readonly messageId: string | null;
  readonly score: number;
}

const NOOP = () => {};
const EMPTY_UNAVAILABLE_HOSTS: ReadonlyArray<PaletteUnavailableSearchHost> = [];

export interface RemoteThreadSearchState {
  readonly matches: ReadonlyArray<PaletteThreadSearchMatch>;
  /** The trimmed query that produced `matches` (or failed); null until settled. */
  readonly settledQuery: string | null;
  readonly loading: boolean;
  readonly failed: boolean;
  readonly hasMore: boolean;
  readonly unavailableHosts: ReadonlyArray<PaletteUnavailableSearchHost>;
  readonly allHostsFailed: boolean;
  readonly retryingHosts: boolean;
  readonly retryFailedPeers: () => void;
  readonly retrySearch: () => void;
  readonly statusMessage: string | null;
  readonly indexProgress: PaletteThreadSearchProgress | null;
}

const EMPTY_REMOTE_STATE: RemoteThreadSearchState = {
  matches: [],
  settledQuery: null,
  loading: false,
  failed: false,
  hasMore: false,
  unavailableHosts: EMPTY_UNAVAILABLE_HOSTS,
  allHostsFailed: false,
  retryingHosts: false,
  retryFailedPeers: NOOP,
  retrySearch: NOOP,
  statusMessage: null,
  indexProgress: null,
};

function isRelatedSearchQuery(previous: string | null, next: string): boolean {
  const prevFold = previous?.trim().toLowerCase() ?? "";
  const nextFold = next.trim().toLowerCase();
  return (
    prevFold.length > 0 &&
    nextFold.length > 0 &&
    (nextFold.startsWith(prevFold) || prevFold.startsWith(nextFold))
  );
}

const STATUS_LABELS: Readonly<Record<string, string>> = {
  running: "Running",
  queued: "Queued",
  needs_approval: "Needs approval",
  needs_input: "Needs input",
  idle: "Idle",
  failed: "Failed",
  interrupted: "Interrupted",
  completed: "Completed",
  stopped: "Stopped",
};

export function formatThreadStatusLabel(status: string): string {
  return STATUS_LABELS[status] ?? status.replace(/_/g, " ");
}

/** Lowercases, strips diacritics, and normalizes whitespace for forgiving search matching. */
export function normalizeSearchText(input: string): string {
  return input
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/\s+/g, " ")
    .trim();
}

function isWordBoundary(text: string, index: number): boolean {
  if (index <= 0) return true;
  const prev = text.charCodeAt(index - 1);
  // Space, punctuation, hyphen, underscore, slash, dot.
  return (
    prev === 32 ||
    prev === 45 ||
    prev === 95 ||
    prev === 47 ||
    prev === 92 ||
    prev === 46 ||
    prev === 58
  );
}

/** Scores a single normalized token against a normalized haystack; null means no match. */
function scoreToken(token: string, haystack: string): number | null {
  if (!token) return 0;
  if (!haystack) return null;
  if (haystack === token) return 1000;
  if (haystack.startsWith(token)) return 420 - Math.min(haystack.length - token.length, 60);

  const idx = haystack.indexOf(token);
  if (idx !== -1) {
    const boundaryBonus = isWordBoundary(haystack, idx) ? 120 : 0;
    return 180 + boundaryBonus - Math.min(idx, 80);
  }

  // Ordered subsequence fuzzy match (e.g. "appst" -> "appearance settings").
  let ti = 0;
  let firstMatch = -1;
  let lastMatch = -1;
  let boundaryHits = 0;
  for (let hi = 0; hi < haystack.length && ti < token.length; hi++) {
    if (haystack[hi] === token[ti]) {
      if (firstMatch === -1) firstMatch = hi;
      lastMatch = hi;
      if (isWordBoundary(haystack, hi)) boundaryHits++;
      ti++;
    }
  }
  if (ti < token.length) return null;
  const span = Math.max(1, lastMatch - firstMatch + 1);
  const density = token.length / span;
  return Math.round(50 + density * 60 + boundaryHits * 15 - Math.min(firstMatch, 30));
}

/** Multi-token fuzzy score against a single candidate string. Returns null if any token misses. */
export function fuzzyScore(query: string, candidate: string): number | null {
  const normQuery = normalizeSearchText(query);
  if (!normQuery) return 0;
  const normCandidate = normalizeSearchText(candidate);
  if (!normCandidate) return null;

  const fullScore = scoreToken(normQuery, normCandidate);
  if (fullScore !== null && !normQuery.includes(" ")) return fullScore;

  const tokens = normQuery.split(" ");
  let total = 0;
  for (const token of tokens) {
    const s = scoreToken(token, normCandidate);
    if (s === null) return null;
    total += s;
  }
  return fullScore !== null ? Math.max(fullScore + 40, total) : total;
}

export interface WeightedField {
  readonly text: string | null | undefined;
  readonly weight: number;
}

/** Scores a query across weighted fields, allowing multi-token queries to span fields. */
export function scoreFields(query: string, fields: ReadonlyArray<WeightedField>): number | null {
  const normQuery = normalizeSearchText(query);
  if (!normQuery) return 0;

  let bestSingle: number | null = null;
  const normalizedFields: Array<{ readonly norm: string; readonly weight: number }> = [];
  for (const field of fields) {
    if (!field.text) continue;
    const norm = normalizeSearchText(field.text);
    if (!norm) continue;
    normalizedFields.push({ norm, weight: field.weight });
    const s = fuzzyScore(normQuery, norm);
    if (s !== null) {
      const weighted = Math.round(s * field.weight);
      if (bestSingle === null || weighted > bestSingle) bestSingle = weighted;
    }
  }
  if (bestSingle !== null) return bestSingle;

  const tokens = normQuery.split(" ");
  if (tokens.length <= 1) return null;
  let combined = 0;
  for (const token of tokens) {
    let tokenBest: number | null = null;
    for (const field of normalizedFields) {
      const s = scoreToken(token, field.norm);
      if (s !== null) {
        const weighted = Math.round(s * field.weight);
        if (tokenBest === null || weighted > tokenBest) tokenBest = weighted;
      }
    }
    if (tokenBest === null) return null;
    combined += tokenBest;
  }
  return combined;
}

function projectNameOf(
  projectId: string | null | undefined,
  cwd: string | null | undefined,
  projectById: ReadonlyMap<string, Project>,
): string | null {
  if (projectId) {
    const project = projectById.get(projectId);
    if (project) return project.title;
  }
  if (cwd) {
    const trimmed = cwd.replace(/[/\\]+$/, "");
    const parts = trimmed.split(/[/\\]/);
    const leaf = parts.at(-1);
    if (leaf) return leaf;
  }
  return null;
}

export function searchLocalThreads(
  cards: Readonly<Record<string, ThreadCard>>,
  projects: ReadonlyArray<Project>,
  query: string,
  opts: { readonly limit?: number } = {},
): MergedThreadHit[] {
  const projectById = new Map<string, Project>(projects.map((p) => [p.id, p]));
  const normQuery = normalizeSearchText(query);
  const limit = opts.limit ?? (normQuery ? LOCAL_QUERY_LIMIT : LOCAL_RECENT_LIMIT);
  const hits: MergedThreadHit[] = [];

  for (const card of Object.values(cards)) {
    if (card.sideChatOf || card.kind === "worker" || card.parent != null) continue;
    const archived = Boolean(card.archivedAt);
    if (!normQuery && archived) continue;

    const projectName = projectNameOf(card.projectId, card.engine.cwd, projectById);
    const statusLabel = formatThreadStatusLabel(card.status);
    const title = card.title?.trim() || (card.kind === "bot" ? "Bot chat" : "Untitled thread");

    let score = 0;
    if (normQuery) {
      const matched = scoreFields(normQuery, [
        { text: title, weight: 1.5 },
        { text: projectName, weight: 1.1 },
        { text: effectiveThreadCwd(card) ?? "", weight: 0.7 },
        { text: statusLabel, weight: 0.9 },
        { text: card.status, weight: 0.8 },
        { text: card.latestAnswerExcerpt, weight: 0.85 },
      ]);
      if (matched === null) continue;
      score = archived ? Math.max(1, Math.round(matched * 0.75)) : matched;
    }

    hits.push({
      threadId: threadKey(card.id, card.machine),
      title,
      projectName,
      status: card.status,
      statusLabel,
      updatedAt: card.updatedAt,
      archived,
      kind: card.kind === "bot" ? "bot" : "user",
      botId: card.botId ?? null,
      source: "local",
      snippet: null,
      messageId: null,
      score,
    });
  }

  hits.sort((a, b) => {
    if (a.archived !== b.archived) return a.archived ? 1 : -1;
    if (b.score !== a.score) return b.score - a.score;
    return b.updatedAt.localeCompare(a.updatedAt);
  });

  return hits.slice(0, limit);
}

export function mergeThreadSearchResults(
  localHits: ReadonlyArray<MergedThreadHit>,
  remoteMatches: ReadonlyArray<PaletteThreadSearchMatch>,
  cards: Readonly<Record<string, ThreadCard>>,
  projects: ReadonlyArray<Project>,
  limit = COMBINED_QUERY_LIMIT,
): MergedThreadHit[] {
  if (remoteMatches.length === 0) return localHits.slice(0, limit);

  const projectById = new Map<string, Project>(projects.map((p) => [p.id, p]));
  const remoteByThread = new Map<string, PaletteThreadSearchMatch>();
  const remoteKey = (match: PaletteThreadSearchMatch) =>
    threadKey(match.threadId, match.host ? { nodeId: match.host } : null);
  for (const match of remoteMatches) {
    if (match.sideChat === true || match.kind === "worker") continue;
    const key = remoteKey(match);
    if (!remoteByThread.has(key)) {
      remoteByThread.set(key, match);
    }
  }

  const seen = new Set<string>();
  const merged: MergedThreadHit[] = [];

  for (const local of localHits) {
    seen.add(local.threadId);
    const remote = remoteByThread.get(local.threadId);
    if (remote) {
      merged.push({
        ...local,
        source: remote.source || local.source,
        snippet: remote.snippet?.trim() ? remote.snippet.trim() : local.snippet,
        messageId: remote.messageId ?? local.messageId,
      });
    } else {
      merged.push(local);
    }
  }

  for (const remote of remoteMatches) {
    const key = remoteKey(remote);
    if (remote.sideChat === true || remote.kind === "worker" || seen.has(key)) continue;
    seen.add(key);
    const card = cards[key] ?? (!remote.host ? cards[remote.threadId] : undefined);
    const status = card?.status ?? remote.status ?? "idle";
    const projectName = projectNameOf(
      card?.projectId ?? remote.projectId,
      card?.engine.cwd,
      projectById,
    );
    merged.push({
      threadId: key,
      title: (card?.title?.trim() || remote.title?.trim() || "Untitled thread"),
      projectName,
      status,
      statusLabel: formatThreadStatusLabel(status),
      updatedAt: card?.updatedAt ?? remote.updatedAt,
      archived: Boolean(card?.archivedAt ?? remote.archived),
      kind: card?.kind === "bot" || remote.kind === "bot" ? "bot" : "user",
      botId: card?.botId ?? null,
      source: remote.source || "title",
      snippet: remote.snippet?.trim() ? remote.snippet.trim() : null,
      messageId: remote.messageId ?? null,
      score: 100,
    });
  }

  return merged.slice(0, limit);
}

const hostSearcherCache = new WeakMap<
  object,
  { readonly fn: unknown; readonly searcher: HostThreadSearcher }
>();

/**
 * Runtime detection of a P5-S `searchThreads` RPC on `HostClient` (or an injected test/host adapter).
 * Returns null when the connected client does not expose a search RPC yet, so the palette stays on
 * instant local card search without showing false errors.
 */
/** Matches `THREAD_SEARCH_PROJECT_IDS_MAX` in `goat2-contracts` (`crates/goat2-host/src/search/ws.rs`). */
const WIRE_SEARCH_PROJECT_IDS_MAX = 200;
/** Matches `THREAD_SEARCH_HOSTS_MAX` in `goat2-contracts`. */
const WIRE_SEARCH_HOSTS_MAX = 32;

function normalizeUnavailableHosts(raw: unknown): ReadonlyArray<PaletteUnavailableSearchHost> | undefined {
  if (!Array.isArray(raw) || raw.length === 0) return undefined;
  const out: PaletteUnavailableSearchHost[] = [];
  const seen = new Set<string>();
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const obj = item as Record<string, unknown>;
    const host = typeof obj.host === "string" ? obj.host.trim() : "";
    if (!host || seen.has(host)) continue;
    seen.add(host);
    const nameRaw = typeof obj.name === "string" ? obj.name.trim() : "";
    const reason: PaletteUnavailableSearchHostReason =
      obj.reason === "timed_out" ? "timed_out" : "offline";
    out.push({ host, name: nameRaw || host, reason });
    if (out.length >= WIRE_SEARCH_HOSTS_MAX) break;
  }
  return out.length > 0 ? out : undefined;
}

export function resolveHostThreadSearcher(client: unknown): HostThreadSearcher | null {
  if (!client || typeof client !== "object") return null;
  const candidate = (client as { searchThreads?: unknown }).searchThreads;
  if (typeof candidate !== "function") return null;
  const cached = hostSearcherCache.get(client);
  if (cached && cached.fn === candidate) return cached.searcher;
  const searcher: HostThreadSearcher = async (request, signal) => {
    if (request.projectIds !== undefined && request.projectIds.length === 0) {
      return { matches: [] };
    }
    const { projectId, projectIds, hosts, ...rest } = request;
    const normalizedProjectIds =
      projectIds !== undefined
        ? [...new Set(projectIds)]
        : projectId !== undefined
          ? [projectId]
          : undefined;
    const normalizedHosts =
      hosts !== undefined
        ? [...new Set(hosts.map((h) => h.trim()).filter((h) => h.length > 0))].slice(0, WIRE_SEARCH_HOSTS_MAX)
        : undefined;
    // Match `ClientFrame::SearchThreads` wire contract (`projectIds?: Array<ProjectId>`, max 200).
    const wireRequest: Record<string, unknown> = {
      ...rest,
      ...(normalizedProjectIds !== undefined &&
      normalizedProjectIds.length > 0 &&
      normalizedProjectIds.length <= WIRE_SEARCH_PROJECT_IDS_MAX
        ? { projectIds: normalizedProjectIds }
        : {}),
      ...(normalizedHosts !== undefined && normalizedHosts.length > 0
        ? { hosts: normalizedHosts }
        : {}),
    };
    const raw = await (candidate as (req: Record<string, unknown>, sig?: AbortSignal) => Promise<unknown>).call(
      client,
      wireRequest,
      signal,
    );
    if (!raw || typeof raw !== "object") {
      return { matches: [] };
    }
    const obj = raw as Record<string, unknown>;
    // Support either direct SearchResults `{ matches }` or command_result-style `{ ok, value, error }`.
    if ("ok" in obj) {
      if (obj.ok === false) {
        const errObj = obj.error as { message?: string } | undefined;
        throw new Error(errObj?.message || "Thread search failed.");
      }
      const value = (obj.value ?? {}) as Record<string, unknown>;
      const nested = (value.searchThreads ?? value) as PaletteThreadSearchResult;
      const unavailableHosts = normalizeUnavailableHosts(nested.unavailableHosts);
      return {
        matches: Array.isArray(nested.matches) ? nested.matches : [],
        ...(nested.hasMore !== undefined ? { hasMore: nested.hasMore } : {}),
        ...(nested.indexComplete !== undefined ? { indexComplete: nested.indexComplete } : {}),
        ...(nested.indexProgress !== undefined ? { indexProgress: nested.indexProgress } : {}),
        ...(unavailableHosts !== undefined ? { unavailableHosts } : {}),
        ...(nested.allHostsFailed !== undefined ? { allHostsFailed: nested.allHostsFailed } : {}),
      };
    }
    const result = obj as unknown as PaletteThreadSearchResult;
    const unavailableHosts = normalizeUnavailableHosts(result.unavailableHosts);
    return {
      matches: Array.isArray(result.matches) ? result.matches : [],
      ...(result.hasMore !== undefined ? { hasMore: result.hasMore } : {}),
      ...(result.indexComplete !== undefined ? { indexComplete: result.indexComplete } : {}),
      ...(result.indexProgress !== undefined ? { indexProgress: result.indexProgress } : {}),
      ...(unavailableHosts !== undefined ? { unavailableHosts } : {}),
      ...(result.allHostsFailed !== undefined ? { allHostsFailed: result.allHostsFailed } : {}),
    };
  };
  hostSearcherCache.set(client, { fn: candidate, searcher });
  return searcher;
}

function matchIdentityKey(match: PaletteThreadSearchMatch): string {
  return match.threadId;
}

function isUnreachableSearchError(err: unknown): boolean {
  const message =
    err instanceof Error
      ? err.message
      : typeof err === "string"
        ? err
        : err && typeof err === "object" && "message" in err && typeof err.message === "string"
          ? err.message
          : "";
  return /\b(?:offline|unreachable|disconnected|timed?\s*out|econnrefused|network)\b/i.test(
    message,
  );
}

function appendUniqueMatches(
  existing: ReadonlyArray<PaletteThreadSearchMatch>,
  incoming: ReadonlyArray<PaletteThreadSearchMatch>,
): ReadonlyArray<PaletteThreadSearchMatch> {
  if (incoming.length === 0) return existing;
  const seen = new Set(existing.map(matchIdentityKey));
  const added: PaletteThreadSearchMatch[] = [];
  for (const match of incoming) {
    const key = matchIdentityKey(match);
    if (seen.has(key)) continue;
    seen.add(key);
    added.push(match);
  }
  return added.length > 0 ? [...existing, ...added] : existing;
}

interface InternalRemoteThreadSearchState {
  readonly matches: ReadonlyArray<PaletteThreadSearchMatch>;
  readonly settledQuery: string | null;
  readonly settledScopeKey?: string | undefined;
  readonly settledSearcher?: HostThreadSearcher | null | undefined;
  readonly loading: boolean;
  readonly failed: boolean;
  readonly hasMore: boolean;
  readonly unavailableHosts: ReadonlyArray<PaletteUnavailableSearchHost>;
  readonly allHostsFailed: boolean;
  readonly retryingHosts: boolean;
  readonly indexProgress: PaletteThreadSearchProgress | null;
}

const EMPTY_INTERNAL_STATE: InternalRemoteThreadSearchState = {
  matches: [],
  settledQuery: null,
  settledScopeKey: undefined,
  settledSearcher: null,
  loading: false,
  failed: false,
  hasMore: false,
  unavailableHosts: EMPTY_UNAVAILABLE_HOSTS,
  allHostsFailed: false,
  retryingHosts: false,
  indexProgress: null,
};

/**
 * Debounced live host thread search hook.
 * - Cancels stale in-flight requests via monotonic request ID + AbortController.
 * - Never caches failures (retyping, reconnecting, or reopening retries cleanly).
 * - Preserves `hasMore` (verdict 95) and `unavailableHosts` + targeted peer Retry (verdict 97).
 * - Gracefully degrades to local matches when offline, unavailable, or errored.
 */
export function usePaletteRemoteThreadSearch(input: {
  readonly query: string;
  readonly active: boolean;
  readonly connected: boolean;
  readonly searcher: HostThreadSearcher | null;
  readonly projectIds?: ReadonlyArray<string> | undefined;
  readonly projectId?: string | undefined;
  readonly debounceMs?: number;
  readonly titlesOnly?: boolean;
  readonly kinds?: ReadonlyArray<ThreadKindKnown> | undefined;
  readonly excludeSideChats?: boolean;
}): RemoteThreadSearchState {
  const {
    query,
    active,
    connected,
    searcher,
    projectIds,
    projectId,
    debounceMs = DEFAULT_REMOTE_SEARCH_DEBOUNCE_MS,
    titlesOnly = false,
    kinds,
    excludeSideChats = false,
  } = input;
  const locale = useWebLocale();
  const [state, setState] = useState<InternalRemoteThreadSearchState>(EMPTY_INTERNAL_STATE);
  const [retryNonce, setRetryNonce] = useState(0);
  const retrySearchActiveRef = useRef(false);
  const requestSeqRef = useRef(0);
  const retryPeerControllerRef = useRef<AbortController | null>(null);
  const trimmed = query.trim();
  const hasEmptyProjectScope = projectIds !== undefined && projectIds.length === 0;
  const projectScopeKey =
    projectIds !== undefined
      ? [...new Set(projectIds)].sort().join("\0")
      : projectId !== undefined
        ? projectId
        : "";
  const kindsScopeKey = kinds !== undefined ? [...new Set(kinds)].sort().join(",") : "";
  const scopeKey = `${projectScopeKey}\u0001${kindsScopeKey}\u0001${excludeSideChats ? "1" : "0"}`;
  const effectiveActive = active && !hasEmptyProjectScope;

  const liveRef = useRef({
    effectiveActive,
    connected,
    trimmed,
    searcher,
    titlesOnly,
    projectScopeKey,
    kindsScopeKey,
    excludeSideChats,
    state,
  });
  liveRef.current = {
    effectiveActive,
    connected,
    trimmed,
    searcher,
    titlesOnly,
    projectScopeKey,
    kindsScopeKey,
    excludeSideChats,
    state,
  };

  const retrySearchRef = useRef<() => void>(() => {
    retrySearchActiveRef.current = true;
    setRetryNonce((n) => n + 1);
  });

  const retryFailedPeersRef = useRef<() => void>(() => {
    const live = liveRef.current;
    if (!live.effectiveActive || !live.trimmed || !live.connected || !live.searcher) return;
    if (live.state.retryingHosts) return;
    if (live.state.unavailableHosts.length === 0) {
      if (live.state.failed || live.state.allHostsFailed) {
        retrySearchRef.current();
      }
      return;
    }

    const seq = requestSeqRef.current;
    const failedHosts = live.state.unavailableHosts;
    const hostIds = failedHosts.map((h) => h.host);
    const nameByHost = new Map(failedHosts.map((h) => [h.host, h.name]));
    const wireProjectIds = live.projectScopeKey ? live.projectScopeKey.split("\0") : undefined;
    const wireKinds = live.kindsScopeKey ? (live.kindsScopeKey.split(",") as ThreadKindKnown[]) : undefined;

    retryPeerControllerRef.current?.abort();
    const retryController = new AbortController();
    retryPeerControllerRef.current = retryController;

    setState((prev) => ({
      ...prev,
      retryingHosts: true,
    }));

    void live
      .searcher(
        {
          query: live.trimmed,
          ...(live.titlesOnly ? { titlesOnly: true } : {}),
          ...(wireKinds !== undefined ? { kinds: wireKinds } : {}),
          ...(live.excludeSideChats ? { excludeSideChats: true } : {}),
          ...(wireProjectIds && wireProjectIds.length <= WIRE_SEARCH_PROJECT_IDS_MAX
            ? { projectIds: wireProjectIds }
            : {}),
          hosts: hostIds,
          limit: 20,
        },
        retryController.signal,
      )
      .then((result) => {
        if (requestSeqRef.current !== seq || retryController.signal.aborted) return;
        const rawUnavailable = normalizeUnavailableHosts(result.unavailableHosts) ?? EMPTY_UNAVAILABLE_HOSTS;
        const nextUnavailable: ReadonlyArray<PaletteUnavailableSearchHost> =
          rawUnavailable.length === 0
            ? EMPTY_UNAVAILABLE_HOSTS
            : rawUnavailable.map((entry) => ({
                ...entry,
                name:
                  entry.name === entry.host
                    ? (nameByHost.get(entry.host) ?? entry.name)
                    : entry.name,
              }));
        setState((prev) => ({
          ...prev,
          matches: appendUniqueMatches(prev.matches, result.matches),
          hasMore: prev.hasMore || Boolean(result.hasMore),
          unavailableHosts: nextUnavailable,
          allHostsFailed: prev.allHostsFailed && result.matches.length === 0 && nextUnavailable.length > 0,
          retryingHosts: false,
        }));
      })
      .catch(() => {
        if (requestSeqRef.current !== seq || retryController.signal.aborted) return;
        setState((prev) => ({
          ...prev,
          retryingHosts: false,
        }));
      });
  });

  useEffect(() => {
    retryPeerControllerRef.current?.abort();
    retryPeerControllerRef.current = null;

    if (!effectiveActive || !trimmed || !searcher) {
      requestSeqRef.current++;
      setState(EMPTY_INTERNAL_STATE);
      return;
    }

    if (!connected) {
      requestSeqRef.current++;
      setState(EMPTY_INTERNAL_STATE);
      return;
    }

    const seq = ++requestSeqRef.current;
    const controller = new AbortController();
    const wireProjectIds = projectScopeKey ? projectScopeKey.split("\0") : undefined;
    const wireKinds = kindsScopeKey ? (kindsScopeKey.split(",") as ThreadKindKnown[]) : undefined;
    setState((prev) => {
      const related =
        !prev.failed &&
        !prev.allHostsFailed &&
        prev.settledSearcher === searcher &&
        prev.settledScopeKey === scopeKey &&
        isRelatedSearchQuery(prev.settledQuery, trimmed);
      return {
        matches: related ? prev.matches : [],
        settledQuery: related ? prev.settledQuery : null,
        settledScopeKey: related ? prev.settledScopeKey : undefined,
        settledSearcher: related ? prev.settledSearcher : null,
        loading: true,
        failed: false,
        hasMore: related ? prev.hasMore : false,
        unavailableHosts: related ? prev.unavailableHosts : EMPTY_UNAVAILABLE_HOSTS,
        allHostsFailed: false,
        retryingHosts: false,
        indexProgress: null,
      };
    });

    const isRetry = retrySearchActiveRef.current;
    retrySearchActiveRef.current = false;
    const delay = isRetry ? 0 : debounceMs;
    const timer = setTimeout(() => {
      void searcher(
        {
          query: trimmed,
          ...(titlesOnly ? { titlesOnly: true } : {}),
          ...(wireKinds !== undefined ? { kinds: wireKinds } : {}),
          ...(excludeSideChats ? { excludeSideChats: true } : {}),
          ...(wireProjectIds && wireProjectIds.length <= WIRE_SEARCH_PROJECT_IDS_MAX
            ? { projectIds: wireProjectIds }
            : {}),
          limit: 20,
        },
        controller.signal,
      )
        .then((result) => {
          if (requestSeqRef.current !== seq || controller.signal.aborted) return;
          const indexProgress =
            result.indexComplete === false && result.indexProgress
              ? result.indexProgress
              : null;
          const unavailableHosts =
            normalizeUnavailableHosts(result.unavailableHosts) ?? EMPTY_UNAVAILABLE_HOSTS;
          const allHostsFailed = Boolean(result.allHostsFailed);
          setState({
            matches: result.matches,
            settledQuery: trimmed,
            settledScopeKey: scopeKey,
            settledSearcher: searcher,
            loading: false,
            failed: allHostsFailed,
            hasMore: Boolean(result.hasMore),
            unavailableHosts,
            allHostsFailed,
            retryingHosts: false,
            indexProgress,
          });
        })
        .catch((err: unknown) => {
          if (requestSeqRef.current !== seq || controller.signal.aborted) return;
          setState({
            matches: [],
            settledQuery: trimmed,
            settledScopeKey: scopeKey,
            settledSearcher: searcher,
            loading: false,
            failed: true,
            hasMore: false,
            unavailableHosts: EMPTY_UNAVAILABLE_HOSTS,
            allHostsFailed: isUnreachableSearchError(err),
            retryingHosts: false,
            indexProgress: null,
          });
        });
    }, delay);

    return () => {
      clearTimeout(timer);
      controller.abort();
      retryPeerControllerRef.current?.abort();
      retryPeerControllerRef.current = null;
    };
  }, [effectiveActive, connected, debounceMs, scopeKey, trimmed, searcher, titlesOnly, retryNonce]);

  const retryFailedPeers = retryFailedPeersRef.current;
  const retrySearch = retrySearchRef.current;

  // Synchronous render-1 projection so query transitions never flash stale results,
  // stale errors, or a premature empty state before the debounce effect commits.
  if (!effectiveActive || !trimmed || !searcher) {
    return EMPTY_REMOTE_STATE;
  }
  if (!connected) {
    return {
      ...EMPTY_REMOTE_STATE,
      settledQuery: trimmed,
      failed: true,
      allHostsFailed: true,
      statusMessage: webT("search.offlineLocalFallback", undefined, locale),
      retryFailedPeers,
      retrySearch,
    };
  }
  if (
    state.settledQuery === trimmed &&
    state.settledScopeKey === scopeKey &&
    state.settledSearcher === searcher &&
    !state.loading
  ) {
    const statusMessage = state.failed
      ? webT("search.messagesFailedLocalFallback", undefined, locale)
      : state.indexProgress
        ? webT(
            "search.indexingProgress",
            { indexed: state.indexProgress.indexed, total: state.indexProgress.total },
            locale,
          )
        : null;
    return {
      matches: state.matches,
      settledQuery: state.settledQuery,
      loading: false,
      failed: state.failed,
      hasMore: state.hasMore,
      unavailableHosts: state.unavailableHosts,
      allHostsFailed: state.allHostsFailed,
      retryingHosts: state.retryingHosts,
      retryFailedPeers,
      retrySearch,
      statusMessage,
      indexProgress: state.indexProgress,
    };
  }
  const related =
    !state.failed &&
    !state.allHostsFailed &&
    state.settledSearcher === searcher &&
    state.settledScopeKey === scopeKey &&
    isRelatedSearchQuery(state.settledQuery, trimmed);
  return {
    matches: related ? state.matches : [],
    settledQuery: related ? state.settledQuery : null,
    loading: true,
    failed: false,
    hasMore: related ? state.hasMore : false,
    unavailableHosts: related ? state.unavailableHosts : EMPTY_UNAVAILABLE_HOSTS,
    allHostsFailed: false,
    retryingHosts: false,
    retryFailedPeers,
    retrySearch,
    statusMessage: null,
    indexProgress: null,
  };
}
