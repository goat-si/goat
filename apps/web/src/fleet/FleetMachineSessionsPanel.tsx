import type { CSSProperties } from "react";
import { cardProjectLabel, folderTitleOf, projectFolderLabel, type HostSample, type ServerProviderEntry, type ThreadCard } from "@goat2/contracts-rs";
import { ProviderDriverKind } from "@goat2/contracts";
import type { FleetMachineOf as FleetMachine } from "@goat2/client/fleet-rows";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { useMachineOpenState } from "../host/HostProvider.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { observeVisibleAnimation } from "../lib/visibleAnimation";
import { useProviderEntries } from "../providers/context.tsx";
import { renderProviderGlyph } from "../components/chat/ProviderInstanceIcon";
import { XIcon } from "../components/solar";
import { formatElapsedDurationLabel, formatRelativeTimeLabel } from "../timestampFormat";
import { machineLoadPercent } from "./hostMetrics";
import { fleetMachineState, type Goat2FleetView } from "./fleetAdapter";

const FONT = 'var(--font-sans, -apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Apple SD Gothic Neo", "Malgun Gothic", system-ui, sans-serif)';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const FAINT = "var(--goat2-faint, #8F8F8F)";
const NEEDS_YOU = "var(--goat2-accent-blue, #0169CC)";
const RUNNING = "var(--goat2-fleet-running, #2F80ED)";

const text = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: FONT,
  fontSize: size,
  lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});

const QUIET_BUTTON_CLASS =
  "bg-[var(--goat2-surface,#FFFFFF)] transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring";

const QUIET_BUTTON_STYLE: CSSProperties = {
  alignItems: "center",
  border: "none",
  borderRadius: 7,
  boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
  boxSizing: "border-box",
  cursor: "pointer",
  display: "inline-flex",
  flexShrink: 0,
  gap: 5,
  height: 26,
  paddingInline: 9,
  whiteSpace: "nowrap",
  ...text(12, 16, MUTED, 500),
};

export type MachineSessionState = "attention" | "running" | "queued";

export interface MachineSessionItem {
  readonly key: string;
  readonly card: ThreadCard;
  readonly state: MachineSessionState;
  readonly sortMs: number;
  readonly timestampIso: string;
}

const STATE_RANK: Readonly<Record<MachineSessionState, number>> = {
  attention: 0,
  running: 1,
  queued: 2,
};

function classifySessionState(card: ThreadCard): MachineSessionState | null {
  if (card.archivedAt !== null || card.fenced !== undefined) return null;
  if (
    card.status === "needs_you" ||
    card.needsYou !== null ||
    (card.openAsks ?? 0) > 0 ||
    (card.openResends ?? 0) > 0
  ) {
    return "attention";
  }
  if (card.status === "running" || card.activeRunId !== undefined) {
    return "running";
  }
  if (card.status === "queued" || card.startHold !== undefined) {
    return "queued";
  }
  return null;
}

function parseMs(iso: string | null | undefined): number {
  if (!iso) return 0;
  const ms = Date.parse(iso);
  return Number.isFinite(ms) ? ms : 0;
}

/** Selects and sorts live sessions (needs-you -> running -> queued, newest first within each tier) for one machine. */
export function selectMachineSessions(
  cards: Readonly<Record<string, ThreadCard>> | undefined,
  machineId: string,
  currentMachineId: string | null,
): ReadonlyArray<MachineSessionItem> {
  if (!cards) return [];
  const items: MachineSessionItem[] = [];
  for (const card of Object.values(cards)) {
    if (!card) continue;
    const ownerId = card.machine?.nodeId ?? currentMachineId;
    if (ownerId !== machineId) continue;
    const state = classifySessionState(card);
    if (state === null) continue;
    const timestampIso =
      state === "attention"
        ? (card.needsYouAt ?? card.activeRunStartedAt ?? card.lastActivityAt ?? card.updatedAt)
        : state === "running"
          ? (card.activeRunStartedAt ?? card.lastActivityAt ?? card.updatedAt)
          : (card.lastActivityAt ?? card.updatedAt);
    items.push({
      key: threadKey(card.id, card.machine),
      card,
      state,
      sortMs: parseMs(timestampIso),
      timestampIso,
    });
  }
  items.sort(
    (a, b) =>
      STATE_RANK[a.state] - STATE_RANK[b.state] ||
      b.sortMs - a.sortMs ||
      a.key.localeCompare(b.key),
  );
  return items;
}

