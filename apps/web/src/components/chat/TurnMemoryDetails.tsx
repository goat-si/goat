// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/TurnMemoryDetails.tsx @916b5cc.
// Surfaces turn memory provenance as expandable work-log rows, omitting empty groups.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { createContext, useContext, useState, useSyncExternalStore } from "react";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { LogLine } from "../../host/wire.ts";
import { useWebT, webT, type WebTranslationKey } from "../../i18n/index.ts";
import { BrainIcon, ChevronRightIcon } from "../solar";
import { Badge } from "../ui/badge";
import { Spinner } from "../ui/spinner";
import type { TimelineRow } from "./timelineRowContext";
import { TurnMemoryHiddenContext, useTimelineThreadId } from "../../timeline/threadContext.ts";
import { WorkLogRow, WorkLogDetails } from "./WorkLog";
import { createTurnMemoryViewScheduler, turnMemoryKey } from "./turnMemoryViewScheduler.ts";
import { findHistoryAddress } from "../../timeline/hostItems.ts";
import { threadKey, threadKeyParts } from "../../host/threadIdentity.ts";
import { registerIdleReclaimer } from "../../lib/idleMemoryReclaim.ts";
import { recallActivity } from "./recallActivity.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import { asRecord, asNonEmptyString as readString } from "~/lib/records.ts";
export { useTimelineThreadId, createTurnMemoryViewScheduler, TurnMemoryHiddenContext };
export { selectTimelineMemoryKeys } from "./turnMemoryVisibility.ts";

/**
 * The host client the timeline's memory receipts use (MessagesTimeline imports it as useOptionalHostClient): none where
 * turn memory is hidden, so the lifted timeline starts no receipt scheduler and asks the host for nothing it won't show.
 */
function useTurnMemoryHostClient() {
  const hidden = useContext(TurnMemoryHiddenContext);
  const client = useOptionalHostClient();
  return hidden ? null : client;
}
export { useTurnMemoryHostClient as useOptionalHostClient };

export type TurnMemoryEntryKind = "recalled" | "provided" | "read" | "write" | "forgotten";

export interface TurnMemoryEntry {
  readonly id: string;
  readonly kind: TurnMemoryEntryKind;
  readonly excerpt?: string | null;
  readonly query?: string | null;
  readonly scope?: string | null;
  readonly source?: string | null;
  readonly revisionId?: string | null;
}

export interface TurnMemoryProvenance {
  readonly entries: ReadonlyArray<TurnMemoryEntry>;
  readonly truncated?: boolean;
  readonly incomplete?: boolean;
}

const NO_SUBSCRIBE = () => () => {};
const EMPTY_LINES: ReadonlyArray<LogLine> = [];
export const TurnMemoryViewContext = createContext<ReturnType<typeof createTurnMemoryViewScheduler> | null>(null);

/** Resolve the same source identity used by the memory row, including forked history. */
export function timelineMemoryKey(
  row: TimelineRow,
  client: NonNullable<ReturnType<typeof useOptionalHostClient>>,
  timelineThreadId: string | null,
) {
  const user = row.kind === "message" && row.showMemoryWork ? row :
    row.kind === "turn-fold" && row.expanded ? row.memoryUserRow : undefined;
  if (!user || user.message.role !== "user" || user.message.inputIntent === "steer" ||
      user.message.inputIntent === "promoted_queued_to_steer") return null;
  const sourceThreadId = user.projectedItem?.sourceThreadId ?? user.projectedItem?.item.threadId ?? timelineThreadId;
  if (!sourceThreadId) return null;
  const address = user.projectedItem ? findHistoryAddress(client, sourceThreadId, user.projectedItem.sourceItemId)?.address : undefined;
  const threadId = scopeMemoryThread(address?.sourceThreadId ?? sourceThreadId, timelineThreadId);
  const turnId = address?.originalRunId ?? user.message.runId;
  return turnId ? { threadId, turnId } : null;
}

