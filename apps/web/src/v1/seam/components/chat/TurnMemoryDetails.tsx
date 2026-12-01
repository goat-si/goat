// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/TurnMemoryDetails.tsx @916b5cc.
// Surfaces turn memory provenance (recalled memories, reads, and writes) under a user message row
// via a compact neutral progressive-disclosure trigger, returning null when no provenance exists.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useState, useSyncExternalStore } from "react";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import type { LogLine } from "../../../../host/wire.ts";
import { BrainIcon, ChevronDownIcon } from "../../../components/solar";
import { Badge } from "../../../components/ui/badge";
import type { TimelineRow } from "../../../components/chat/timelineRowContext";
import { cn } from "../../../lib/utils";
import { useTimelineThreadId } from "../../goat2/timeline/threadContext.ts";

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

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function readString(value: unknown): string | null {
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : null;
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
    return key ? `project: ${key}` : "project";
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
        } else if (query) {
          entries.push({
            id: readString(event.id) ?? `${prefix}-ev-${idx}`,
            kind: eventKind,
            query,
          });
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

function extractFromLogLines(lines: ReadonlyArray<LogLine>, runId: string | null | undefined): TurnMemoryEntry[] {
  if (!runId || lines.length === 0) return [];
  const entries: TurnMemoryEntry[] = [];
  for (const line of lines) {
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if ((item.runId ?? line.runId) !== runId) continue;
    if (item.type !== "dynamic_tool" || !item.toolName) continue;
    const lower = item.toolName.toLowerCase();
    let kind: TurnMemoryEntryKind | null = null;
    if (lower.includes("memory_search") || lower.includes("memory.search")) kind = "recalled";
    else if (lower.includes("memory_read") || lower.includes("memory.read")) kind = "read";
    else if (lower.includes("memory_write") || lower.includes("memory.write")) kind = "write";
    else if (lower.includes("memory_forget") || lower.includes("memory.forget")) kind = "forgotten";
    if (!kind) continue;
    const args = asRecord(item.input);
    entries.push({
      id: item.id,
      kind,
      query: readString(args?.query),
      scope: readScopeLabel(args?.scope),
      source: readString(args?.path) ?? readString(args?.memoryId) ?? item.toolName,
      excerpt: readString(args?.sentence) ?? null,
    });
  }
  return entries;
}

/** Extracts turn memory provenance from a user message row (and optionally its run's log lines). */
export function extractTurnMemoryProvenance(
  row: Extract<TimelineRow, { kind: "message" }>,
  logLines: ReadonlyArray<LogLine> = EMPTY_LINES,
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

  for (const entry of extractFromLogLines(logLines, row.message.runId)) {
    if (seen.has(entry.id)) continue;
    seen.add(entry.id);
    entries.push(entry);
  }

  if (entries.length === 0 && !truncated && !incomplete) return null;
  return { entries, truncated, incomplete };
}

const ENTRY_KIND_LABEL: Readonly<Record<TurnMemoryEntryKind, string>> = {
  recalled: "Recalled",
  provided: "Provided",
  read: "Read",
  write: "Saved",
  forgotten: "Forgotten",
};

function summaryLabelFor(provenance: TurnMemoryProvenance): string {
  const recalledCount = provenance.entries.filter(
    (entry) => entry.kind === "recalled" || entry.kind === "provided",
  ).length;
  const readCount = provenance.entries.filter((entry) => entry.kind === "read").length;
  const writeCount = provenance.entries.filter((entry) => entry.kind === "write").length;
  const parts: string[] = [];
  if (recalledCount > 0) parts.push(`${recalledCount} recalled`);
  if (readCount > 0) parts.push(`${readCount} read`);
  if (writeCount > 0) parts.push(`${writeCount} saved`);
  if (parts.length === 0) {
    const total = provenance.entries.length;
    parts.push(total === 0 ? "activity recorded" : `${total} ${total === 1 ? "entry" : "entries"}`);
  }
  return `Memory · ${parts.join(" · ")}`;
}

export function UserMessageTurnMemory({
  row,
}: {
  readonly row: Extract<TimelineRow, { kind: "message" }>;
}) {
  const [open, setOpen] = useState(false);
  const client = useOptionalHostClient();
  const timelineThreadId = useTimelineThreadId();
  const threadId = row.projectedItem?.item.threadId ?? timelineThreadId ?? null;
  const canReadSnapshot =
    client !== null &&
    threadId !== null &&
    typeof client.subscribe === "function" &&
    typeof client.getSnapshot === "function";

  const logLines = useSyncExternalStore(
    canReadSnapshot ? client.subscribe : NO_SUBSCRIBE,
    () => (canReadSnapshot ? (client.getSnapshot().state.threads[threadId]?.lines ?? EMPTY_LINES) : EMPTY_LINES),
  );

  const provenance = extractTurnMemoryProvenance(row, logLines);
  if (provenance === null) return null;

  const triggerLabel = summaryLabelFor(provenance);

  return (
    <div
      data-turn-memory=""
      className="ml-auto mt-1 flex w-fit max-w-full flex-col items-end text-xs text-muted-foreground"
    >
      <button
        type="button"
        aria-expanded={open}
        data-turn-memory-trigger=""
        onClick={() => setOpen((value) => !value)}
        className="inline-flex items-center gap-1.5 rounded-md border border-border/60 bg-card/40 px-2 py-0.5 text-2xs font-medium text-muted-foreground transition-colors hover:bg-accent/50 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
      >
        <BrainIcon aria-hidden="true" className="size-3 shrink-0" />
        <span>{triggerLabel}</span>
        <ChevronDownIcon
          aria-hidden="true"
          className={cn("size-3 shrink-0 transition-transform", open && "rotate-180")}
        />
      </button>

      {open ? (
        <div
          data-turn-memory-panel=""
          className="mt-1.5 w-full max-w-md space-y-2 rounded-lg border border-border/70 bg-card/60 p-2.5 text-left text-xs text-foreground shadow-xs"
        >
          {provenance.entries.length === 0 ? (
            <p className="text-muted-foreground">
              Some memory activity could not be shown or recorded.
            </p>
          ) : (
            <ul className="space-y-1.5">
              {provenance.entries.map((entry) => (
                <li
                  key={entry.id}
                  data-turn-memory-entry=""
                  className="space-y-1 rounded-md border border-border/50 bg-background/70 px-2.5 py-1.5"
                >
                  <div className="flex flex-wrap items-center gap-1.5">
                    <Badge size="sm" variant="secondary">
                      {ENTRY_KIND_LABEL[entry.kind]}
                    </Badge>
                    {entry.scope ? (
                      <span
                        data-turn-memory-scope=""
                        className="rounded-sm bg-muted px-1.5 py-0.5 text-3xs text-muted-foreground"
                      >
                        {entry.scope}
                      </span>
                    ) : null}
                    {entry.source ? (
                      <code
                        data-turn-memory-source=""
                        className="min-w-0 truncate font-mono text-3xs text-muted-foreground"
                      >
                        {entry.source}
                        {entry.revisionId ? ` · rev ${entry.revisionId}` : ""}
                      </code>
                    ) : null}
                  </div>
                  {entry.query ? (
                    <p className="text-2xs text-muted-foreground">Query: {entry.query}</p>
                  ) : null}
                  {entry.excerpt ? (
                    <p className="leading-relaxed text-foreground/90">{entry.excerpt}</p>
                  ) : null}
                </li>
              ))}
            </ul>
          )}

          {provenance.truncated ? (
            <p className="text-2xs text-muted-foreground">
              Only the first recorded memory entries are shown.
            </p>
          ) : null}
          {provenance.incomplete ? (
            <p className="text-2xs text-muted-foreground">
              Some memory activity could not be recorded.
            </p>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
