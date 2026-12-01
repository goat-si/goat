// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/ComputerUseHistorySection.tsx @916b5cc.
// Renders computer-use input/action history inside thread details and expanded work rows,
// respecting hideWithoutPermission and reading CUA capability and thread log actions from HostClient.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useEffect, useState, useSyncExternalStore } from "react";
import type { EnvironmentId, ThreadId } from "@goat/contracts";
import { isKnownTurnItem } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import type { LogLine } from "../../../../host/wire.ts";
import { ChevronDownIcon, ClockIcon, HistoryIcon } from "../../../components/solar";
import { ThreadDetailsSection } from "../../../components/chat/ThreadDetailsSection";
import { Badge } from "../../../components/ui/badge";
import { cn } from "../../../lib/utils";

export interface ComputerUseHistoryItem {
  readonly id: string;
  readonly timestamp: string | null;
  readonly action: string;
  readonly status: "completed" | "failed" | "stopped" | "running";
  readonly target?: string | null;
  readonly durationMs?: number | null;
}

export interface ComputerUseHistorySectionProps {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  /** Lane F (BranchToolbar): lifted ThreadDetailsPanel.tsx:262-266 and V1ThreadDetailsPopover pass it. */
  readonly hideWithoutPermission?: boolean;
  /** Optional explicit history items (used by tests or future host history feeds). */
  readonly entries?: ReadonlyArray<ComputerUseHistoryItem>;
}

const CUA_TOOL_PATTERN =
  /^(?:(?:mcp[-_]{1,2})?goat(?:__|[-_.:/ ]|\s*·\s*)|goat-\S+_)?(?:goat_)?(?:screen[._]run|preview[._].+)|^cua[-_]driver[.:/_]/iu;

const NO_SUBSCRIBE = () => () => {};
const EMPTY_LINES: ReadonlyArray<LogLine> = [];

function normalizeActionLabel(raw: string): string {
  const cleaned = raw.trim().replaceAll("_", " ");
  if (!cleaned) return "Screen action";
  return `${cleaned.charAt(0).toUpperCase()}${cleaned.slice(1)}`;
}

function normalizeCellStatus(status: string): ComputerUseHistoryItem["status"] {
  if (status === "completed") return "completed";
  if (status === "failed" || status === "timed_out") return "failed";
  if (status === "stopped" || status === "cancelled") return "stopped";
  return "running";
}

function formatTimestamp(iso: string | null): string | null {
  if (!iso) return null;
  const parsed = Date.parse(iso);
  if (!Number.isFinite(parsed)) return iso;
  const date = new Date(parsed);
  const hh = String(date.getHours()).padStart(2, "0");
  const mm = String(date.getMinutes()).padStart(2, "0");
  const ss = String(date.getSeconds()).padStart(2, "0");
  return `${hh}:${mm}:${ss}`;
}

function formatDuration(ms: number | null | undefined): string | null {
  if (typeof ms !== "number" || !Number.isFinite(ms) || ms < 0) return null;
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const seconds = ms / 1000;
  return `${seconds.toFixed(seconds < 10 ? 1 : 0)}s`;
}

/** Extracts computer-use screen_cell and CUA tool actions from a thread's log lines. */
export function extractComputerUseHistory(
  lines: ReadonlyArray<LogLine>,
): ReadonlyArray<ComputerUseHistoryItem> {
  const items: ComputerUseHistoryItem[] = [];
  for (const line of lines) {
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if (item.type === "screen_cell") {
      items.push({
        id: item.id,
        timestamp: item.completedAt ?? item.startedAt ?? line.at ?? null,
        action: normalizeActionLabel(String(item.action)),
        status: normalizeCellStatus(String(item.cellStatus)),
        target: item.engine ? String(item.engine) : null,
        durationMs: item.durationMs,
      });
    } else if (
      item.type === "dynamic_tool" &&
      typeof item.toolName === "string" &&
      CUA_TOOL_PATTERN.test(item.toolName)
    ) {
      const start = item.startedAt ? Date.parse(item.startedAt) : Number.NaN;
      const end = item.completedAt ? Date.parse(item.completedAt) : Number.NaN;
      const durationMs =
        Number.isFinite(start) && Number.isFinite(end) && end >= start ? end - start : null;
      items.push({
        id: item.id,
        timestamp: item.completedAt ?? item.startedAt ?? line.at ?? null,
        action: normalizeActionLabel(item.toolName),
        status: normalizeCellStatus(String(item.status)),
        target: item.toolSummary ?? item.title ?? null,
        durationMs,
      });
    }
  }
  return items;
}

const STATUS_BADGE: Readonly<
  Record<ComputerUseHistoryItem["status"], { readonly label: string; readonly variant: "success" | "error" | "secondary" | "info" }>