function scopeMemoryThread(sourceThreadId: string, timelineThreadId: string | null): string {
  if (threadKeyParts(sourceThreadId)) return sourceThreadId;
  const owner = timelineThreadId && threadKeyParts(timelineThreadId);
  return owner ? threadKey(sourceThreadId, { nodeId: owner.nodeId }) : sourceThreadId;
}

function readScopeLabel(scope: unknown): string | null {
  if (typeof scope === "string" && scope.trim()) return scope.trim();
  const obj = asRecord(scope);
  if (!obj) return null;
  const kind = readString(obj.kind);
  if (!kind) return null;
  if (kind === "project") {
    const projectKey = asRecord(obj.projectKey);
    const key = readString(projectKey?.groupingKey) ?? readString(projectKey?.sharedProjectId);
    return key ? webT("turnMemory.scopeProject", { key }) : webT("turnMemory.scopeProjectDefault");
  }
  return kind;
}

function normalizeEntryKind(raw: unknown, fallback: TurnMemoryEntryKind): TurnMemoryEntryKind {
  if (typeof raw !== "string") return fallback;
  const lower = raw.toLowerCase();
  if (lower === "automatic" || lower === "provided") return "provided";
  if (lower === "recall" || lower === "recalled" || lower === "search") return "recalled";
  if (lower === "read") return "read";
  if (lower === "write" || lower === "saved" || lower === "save") return "write";
  if (lower === "forget" || lower === "forgotten") return "forgotten";
  return fallback;
}

function parseEntryList(
  rawList: unknown,
  defaultKind: TurnMemoryEntryKind,
  query: string | null,
  prefix: string,
): TurnMemoryEntry[] {
  if (!Array.isArray(rawList)) return [];
  const entries: TurnMemoryEntry[] = [];
  for (let index = 0; index < rawList.length; index += 1) {
    const item = asRecord(rawList[index]);
    if (!item) {
      if (typeof rawList[index] === "string" && rawList[index].trim()) {
        entries.push({
          id: `${prefix}-${index}`,
          kind: defaultKind,
          excerpt: rawList[index].trim(),
          query,
        });
      }
      continue;
    }
    const id =
      readString(item.memoryId) ??
      readString(item.id) ??
      readString(item.path) ??
      `${prefix}-${index}`;
    const excerpt =
      readString(item.excerpt) ??
      readString(item.summary) ??
      readString(item.text) ??
      readString(item.content) ??
      null;
    const scope = readScopeLabel(item.scope);
    const source =
      readString(item.source) ??
      readString(item.path) ??
      readString(item.memoryId) ??
      null;
    const revisionId = readString(item.revisionId);
    const entryQuery = readString(item.query) ?? query;
    const kind = normalizeEntryKind(item.kind, defaultKind);
    entries.push({
      id,
      kind,
      excerpt,
      query: entryQuery,
      scope,
      source,
      revisionId,
    });
  }
  return entries;
}

function extractFromContainer(container: Record<string, unknown> | null, prefix: string): TurnMemoryProvenance | null {
  if (!container) return null;
  const entries: TurnMemoryEntry[] = [];
  let truncated = false;
  let incomplete = false;

  const receipt = asRecord(container.turnMemory) ?? asRecord(container.memory);
  if (receipt) {
    if (receipt.truncated === true) truncated = true;
    if (receipt.incomplete === true) incomplete = true;
    if (Array.isArray(receipt.events)) {
      for (let idx = 0; idx < receipt.events.length; idx += 1) {
        const event = asRecord(receipt.events[idx]);
        if (!event) continue;
        const eventKind = normalizeEntryKind(event.kind, "recalled");
        const query = readString(event.query);
        const eventItems = parseEntryList(event.items, eventKind, query, `${prefix}-ev-${idx}`);
        if (eventItems.length > 0) {
          entries.push(...eventItems);
        }
      }
    }
    entries.push(...parseEntryList(receipt.entries, "recalled", null, `${prefix}-entry`));
    entries.push(...parseEntryList(receipt.recalled, "recalled", null, `${prefix}-recalled`));
    entries.push(...parseEntryList(receipt.reads, "read", null, `${prefix}-read`));
    entries.push(...parseEntryList(receipt.writes, "write", null, `${prefix}-write`));
  }

  entries.push(...parseEntryList(container.recalledMemories, "recalled", null, `${prefix}-rm`));
  entries.push(...parseEntryList(container.memoryReads, "read", null, `${prefix}-mr`));
  entries.push(...parseEntryList(container.memoryWrites, "write", null, `${prefix}-mw`));
  entries.push(...parseEntryList(container.memories, "recalled", null, `${prefix}-mem`));

  if (entries.length === 0 && !truncated && !incomplete) return null;
  return { entries, truncated, incomplete };
}