const KNOWN_DRIVER_PREFIXES: ReadonlyArray<readonly [string, string]> = [
  ["codex", "codex"],
  ["claudeagent", "claudeAgent"],
  ["claude-agent", "claudeAgent"],
  ["claude", "claudeAgent"],
  ["antigravity", "antigravity"],
  ["gemini", "gemini"],
  ["opencode", "opencode"],
  ["cursor", "cursor"],
  ["grok", "grok"],
  ["pi", "pi"],
];

function resolveDriverKind(
  card: ThreadCard,
  providersById: ReadonlyMap<string, ProviderDriverKind>,
): ProviderDriverKind | null {
  const instanceId = card.engine?.providerInstanceId;
  if (instanceId) {
    const known = providersById.get(instanceId);
    if (known) return known;
  }
  const candidates = [
    (card.engine?.modelSelection as { provider?: unknown } | undefined)?.provider,
    instanceId,
  ];
  for (const raw of candidates) {
    if (typeof raw !== "string" || raw.trim() === "") continue;
    const lower = raw.trim().toLowerCase();
    for (const [prefix, driver] of KNOWN_DRIVER_PREFIXES) {
      if (lower === prefix || lower.startsWith(`${prefix}:`) || lower.startsWith(`${prefix}-`) || lower.startsWith(`${prefix}_`)) {
        return ProviderDriverKind.make(driver);
      }
    }
  }
  return null;
}

function buildProviderDriverMap(
  providers: ReadonlyArray<ServerProviderEntry> | null,
): ReadonlyMap<string, ProviderDriverKind> {
  const map = new Map<string, ProviderDriverKind>();
  for (const entry of providers ?? []) {
    map.set(entry.instanceId, ProviderDriverKind.make(entry.driver));
  }
  return map;
}

function formatSessionLocation(card: ThreadCard): string | null {
  const rawCwd = (effectiveThreadCwd(card) ?? "").trim();
  if (rawCwd !== "") {
    // Keep the two-segment location for ordinary folders. A generated leaf isn't a location label.
    if (card.workspace?.worktreePath || projectFolderLabel(rawCwd) !== folderTitleOf(rawCwd)) {
      return cardProjectLabel(card);
    }
    const normalized = rawCwd.replace(/\\/g, "/").replace(/\/+$/, "");
    const homeShort = normalized.replace(/^\/(?:Users|home)\/[^/]+/, "~");
    const parts = homeShort.split("/").filter(Boolean);
    if (parts.length <= 2) return homeShort || "/";
    return parts.slice(-2).join("/");
  }
  const repo = card.repositoryKey?.trim();
  if (!repo) return null;
  const repoParts = repo.split("/").filter(Boolean);
  return repoParts.length > 2 ? repoParts.slice(-2).join("/") : repo;
}

function connectionStatusKey(
  view: Goat2FleetView,
  machineId: string,
  live: boolean,
): WebTranslationKey {
  if (view.refused) return "fleet.status.lastKnown";
  if (!live) return "fleet.status.reconnecting";
  const state = fleetMachineState(view.records.get(machineId)?.status);
  switch (state) {
    case "online":
      return "fleet.graph.connConnected";
    case "goat_off":
    case "switched_off":
      return "fleet.status.switchedOff";
    case "offline":
      return "fleet.status.offline";
    case "update_needed":
      return "fleet.status.updateAvailable";
    case "blocked":
      return "fleet.status.needsAttention";
    default:
      return "fleet.status.unknown";
  }
}

function sampleMemPercent(sample: HostSample): number | null {
  return sample.memoryTotalBytes > 0
    ? Math.min(100, Math.max(0, Math.round((sample.memoryUsedBytes / sample.memoryTotalBytes) * 100)))
    : null;
}

function ChevronRightGlyph() {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0, color: FAINT }}>
      <path
        d="M9 6l6 6-6 6"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function RunningSpinnerGlyph({ color = RUNNING }: { readonly color?: string }) {
  return (
    <svg
      ref={observeVisibleAnimation}
      width="13"
      height="13"
      viewBox="0 0 16 16"
      aria-hidden
      className="motion-safe:visible-animate-spin"
      style={{ flexShrink: 0, color }}
    >
      <circle cx="8" cy="8" r="5.5" fill="none" stroke="currentColor" strokeOpacity="0.22" strokeWidth="1.75" />
      <path d="M8 2.5A5.5 5.5 0 0 1 13.5 8" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" />
    </svg>
  );
}

