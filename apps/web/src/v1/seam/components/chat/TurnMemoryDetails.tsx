// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/TurnMemoryDetails.tsx @916b5cc.
// Surfaces turn memory provenance (recalled memories, reads, and writes) under a user message row
// via a compact neutral progressive-disclosure trigger, returning null when no provenance exists.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useContext, useEffect, useState, useSyncExternalStore } from "react";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import type { LogLine } from "../../../../host/wire.ts";
import { useWebT, webT, type WebTranslationKey } from "../../../../i18n/index.ts";
import { BrainIcon, ChevronDownIcon } from "../../../components/solar";
import { Badge } from "../../../components/ui/badge";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import type { TimelineRow } from "../../../components/chat/timelineRowContext";
import { cn } from "../../../lib/utils";
import {
  useTimelineCopyToComposer,
  useTimelineThreadId,
  TimelineCheckpointPendingContext,
} from "../../goat2/timeline/threadContext.ts";
import { memoryTurnReceipt } from "../../../../host/memoryReview.ts";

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

function extractFromLogLines(lines: ReadonlyArray<LogLine>, runId: string | null | undefined): TurnMemoryEntry[] {
  if (!runId || lines.length === 0) return [];
  const entries: TurnMemoryEntry[] = [];
  for (const line of lines) {
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if ((item.runId ?? line.runId) !== runId) continue;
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
    entries.push({
      id: item.id,
      kind,
      query: readArg("query"),
      scope: readScopeLabel(scopeValue),
      source: readArg("path") ?? readArg("memoryId") ?? effectiveName,
      excerpt: readArg("sentence") ?? null,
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

const ENTRY_KIND_LABEL_KEY: Readonly<Record<TurnMemoryEntryKind, WebTranslationKey>> = {
  recalled: "turnMemory.kind.recalled",
  provided: "turnMemory.kind.provided",
  read: "turnMemory.kind.read",
  write: "turnMemory.kind.write",
  forgotten: "turnMemory.kind.forgotten",
};

function summaryLabelFor(
  provenance: TurnMemoryProvenance,
  t: (key: WebTranslationKey, vars?: Readonly<Record<string, string | number>>) => string,
): string {
  const recalledCount = provenance.entries.filter(
    (entry) => entry.kind === "recalled" || entry.kind === "provided",
  ).length;
  const readCount = provenance.entries.filter((entry) => entry.kind === "read").length;
  const writeCount = provenance.entries.filter((entry) => entry.kind === "write").length;
  const parts: string[] = [];
  if (recalledCount > 0) parts.push(t("turnMemory.summary.recalled", { count: recalledCount }));
  if (readCount > 0) parts.push(t("turnMemory.summary.read", { count: readCount }));
  if (writeCount > 0) parts.push(t("turnMemory.summary.saved", { count: writeCount }));
  if (parts.length === 0) {
    const total = provenance.entries.length;
    parts.push(
      total === 0
        ? t("turnMemory.summary.activityRecorded")
        : total === 1
          ? t("turnMemory.summary.entryOne", { count: total })
          : t("turnMemory.summary.entryOther", { count: total }),
    );
  }
  return `${t("turnMemory.title")} · ${parts.join(" · ")}`;
}

export function UserMessageTurnMemory({
  row,
}: {
  readonly row: Extract<TimelineRow, { kind: "message" }>;
}) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const client = useOptionalHostClient();
  const [remoteProvenance, setRemoteProvenance] = useState<TurnMemoryProvenance | null>(null);
  const [receiptError, setReceiptError] = useState<string | null>(null);
  const [receiptLoading, setReceiptLoading] = useState(false);
  const [receiptRetry, setReceiptRetry] = useState(0);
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
  const connection = useSyncExternalStore(
    canReadSnapshot ? client.subscribe : NO_SUBSCRIBE,
    () => (canReadSnapshot ? client.getSnapshot().connection : "closed"),
  );
  const inputIntent = row.message.inputIntent;
  const isSteer = inputIntent === "steer" || inputIntent === "promoted_queued_to_steer";
  const onCopyToComposer = useTimelineCopyToComposer();
  const checkpointPending = useContext(TimelineCheckpointPendingContext);
  const showCopyToComposer =
    onCopyToComposer !== null &&
    row.message.role === "user" &&
    row.revertTurnCount === undefined &&
    row.message.text.trim().length > 0;
  const copyButton = showCopyToComposer ? (
    <Tooltip><TooltipTrigger render={<button
      type="button"
      data-copy-to-composer=""
      aria-label={t("rollback.checkpoints.copyPrompt")}
      onClick={() => onCopyToComposer(row.message.text)}
      className="inline-flex cursor-pointer items-center gap-1 rounded-md px-1.5 py-0.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent/50 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
    />}>
      {t("rollback.checkpoints.copyPrompt")}
    </TooltipTrigger><TooltipPopup>{t(checkpointPending === "error" ? "rollback.checkpoints.failed" : checkpointPending === "checking" ? "rollback.checkpoints.checking" : "rollback.checkpoints.nonGit")}</TooltipPopup></Tooltip>
  ) : null;

  const runId = row.message.runId;
  const runFinished = logLines.some((line) => line.type === "run.finished" && line.runId === runId);
  // oxlint-disable-next-line goat/react-effect-budget -- Load the structured receipt for this user turn and ignore late replies after row or session changes.
  useEffect(() => {
    if (!open || isSteer || !client || !threadId || !runId || connection !== "open" || typeof client.command !== "function") {
      setReceiptError(null);
      setReceiptLoading(false);
      return;
    }
    let active = true;
    setReceiptLoading(true);
    void memoryTurnReceipt(client, { threadId, turnId: runId }).then((outcome) => {
      if (!active) return;
      setReceiptLoading(false);
      if (outcome.ok) {
        setRemoteProvenance(outcome.value ? turnMemoryProvenanceFromReceipt(outcome.value) : null);
        setReceiptError(null);
      } else if (outcome.kind === "unavailable") {
        setRemoteProvenance(null);
        setReceiptError(null);
      } else {
        setReceiptError(outcome.message);
      }
    });
    return () => { active = false; };
  }, [client, connection, open, isSteer, receiptRetry, runFinished, runId, threadId]);

  const localProvenance = extractTurnMemoryProvenance(row, logLines);
  const provenance = (() => {
    if (!remoteProvenance) return localProvenance;
    const entries = [...(localProvenance?.entries ?? [])];
    const seen = new Set(entries.map((entry) => entry.id));
    for (const entry of remoteProvenance.entries) {
      if (!seen.has(entry.id)) entries.push(entry);
    }
    return {
      entries,
      truncated: localProvenance?.truncated === true || remoteProvenance.truncated === true,
      incomplete: localProvenance?.incomplete === true || remoteProvenance.incomplete === true,
    };
  })();
  if (provenance === null && receiptError && connection === "open") {
    return (
      <button
        type="button"
        data-turn-memory-retry=""
        onClick={() => setReceiptRetry((value) => value + 1)}
        className="ml-auto mt-1 block min-h-11 min-w-11 rounded-md px-2 py-1 text-xs text-muted-foreground underline focus-visible:outline-2 focus-visible:outline-ring"
      >
        {t("turnMemory.loadError")}
      </button>
    );
  }
  if (provenance === null && (!client || isSteer)) {
    return copyButton ? (
      <div className="ml-auto mt-1 flex w-fit max-w-full flex-col items-end gap-1 text-xs text-muted-foreground">
        {copyButton}
      </div>
    ) : null;
  }

  const triggerLabel = provenance ? summaryLabelFor(provenance, t) : t("turnMemory.title");

  if (open && provenance === null) {
    return (
      <div data-turn-memory="" className="ml-auto mt-1 flex w-fit max-w-full flex-col items-end gap-1 text-xs text-muted-foreground">
        {copyButton}
        <button type="button" aria-expanded="true" data-turn-memory-trigger="" onClick={() => setOpen(false)} className="inline-flex items-center gap-1.5 rounded-md border border-border/60 bg-card/40 px-2 py-0.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent/50 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring">
          <BrainIcon aria-hidden="true" className="size-3 shrink-0" />
          <span>{triggerLabel}</span>
          <ChevronDownIcon aria-hidden="true" className="size-3 shrink-0 rotate-180 transition-transform" />
        </button>
        <div data-turn-memory-panel="" className="mt-1.5 w-full max-w-md space-y-2 rounded-lg border border-border/70 bg-card/60 p-2.5 text-left text-xs text-foreground shadow-xs">
          <p className="text-muted-foreground">
            {receiptLoading
              ? t("turnMemory.loading")
              : connection !== "open"
                ? t("turnMemory.offline")
                : t("turnMemory.noActivity")}
          </p>
        </div>
      </div>
    );
  }

  return (
    <div
      data-turn-memory=""
      className="ml-auto mt-1 flex w-fit max-w-full flex-col items-end gap-1 text-xs text-muted-foreground"
    >
      {copyButton}
      <button
        type="button"
        aria-expanded={open}
        data-turn-memory-trigger=""
        onClick={() => setOpen((value) => !value)}
        className="inline-flex items-center gap-1.5 rounded-md border border-border/60 bg-card/40 px-2 py-0.5 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent/50 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
      >
        <BrainIcon aria-hidden="true" className="size-3 shrink-0" />
        <span>{triggerLabel}</span>
        <ChevronDownIcon
          aria-hidden="true"
          className={cn("size-3 shrink-0 transition-transform", open && "rotate-180")}
        />
      </button>

      {open && provenance ? (
        <div
          data-turn-memory-panel=""
          className="mt-1.5 w-full max-w-md space-y-2 rounded-lg border border-border/70 bg-card/60 p-2.5 text-left text-xs text-foreground shadow-xs"
        >
          {provenance.entries.length === 0 ? (
            <p className="text-muted-foreground">
              {t("turnMemory.empty")}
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
                      {t(ENTRY_KIND_LABEL_KEY[entry.kind])}
                    </Badge>
                    {entry.scope ? (
                      <span
                        data-turn-memory-scope=""
                        className="rounded-sm bg-muted px-1.5 py-0.5 text-xs text-muted-foreground"
                      >
                        {entry.scope}
                      </span>
                    ) : null}
                    {entry.source ? (
                      <code
                        data-turn-memory-source=""
                        className="min-w-0 truncate font-mono text-xs text-muted-foreground"
                      >
                        {entry.source}
                        {entry.revisionId ? ` · rev ${entry.revisionId}` : ""}
                      </code>
                    ) : null}
                  </div>
                  {entry.query ? (
                    <p className="text-xs text-muted-foreground">
                      {t("turnMemory.query", { query: entry.query })}
                    </p>
                  ) : null}
                  {entry.excerpt ? (
                    <p className="leading-relaxed text-foreground/90">{entry.excerpt}</p>
                  ) : null}
                </li>
              ))}
            </ul>
          )}

          {provenance.truncated ? (
            <p className="text-xs text-muted-foreground">
              {t("turnMemory.truncated")}
            </p>
          ) : null}
          {provenance.incomplete ? (
            <p className="text-xs text-muted-foreground">
              {t("turnMemory.incomplete")}
            </p>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