export function turnMemoryProvenanceFromReceipt(receipt: unknown): TurnMemoryProvenance | null {
  return extractFromContainer(asRecord({ turnMemory: receipt }), "host");
}

const GOAT_CALL_TOOL_RE =
  /^(?:(?:mcp[-_]{1,2})?goat(?:__|[-_.:/ ]|\s*·\s*)|goat-\S+_)?goat[._]call$/iu;

function classifyMemoryToolName(name: string): TurnMemoryEntryKind | null {
  const lower = name.toLowerCase();
  if (
    lower.includes("memory_search") ||
    lower.includes("memory.search") ||
    lower.includes("memory_recall") ||
    lower.includes("memory.recall")
  ) {
    return "recalled";
  }
  if (lower.includes("memory_read") || lower.includes("memory.read")) return "read";
  if (lower.includes("memory_write") || lower.includes("memory.write")) return "write";
  if (lower.includes("memory_forget") || lower.includes("memory.forget")) return "forgotten";
  return null;
}

const EMPTY_MEMORY_ENTRIES: ReadonlyArray<TurnMemoryEntry> = [];
const MAX_CACHED_RUN_MEMORY_ENTRIES = 256;
let logMemoryIndex = new WeakMap<ReadonlyArray<LogLine>, ReadonlyMap<string, ReadonlyArray<TurnMemoryEntry>>>();
const stableRunMemoryEntries = new Map<string, ReadonlyArray<TurnMemoryEntry>>();

registerIdleReclaimer(({ reason }) => {
  if (reason !== "memory-watchdog" && reason !== "window-hidden" && globalThis.document?.visibilityState !== "hidden") return;
  logMemoryIndex = new WeakMap();
  stableRunMemoryEntries.clear();
});

function sameTurnMemoryEntries(a: ReadonlyArray<TurnMemoryEntry>, b: ReadonlyArray<TurnMemoryEntry>): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    const x = a[i];
    const y = b[i];
    if (!x || !y) return false;
    if (
      x.id !== y.id ||
      x.kind !== y.kind ||
      x.query !== y.query ||
      x.scope !== y.scope ||
      x.source !== y.source ||
      x.revisionId !== y.revisionId ||
      x.excerpt !== y.excerpt
    ) {
      return false;
    }
  }
  return true;
}

/**
 * Indexes memory tool entries across all runs in a log array once per array reference, preserving
 * per-run array identity across appends so historical TurnMemoryGroups rows never re-render when
 * later turns append new log lines.
 */