function SessionStateIndicator({ state }: { readonly state: MachineSessionState }) {
  if (state === "attention") {
    return (
      <span
        aria-hidden
        style={{
          alignItems: "center",
          display: "inline-flex",
          flexShrink: 0,
          height: 16,
          justifyContent: "center",
          width: 16,
        }}
      >
        <span
          style={{
            backgroundColor: NEEDS_YOU,
            borderRadius: 999,
            height: 8,
            width: 8,
          }}
        />
      </span>
    );
  }
  if (state === "running") {
    return (
      <span
        aria-hidden
        style={{
          alignItems: "center",
          display: "inline-flex",
          flexShrink: 0,
          height: 16,
          justifyContent: "center",
          width: 16,
        }}
      >
        <RunningSpinnerGlyph />
      </span>
    );
  }
  return (
    <span
      aria-hidden
      style={{
        alignItems: "center",
        display: "inline-flex",
        flexShrink: 0,
        height: 16,
        justifyContent: "center",
        width: 16,
      }}
    >
      <span
        style={{
          border: `1.5px solid ${FAINT}`,
          borderRadius: 999,
          boxSizing: "border-box",
          height: 7,
          width: 7,
        }}
      />
    </span>
  );
}

export interface FleetMachineSessionsPanelProps {
  readonly view: Goat2FleetView;
  readonly machine: FleetMachine;
  readonly live: boolean;
  readonly cards: Readonly<Record<string, ThreadCard>>;
  readonly dotOf: (view: Goat2FleetView, id: string, live: boolean) => string;
  readonly onOpenThread?: ((threadKey: string) => void) | undefined;
  readonly onOpenSettings: (machineId: string) => void;
  readonly onClearSelection: () => void;
}

