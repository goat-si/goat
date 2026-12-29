// Seam (lane F / MCP-5): replaces v1 apps/web/src/components/chat/ComputerUseHistorySection.tsx @916b5cc.
// Renders computer-use input/action history inside thread details and expanded work rows,
// respecting hideWithoutPermission and reading CUA capability and thread log actions from HostClient.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useEffect, useId, useState, useSyncExternalStore } from "react";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { TimestampFormat } from "@goat2/contracts/settings";
import { isKnownTurnItem, type TurnItem } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { LogLine } from "../../host/wire.ts";
import { localizeDurationText } from "../../durationText.ts";
import { useClientSettings } from "../../hooks/useSettings";
import { useWebLocale, useWebT, webT, type WebLocale, type WebTranslationKey } from "../../i18n/index.ts";
import "../../i18n/groups/workerSteps.ts";
import { uiDateTimeFormat } from "../../uiDateTime.ts";
import { ChevronDownIcon, ClockIcon, HistoryIcon } from "../solar";
import { ThreadDetailsSection } from "./ThreadDetailsSection";
import { Badge } from "../ui/badge";
import { latestComputerUseItems, screenCellAssociations } from "../../timeline/screenCellThumbnails.tsx";
import { cn } from "../../lib/utils";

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
  /** Optional explicit heading DOM id; defaults to a per-instance useId() so multiple sections never collide. */
  readonly headingId?: string;
}

const CUA_TOOL_PATTERN =
  /^(?:(?:mcp[-_]{1,2})?goat(?:__|[-_.:/ ]|\s*·\s*)|goat-\S+_)?(?:goat_)?(?:screen[._]run|preview[._].+)|^cua[-_]driver[.:/_]/iu;

export function isComputerUseHistoryItem(item: TurnItem): boolean {
  return isKnownTurnItem(item) && (item.type === "screen_cell" ||
    (item.type === "dynamic_tool" && typeof item.toolName === "string" && CUA_TOOL_PATTERN.test(item.toolName)));
}

const NO_SUBSCRIBE = () => () => {};
const EMPTY_LINES: ReadonlyArray<LogLine> = [];

const CELL_ACTION_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  open: "workerSteps.cell.open",
  observe: "workerSteps.cell.observe",
  input: "workerSteps.cell.input",
  launch: "workerSteps.cell.launch",
  mixed: "workerSteps.cell.mixed",
};

function normalizeActionLabel(raw: string, locale: WebLocale | undefined): string {
  const key = Object.hasOwn(CELL_ACTION_KEYS, raw) ? CELL_ACTION_KEYS[raw] : undefined;
  if (key !== undefined) return webT(key, undefined, locale);
  const cleaned = raw.trim().replaceAll("_", " ");
  if (!cleaned) return webT("computerUse.history.defaultAction", undefined, locale);
  return `${cleaned.charAt(0).toUpperCase()}${cleaned.slice(1)}`;
}

function normalizeCellStatus(status: string): ComputerUseHistoryItem["status"] {
  if (status === "completed") return "completed";
  if (status === "failed" || status === "timed_out" || status === "deadline" || status === "resource_exhausted") return "failed";
  if (status === "stopped" || status === "cancelled") return "stopped";
  return "running";
}