function memoryEntriesByRun(lines: ReadonlyArray<LogLine>): ReadonlyMap<string, ReadonlyArray<TurnMemoryEntry>> {
  const hit = logMemoryIndex.get(lines);
  if (hit !== undefined) return hit;
  const grouped = new Map<string, TurnMemoryEntry[]>();
  for (const line of lines) {
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    const lineRunId = item.runId ?? line.runId;
    if (!lineRunId) continue;
    if (item.type !== "dynamic_tool" || !item.toolName) continue;
    const rawInput = asRecord(item.input);
    let kind = classifyMemoryToolName(item.toolName);
    let effectiveName = item.toolName;
    let isGoatCall = false;
    if (!kind && GOAT_CALL_TOOL_RE.test(item.toolName.trim())) {
      const invokedPath = readString(rawInput?.path);
      if (invokedPath) {
        const pathKind = classifyMemoryToolName(invokedPath);
        if (pathKind) {
          kind = pathKind;
          effectiveName = invokedPath;
          isGoatCall = true;
        }
      }
    }
    if (!kind) continue;
    const innerArgs = isGoatCall ? asRecord(rawInput?.args) : rawInput;
    const readArg = (field: string): string | null =>
      readString(innerArgs?.[field]) ??
      (isGoatCall && field === "path" ? null : readString(rawInput?.[field]));
    const scopeValue = innerArgs?.scope ?? rawInput?.scope;
    const entry: TurnMemoryEntry = {
      id: item.id,
      kind,
      query: readArg("query"),
      scope: readScopeLabel(scopeValue),
      source: readArg("path") ?? readArg("memoryId") ?? effectiveName,
      excerpt: readArg("sentence") ?? null,
    };
    const bucket = grouped.get(lineRunId);
    if (bucket) bucket.push(entry);
    else grouped.set(lineRunId, [entry]);
  }
  const result = new Map<string, ReadonlyArray<TurnMemoryEntry>>();
  for (const [runId, entries] of grouped) {
    const cacheKey = `${runId}\0${entries[0]?.id ?? ""}`;
    const cached = stableRunMemoryEntries.get(cacheKey);
    if (cached && sameTurnMemoryEntries(cached, entries)) {
      stableRunMemoryEntries.delete(cacheKey);
      stableRunMemoryEntries.set(cacheKey, cached);
      result.set(runId, cached);
    } else {
      stableRunMemoryEntries.delete(cacheKey);
      stableRunMemoryEntries.set(cacheKey, entries);
      if (stableRunMemoryEntries.size > MAX_CACHED_RUN_MEMORY_ENTRIES) {
        const oldest = stableRunMemoryEntries.keys().next().value;
        if (oldest !== undefined) stableRunMemoryEntries.delete(oldest);
      }
      result.set(runId, entries);
    }
  }
  logMemoryIndex.set(lines, result);
  return result;
}

function extractFromLogLines(lines: ReadonlyArray<LogLine>, runId: string | null | undefined): ReadonlyArray<TurnMemoryEntry> {
  if (!runId || lines.length === 0) return EMPTY_MEMORY_ENTRIES;
  return memoryEntriesByRun(lines).get(runId) ?? EMPTY_MEMORY_ENTRIES;
}

function mergeRowAndLogProvenance(
  row: Extract<TimelineRow, { kind: "message" }>,
  logEntries: ReadonlyArray<TurnMemoryEntry>,
): TurnMemoryProvenance | null {
  const inputIntent = row.message.inputIntent;
  if (inputIntent === "steer" || inputIntent === "promoted_queued_to_steer") {
    return null;
  }

  const sources = [
    extractFromContainer(asRecord(row), "row"),
    extractFromContainer(asRecord(row.message), "msg"),
    extractFromContainer(asRecord(row.message.context), "ctx"),
    extractFromContainer(asRecord(row.projectedItem?.item), "item"),
  ];

  const entries: TurnMemoryEntry[] = [];
  const seen = new Set<string>();
  let truncated = false;
  let incomplete = false;

  for (const source of sources) {
    if (!source) continue;
    if (source.truncated) truncated = true;
    if (source.incomplete) incomplete = true;
    for (const entry of source.entries) {
      if (seen.has(entry.id)) continue;
      seen.add(entry.id);
      entries.push(entry);
    }
  }

  for (const entry of logEntries) {
    if (seen.has(entry.id)) continue;
    seen.add(entry.id);
    entries.push(entry);
  }

  if (entries.length === 0 && !truncated && !incomplete) return null;
  return { entries, truncated, incomplete };
}

/** Extracts turn memory provenance from a user message row (and optionally its run's log lines or pre-indexed log entries). */
export function extractTurnMemoryProvenance(
  row: Extract<TimelineRow, { kind: "message" }>,
  logLines: ReadonlyArray<LogLine> = EMPTY_LINES,
  sourceRunId: string | null | undefined = row.message.runId,
  preExtractedEntries?: ReadonlyArray<TurnMemoryEntry>,
): TurnMemoryProvenance | null {
  return mergeRowAndLogProvenance(
    row,
    preExtractedEntries ?? extractFromLogLines(logLines, sourceRunId),
  );
}