export function FleetMachineSessionsPanel(props: FleetMachineSessionsPanelProps) {
  const webT = useWebT();
  const providers = useProviderEntries();
  const { view, machine, live, cards, dotOf, onOpenThread, onOpenSettings, onClearSelection } = props;

  const recordState = fleetMachineState(view.records.get(machine.id)?.status);
  const isOffline = !live || recordState === "offline" || recordState === "goat_off" || recordState === "switched_off";
  const sample = view.samples.get(machine.id);
  const sessions = isOffline ? [] : selectMachineSessions(cards, machine.id, view.currentMachineId);
  const providersById = buildProviderDriverMap(providers);

  const memPct = sample ? sampleMemPercent(sample) : null;
  const openState = useMachineOpenState(machine.id === view.currentMachineId ? null : machine.id);
  const openError = openState.status === "error";
  const reportedActive = machine.running + machine.attention;
  const showSyncing = !isOffline && !openError && sessions.length === 0 && reportedActive > 0;

  const statusText = webT(connectionStatusKey(view, machine.id, live));
  const runningCount = Math.max(machine.running, sessions.filter((s) => s.state === "running").length);
  const attentionCount = Math.max(machine.attention, sessions.filter((s) => s.state === "attention").length);

  const headerMetrics: Array<{ readonly key: string; readonly label: string; readonly accent?: boolean }> = [
    { key: "status", label: statusText },
  ];
  if (!isOffline && (view.runningKnownIds.has(machine.id) || sessions.length > 0)) {
    headerMetrics.push({ key: "running", label: webT("fleet.status.runningCount", { count: runningCount }) });
  }
  if (!isOffline && attentionCount > 0) {
    headerMetrics.push({
      key: "attention",
      label: webT("fleet.summary.needYouCount", { count: attentionCount }),
      accent: true,
    });
  }
  if (!isOffline && sample) {
    const value = Math.min(100, machineLoadPercent(sample));
    const label = sample.loadPerCore == null
      ? `${webT("fleet.analysis.colCpu")} ${value}%`
      : webT("fleet.sessions.loadMetric", { value });
    headerMetrics.push({ key: "load", label });
  }
  if (!isOffline && memPct !== null) {
    headerMetrics.push({ key: "mem", label: webT("fleet.sessions.memMetric", { value: memPct }) });
  }

  return (
    <section
      aria-label={webT("fleet.sessions.sectionAria", { name: machine.label })}
      data-fleet-machine-sessions={machine.id}
      style={{
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        borderRadius: 12,
        boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
        boxSizing: "border-box",
        display: "flex",
        flexDirection: "column",
        flexShrink: 0,
        overflow: "clip",
        width: "100%",
      }}
    >
      <header
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
          borderBottom: "1px solid var(--goat2-line, #F0F0F0)",
          boxSizing: "border-box",
          display: "flex",
          flexWrap: "wrap",
          gap: "8px 14px",
          justifyContent: "space-between",
          paddingBlock: 10,
          paddingInline: 14,
          width: "100%",
        }}
      >
        <div
          style={{
            alignItems: "center",
            display: "flex",
            flexWrap: "wrap",
            gap: "4px 10px",
            minWidth: 0,
          }}
        >
          <span
            aria-hidden
            style={{
              backgroundColor: dotOf(view, machine.id, live),
              borderRadius: 999,
              flexShrink: 0,
              height: 8,
              width: 8,
            }}
          />
          <span
            style={{
              ...text(13, 18, INK, 600),
              maxWidth: 240,
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
          >
            {machine.label}
          </span>
          <div
            data-fleet-sessions-metrics=""
            style={{
              alignItems: "center",
              display: "inline-flex",
              flexWrap: "wrap",
              fontVariantNumeric: "tabular-nums",
              gap: 6,
            }}
          >
            {headerMetrics.map((metric, index) => (
              <span
                key={metric.key}
                style={{
                  alignItems: "center",
                  display: "inline-flex",
                  gap: 6,
                  ...text(12, 16, metric.accent ? NEEDS_YOU : MUTED, metric.accent ? 500 : undefined),
                  whiteSpace: "nowrap",
                }}
              >
                {index > 0 ? <span aria-hidden style={{ color: FAINT }}>·</span> : null}
                <span>{metric.label}</span>
              </span>
            ))}
          </div>
        </div>

        <div style={{ alignItems: "center", display: "flex", flexShrink: 0, gap: 6 }}>
          <button
            type="button"
            data-fleet-sessions-settings={machine.id}
            onClick={() => onOpenSettings(machine.id)}
            className={QUIET_BUTTON_CLASS}
            style={QUIET_BUTTON_STYLE}
          >
            <span>{webT("fleet.sessions.machineSettings")}</span>
            <ChevronRightGlyph />
          </button>
          <button
            type="button"
            data-fleet-sessions-clear=""
            aria-label={webT("fleet.graph.clearFilterAria", { name: machine.label })}
            onClick={onClearSelection}
            className={QUIET_BUTTON_CLASS}
            style={{ ...QUIET_BUTTON_STYLE, color: INK }}
          >
            <span>{webT("fleet.sessions.allMachines")}</span>
            <XIcon className="size-3" aria-hidden="true" />
          </button>
        </div>
      </header>

      {isOffline ? (
        <div
          role="status"
          data-fleet-sessions-state="offline"
          style={{
            alignItems: "center",
            boxSizing: "border-box",
            display: "flex",
            flexWrap: "wrap",
            gap: 10,
            justifyContent: "space-between",
            paddingBlock: 13,
            paddingInline: 14,
          }}
        >
          <span style={text(13, 18, MUTED)}>
            {webT("fleet.sessions.offline", { name: machine.label })}
          </span>
          <div style={{ alignItems: "center", display: "inline-flex", gap: 6 }}>
            <button
              type="button"
              data-fleet-sessions-show-all=""
              onClick={onClearSelection}
              className={QUIET_BUTTON_CLASS}
              style={QUIET_BUTTON_STYLE}
            >
              {webT("fleet.sessions.showAllMachines")}
            </button>
          </div>
        </div>
      ) : sessions.length > 0 ? (
        <ul
          role="list"
          data-fleet-sessions-list=""
          style={{
            boxSizing: "border-box",
            display: "flex",
            flexDirection: "column",
            listStyle: "none",
            margin: 0,
            padding: 0,
            width: "100%",
          }}
        >
          {sessions.map((item, index) => {
            const title = item.card.title.trim() || webT("fleet.sessions.untitled");
            const location = formatSessionLocation(item.card);
            const driverKind = resolveDriverKind(item.card, providersById);
            const elapsed =
              item.state === "running"
                ? formatElapsedDurationLabel(item.timestampIso)
                : formatRelativeTimeLabel(item.timestampIso);
            const stateLabel =
              item.state === "attention"
                ? webT("fleet.sessions.statusNeedsYou")
                : item.state === "running"
                  ? webT("fleet.sessions.statusRunning")
                  : webT("fleet.sessions.statusQueued");
            const metaParts = [location, stateLabel, elapsed || null].filter(
              (part): part is string => part !== null && part !== "",
            );
            const clickable = onOpenThread !== undefined;

            return (
              <li
                key={item.key}
                style={{
                  borderTop: index === 0 ? undefined : "1px solid var(--goat2-line, #F0F0F0)",
                  boxSizing: "border-box",
                  margin: 0,
                  padding: 0,
                }}
              >
                <button
                  type="button"
                  data-fleet-session-row={item.key}
                  data-fleet-session-state={item.state}
                  aria-label={webT("fleet.sessions.openThreadAria", { title })}
                  disabled={!clickable}
                  onClick={() => onOpenThread?.(item.key)}
                  className={
                    clickable
                      ? "bg-transparent transition-colors hover:bg-[var(--goat2-surface-subtle,#FAFAFA)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                      : "bg-transparent"
                  }
                  style={{
                    alignItems: "center",
                    border: "none",
                    boxSizing: "border-box",
                    cursor: clickable ? "pointer" : "default",
                    display: "flex",
                    gap: 10,
                    paddingBlock: 10,
                    paddingInline: 14,
                    textAlign: "left",
                    width: "100%",
                  }}
                >
                  <SessionStateIndicator state={item.state} />
                  {driverKind ? (
                    <svg
                      width="14"
                      height="14"
                      viewBox="0 0 14 14"
                      aria-hidden
                      style={{ flexShrink: 0 }}
                    >
                      {renderProviderGlyph({ driverKind, x: 0, y: 0, size: 14 })}
                    </svg>
                  ) : null}
                  <div
                    style={{
                      boxSizing: "border-box",
                      display: "flex",
                      flex: "1 1 0%",
                      flexDirection: "column",
                      gap: 1,
                      minWidth: 0,
                    }}
                  >
                    <span
                      style={{
                        ...text(13, 18, INK, 500),
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      {title}
                    </span>
                    <span
                      style={{
                        ...text(12, 16, MUTED),
                        fontVariantNumeric: "tabular-nums",
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      {metaParts.map((part, partIndex) => (
                        <span
                          key={partIndex}
                          style={
                            part === stateLabel && item.state === "attention"
                              ? { color: NEEDS_YOU, fontWeight: 500 }
                              : undefined
                          }
                        >
                          {partIndex > 0 ? " · " : ""}
                          {part}
                        </span>
                      ))}
                    </span>
                  </div>
                  {clickable ? <ChevronRightGlyph /> : null}
                </button>
              </li>
            );
          })}
        </ul>
      ) : showSyncing ? (
        <div
          role="status"
          data-fleet-sessions-state="syncing"
          style={{
            alignItems: "center",
            boxSizing: "border-box",
            display: "flex",
            flexWrap: "wrap",
            gap: 10,
            justifyContent: "space-between",
            paddingBlock: 13,
            paddingInline: 14,
          }}
        >
          <span style={{ alignItems: "center", display: "inline-flex", gap: 8, ...text(13, 18, MUTED) }}>
            <RunningSpinnerGlyph color={FAINT} />
            <span>{webT("fleet.sessions.syncing", { name: machine.label })}</span>
          </span>
          <button
            type="button"
            data-fleet-sessions-show-all=""
            onClick={onClearSelection}
            className={QUIET_BUTTON_CLASS}
            style={QUIET_BUTTON_STYLE}
          >
            {webT("fleet.sessions.showAllMachines")}
          </button>
        </div>
      ) : (
        <div
          role="status"
          data-fleet-sessions-state="empty"
          style={{
            alignItems: "center",
            boxSizing: "border-box",
            display: "flex",
            flexWrap: "wrap",
            gap: 10,
            justifyContent: "space-between",
            paddingBlock: 13,
            paddingInline: 14,
          }}
        >
          <span style={text(13, 18, MUTED)}>
            {webT("fleet.sessions.empty", { name: machine.label })}
          </span>
          <button
            type="button"
            data-fleet-sessions-show-all=""
            onClick={onClearSelection}
            className={QUIET_BUTTON_CLASS}
            style={QUIET_BUTTON_STYLE}
          >
            {webT("fleet.sessions.showAllMachines")}
          </button>
        </div>
      )}
    </section>
  );
}