> = {
  completed: { label: "Done", variant: "success" },
  failed: { label: "Failed", variant: "error" },
  stopped: { label: "Stopped", variant: "secondary" },
  running: { label: "Running", variant: "info" },
};

export function ComputerUseHistorySection(props: ComputerUseHistorySectionProps) {
  return (
    <ComputerUseHistoryContent
      key={`${props.environmentId}:${props.threadId}`}
      {...props}
    />
  );
}

function ComputerUseHistoryContent({
  threadId,
  hideWithoutPermission = false,
  entries: explicitEntries,
}: ComputerUseHistorySectionProps) {
  const client = useOptionalHostClient();
  const [capability, setCapability] = useState<boolean | null>(null);
  const [expanded, setExpanded] = useState(false);

  // ratchet-allow react-effect-hooks -- Subscribes to the external HostClient computerUseApps capability feed.
  useEffect(() => {
    if (!client || typeof client.watchComputerUseAppsCapability !== "function") {
      setCapability(null);
      return;
    }
    return client.watchComputerUseAppsCapability(setCapability);
  }, [client]);

  const canReadSnapshot =
    client !== null &&
    typeof client.subscribe === "function" &&
    typeof client.getSnapshot === "function";

  const lines = useSyncExternalStore(
    canReadSnapshot ? client.subscribe : NO_SUBSCRIBE,
    () => (canReadSnapshot ? (client.getSnapshot().state.threads[threadId]?.lines ?? EMPTY_LINES) : EMPTY_LINES),
  );

  const entries = explicitEntries ?? extractComputerUseHistory(lines);
  const hasPermission = capability === true || explicitEntries !== undefined;

  if (hideWithoutPermission && !hasPermission && entries.length === 0) {
    return null;
  }

  const countLabel =
    entries.length === 0
      ? "No actions"
      : `${entries.length} ${entries.length === 1 ? "action" : "actions"}`;

  const body = (
    <div className="min-w-0">
      <button
        type="button"
        aria-expanded={expanded}
        data-computer-use-history-toggle=""
        onClick={() => setExpanded((open) => !open)}
        className={cn(
          "flex w-full min-w-0 items-center justify-between gap-2 rounded-lg text-left text-xs text-muted-foreground transition-colors hover:bg-accent/50 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring",
          hideWithoutPermission ? "px-2.5 py-1.5" : "border border-border/60 bg-card/40 px-2.5 py-1.5",
        )}
      >
        <span className="flex min-w-0 items-center gap-1.5">
          <HistoryIcon aria-hidden="true" className="size-3.5 shrink-0" />
          <span className="truncate font-medium text-foreground/85">Input history</span>
          <span className="shrink-0 text-2xs text-muted-foreground tabular-nums">
            · {countLabel}
          </span>
        </span>
        <ChevronDownIcon
          aria-hidden="true"
          className={cn("size-3.5 shrink-0 transition-transform", expanded && "rotate-180")}
        />
      </button>

      {expanded ? (
        <div data-computer-use-history-list="" className="mt-1.5 space-y-1 px-1">
          {entries.length === 0 ? (
            <p className="px-2 py-1 text-xs text-muted-foreground">
              No computer-use actions recorded in this thread.
            </p>
          ) : (
            <ol className="space-y-1">
              {entries.map((entry) => {
                const badge = STATUS_BADGE[entry.status];
                const ts = formatTimestamp(entry.timestamp);
                const dur = formatDuration(entry.durationMs);
                return (
                  <li
                    key={entry.id}
                    data-computer-use-history-entry=""
                    className="flex min-w-0 items-center justify-between gap-2 rounded-md border border-border/50 bg-background/70 px-2.5 py-1.5 text-xs"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="truncate font-medium text-foreground/90">
                          {entry.action}
                        </span>
                        <Badge size="sm" variant={badge.variant}>
                          {badge.label}
                        </Badge>
                      </div>
                      {entry.target ? (
                        <p className="truncate text-2xs text-muted-foreground">{entry.target}</p>
                      ) : null}
                    </div>
                    <div className="flex shrink-0 items-center gap-2 text-2xs text-muted-foreground tabular-nums">
                      {dur ? <span>{dur}</span> : null}
                      {ts ? (
                        <span className="inline-flex items-center gap-1">
                          <ClockIcon aria-hidden="true" className="size-3" />
                          {ts}
                        </span>
                      ) : null}
                    </div>
                  </li>
                );
              })}
            </ol>
          )}
        </div>
      ) : null}
    </div>
  );

  if (hideWithoutPermission) {
    return (
      <ThreadDetailsSection
        data-computer-use-history-section=""
        headingId="thread-details-computer-use-history-heading"
        title="Computer use history"
      >
        {body}
      </ThreadDetailsSection>
    );
  }

  return (
    <section
      aria-label="Computer use history"
      data-computer-use-history-section=""
      className="min-w-0"
    >
      {body}
    </section>
  );
}