const ENTRY_KIND_LABEL_KEY: Readonly<Record<TurnMemoryEntryKind, WebTranslationKey>> = {
  recalled: "turnMemory.kind.recalled",
  provided: "turnMemory.kind.provided",
  read: "turnMemory.kind.read",
  write: "turnMemory.kind.write",
  forgotten: "turnMemory.kind.forgotten",
};

type MemoryGroup = "recalled" | "read" | "write" | "forgotten";
const GROUPS: ReadonlyArray<MemoryGroup> = ["recalled", "read", "write", "forgotten"];
const SUMMARY_KEYS: Record<MemoryGroup, WebTranslationKey> = {
  recalled: "turnMemory.summary.recalled",
  read: "turnMemory.summary.read",
  write: "turnMemory.summary.saved",
  forgotten: "turnMemory.summary.forgotten",
};

function summaryKey(group: MemoryGroup, count: number): WebTranslationKey {
  if (count === 1 && group === "recalled") return "turnMemory.summary.recalledOne";
  if (count === 1 && group === "write") return "turnMemory.summary.savedOne";
  if (count === 1 && group === "read") return "turnMemory.summary.readOne";
  if (count === 1 && group === "forgotten") return "turnMemory.summary.forgottenOne";
  return SUMMARY_KEYS[group];
}

const READ_EMPTY_MEMORY_ENTRIES = () => EMPTY_MEMORY_ENTRIES;
const READ_NO_RECEIPT = () => undefined;

export function UserMessageTurnMemory({ row }: { readonly row: Extract<TimelineRow, { kind: "message" }> }) {
  const hidden = useContext(TurnMemoryHiddenContext);
  const inputIntent = row.message.inputIntent;
  if (hidden || inputIntent === "steer" || inputIntent === "promoted_queued_to_steer") return null;
  return <TurnMemoryGroups row={row} />;
}