function formatTimestamp(iso: string | null, locale: WebLocale, timestampFormat: TimestampFormat): string | null {
  if (!iso) return null;
  const parsed = Date.parse(iso);
  if (!Number.isFinite(parsed)) return iso;
  return uiDateTimeFormat({ hour: "2-digit", minute: "2-digit", second: "2-digit" }, locale, timestampFormat).format(parsed);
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
  locale?: WebLocale,
): ReadonlyArray<ComputerUseHistoryItem> {
  const items: ComputerUseHistoryItem[] = [];
  const associated = screenCellAssociations(lines);
  for (const line of latestComputerUseItems(lines)) {
    if (!isKnownTurnItem(line.item)) continue;
    const item = line.item;
    if (item.type === "screen_cell") {
      items.push({
        id: item.id,
        timestamp: item.completedAt ?? item.startedAt ?? line.at ?? null,
        action: normalizeActionLabel(String(item.action), locale),
        status: normalizeCellStatus(String(item.cellStatus)),
        target: item.engine ? String(item.engine) : null,
        durationMs: item.durationMs,
      });
    } else if (
      item.type === "dynamic_tool" &&
      typeof item.toolName === "string" &&
      isComputerUseHistoryItem(item) &&
      !associated.has(item.id)
    ) {
      const start = item.startedAt ? Date.parse(item.startedAt) : Number.NaN;
      const end = item.completedAt ? Date.parse(item.completedAt) : Number.NaN;
      const durationMs =
        Number.isFinite(start) && Number.isFinite(end) && end >= start ? end - start : null;
      items.push({
        id: item.id,
        timestamp: item.completedAt ?? item.startedAt ?? line.at ?? null,
        action: normalizeActionLabel(item.toolName, locale),
        status: normalizeCellStatus(String(item.status)),
        target: item.toolSummary ?? item.title ?? null,
        durationMs,
      });
    }
  }
  return items;
}

const STATUS_BADGE: Readonly<
  Record<ComputerUseHistoryItem["status"], { readonly labelKey: WebTranslationKey; readonly variant: "success" | "error" | "secondary" | "info" }>
> = {
  completed: { labelKey: "computerUse.history.status.completed", variant: "success" },
  failed: { labelKey: "computerUse.history.status.failed", variant: "error" },
  stopped: { labelKey: "computerUse.history.status.stopped", variant: "secondary" },
  running: { labelKey: "computerUse.history.status.running", variant: "info" },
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
  headingId,
}: ComputerUseHistorySectionProps) {
  const client = useOptionalHostClient();
  const t = useWebT();
  const locale = useWebLocale();
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const generatedHeadingId = useId();
  const resolvedHeadingId = headingId ?? `computer-use-history-heading-${generatedHeadingId}`;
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

  const needsLines = canReadSnapshot && explicitEntries === undefined;
  const lines = useSyncExternalStore(
    needsLines ? client.subscribe : NO_SUBSCRIBE,
    () => (needsLines ? (client.getSnapshot().state.threads[threadId]?.lines ?? EMPTY_LINES) : EMPTY_LINES),
  );

  const entries = explicitEntries ?? extractComputerUseHistory(lines, locale);
  const hasPermission = capability === true || explicitEntries !== undefined;

  if (hideWithoutPermission && !hasPermission && entries.length === 0) {
    return null;
  }

  const countLabel =
    entries.length === 0
      ? t("computerUse.history.noActions")
      : entries.length === 1
        ? t("computerUse.history.actionOne", { count: entries.length })
        : t("computerUse.history.actionOther", { count: entries.length });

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
          <span className="truncate font-medium text-foreground/85">
            {t("computerUse.history.inputHistory")}
          </span>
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
              {t("computerUse.history.empty")}
            </p>
          ) : (
            <ol className="space-y-1">
              {entries.map((entry) => {
                const badge = STATUS_BADGE[entry.status];
                const ts = formatTimestamp(entry.timestamp, locale, timestampFormat);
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
                          {t(badge.labelKey)}
                        </Badge>
                      </div>
                      {entry.target ? (
                        <p className="truncate text-2xs text-muted-foreground">
                          {entry.target === "Screen tool" ? t("workerSteps.screen.tool") : entry.target}
                        </p>
                      ) : null}
                    </div>
                    <div className="flex shrink-0 items-center gap-2 text-2xs text-muted-foreground tabular-nums">
                      {dur ? <span>{localizeDurationText(dur, locale)}</span> : null}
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
        headingId={resolvedHeadingId}
        title={t("computerUse.history.title")}
      >
        {body}
      </ThreadDetailsSection>
    );
  }

  return (
    <section
      aria-label={t("computerUse.history.title")}
      data-computer-use-history-section=""
      className="min-w-0"
    >
      {body}
    </section>
  );
}