function TurnMemoryGroups({ row }: { readonly row: Extract<TimelineRow, { kind: "message" }> }) {
  const t = useWebT();
  const [open, setOpen] = useState<ReadonlySet<MemoryGroup>>(() => new Set());
  const client = useOptionalHostClient();
  const scheduler = useContext(TurnMemoryViewContext);
  const timelineThreadId = useTimelineThreadId();
  const sourceThreadId = row.projectedItem?.sourceThreadId ?? row.projectedItem?.item.threadId ?? timelineThreadId ?? null;
  const address = client && sourceThreadId && row.projectedItem
    ? findHistoryAddress(client, sourceThreadId, row.projectedItem.sourceItemId)?.address : undefined;
  const threadId = sourceThreadId ? scopeMemoryThread(address?.sourceThreadId ?? sourceThreadId, timelineThreadId) : null;
  const runId = address?.originalRunId ?? row.message.runId;
  const activity = useSyncExternalStore(
    recallActivity.subscribe,
    () => threadId && runId ? recallActivity.getSnapshot(threadId, runId) : null,
  );
  const receiptKey = threadId && runId ? turnMemoryKey({ threadId, turnId: runId }) : null;
  const receipt = useSyncExternalStore(
    scheduler && receiptKey ? scheduler.subscribe : NO_SUBSCRIBE,
    scheduler && receiptKey ? () => scheduler.getSnapshot().get(receiptKey) : READ_NO_RECEIPT,
    READ_NO_RECEIPT,
  );
  const remoteProvenance = receipt ? turnMemoryProvenanceFromReceipt(receipt) : null;
  const canReadLogEntries =
    remoteProvenance === null &&
    client !== null &&
    threadId !== null &&
    runId != null &&
    typeof client.subscribe === "function" &&
    typeof client.getSnapshot === "function";
  const logMemoryEntries = useSyncExternalStore(
    canReadLogEntries ? client.subscribe : NO_SUBSCRIBE,
    canReadLogEntries
      ? () => extractFromLogLines(client.getSnapshot().state.threads[threadId]?.lines ?? EMPTY_LINES, runId)
      : READ_EMPTY_MEMORY_ENTRIES,
    READ_EMPTY_MEMORY_ENTRIES,
  );
  const local = extractTurnMemoryProvenance(
    row,
    EMPTY_LINES,
    runId,
    remoteProvenance ? EMPTY_MEMORY_ENTRIES : logMemoryEntries,
  );
  const entries = [...(local?.entries ?? [])];
  const seen = new Set(entries.map((entry) => entry.id));
  for (const entry of remoteProvenance?.entries ?? []) {
    if (!seen.has(entry.id)) { entries.push(entry); seen.add(entry.id); }
  }
  const truncated = local?.truncated || remoteProvenance?.truncated;
  const incomplete = local?.incomplete || remoteProvenance?.incomplete;
  return <>{GROUPS.map((group) => {
    const groupEntries = entries.filter((entry) => group === "recalled"
      ? entry.kind === "recalled" || entry.kind === "provided"
      : entry.kind === group);
    if (group === "recalled" && activity?.status === "running") {
      return <WorkLogRow key={group} data-turn-memory="recalled" data-recall-running=""
        icon={<Spinner className="size-3.5 shrink-0" />} label={t("turnMemory.searching")} />;
    }
    if (group === "recalled" && activity?.status === "finished" && groupEntries.length === 0) {
      return <WorkLogRow key={group} data-turn-memory="recalled"
        icon={<BrainIcon aria-hidden="true" className="size-3.5" />}
        label={t(summaryKey("recalled", activity.count), { count: activity.count })} />;
    }
    if (groupEntries.length === 0) return null;
    const expanded = open.has(group);
    const toggle = () => setOpen((previous) => {
      const next = new Set(previous);
      if (next.has(group)) next.delete(group); else next.add(group);
      return next;
    });
    return <WorkLogRow key={group} data-turn-memory={group}
      icon={<BrainIcon aria-hidden="true" className="size-3.5" />}
      label={t(summaryKey(group, groupEntries.length), { count: groupEntries.length })}
      trailing={<ChevronRightIcon aria-hidden="true" className={expanded ? "size-3.5 rotate-90" : "size-3.5"} />}
      toggle={{ role: "button", tabIndex: 0, "aria-expanded": expanded, onClick: toggle,
        onKeyDown: (event) => { if (!isImeComposingEvent(event) && (event.key === "Enter" || event.key === " ")) { event.preventDefault(); toggle(); } } }}>
      {expanded ? <WorkLogDetails kind="text"><div data-turn-memory-panel="" className="space-y-2 text-xs">
        <ul className="space-y-1.5">{groupEntries.map((entry) => <li key={entry.id} data-turn-memory-entry="" className="space-y-1 rounded-md border border-border/50 bg-background/70 px-2.5 py-1.5">
          <div className="flex flex-wrap items-center gap-1.5"><Badge size="sm" variant="secondary">{t(ENTRY_KIND_LABEL_KEY[entry.kind])}</Badge>
            {entry.scope ? <span data-turn-memory-scope="" className="rounded-sm bg-muted px-1.5 py-0.5 text-xs text-muted-foreground">{entry.scope}</span> : null}
            {entry.source ? <code data-turn-memory-source="" className="min-w-0 truncate font-mono text-xs text-muted-foreground">{entry.source}{entry.revisionId ? ` ${t("chat.memoryRevision", { revision: entry.revisionId })}` : ""}</code> : null}
          </div>
          {entry.query ? <p className="text-xs text-muted-foreground">{t("turnMemory.query", { query: entry.query })}</p> : null}
          {entry.excerpt ? <p className="leading-relaxed text-foreground/90">{entry.excerpt}</p> : null}
        </li>)}</ul>
        {truncated ? <p className="text-muted-foreground">{t("turnMemory.truncated")}</p> : null}
        {incomplete ? <p className="text-muted-foreground">{t("turnMemory.incomplete")}</p> : null}
      </div></WorkLogDetails> : null}
    </WorkLogRow>;
  })}</>;
}
